//! Loading the AMF runtime, and its factory (`core/Factory.h`,
//! `core/Trace.h`).

use core::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::codec::ComponentId;
use crate::context::Context;
use crate::error::{Error, Unavailable, check};
use crate::ffi;
use crate::interface::Owned;
use crate::result::AmfResult;
use crate::sys;
use crate::version::{MINIMUM_RUNTIME_VERSION, SDK_VERSION, Version};
use crate::wide::{self, WideName};

/// The loaded runtime, kept for the life of the process.
static LOADED: Mutex<Option<Runtime>> = Mutex::new(None);

/// A poisoned lock only means that another thread panicked while holding it;
/// the data behind the locks of this module stays consistent, so the lock is
/// taken anyway.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct RuntimeShared {
    factory: NonNull<ffi::AMFFactory>,
    /// The trace singleton, or null when the runtime did not hand it out.
    trace: *mut ffi::AMFTrace,
    version: Version,
    /// Serializes calls into the factory and the trace object: the reference
    /// does not say that these singletons may be called from several threads
    /// at once, so the crate does not rely on it.
    calls: Mutex<()>,
}

// SAFETY: the factory and the trace object are process-wide singletons that
// live as long as the runtime library, which is never unloaded, so the
// pointers stay valid on any thread. Every call through them is made under
// `calls`, so no two threads are inside the factory or the trace object at
// once.
unsafe impl Send for RuntimeShared {}
// SAFETY: see above.
unsafe impl Sync for RuntimeShared {}

/// The AMF runtime of this machine: the entry point of the crate.
///
/// [`Runtime::load`] loads the runtime library the AMD driver installs. It is
/// never linked: on a machine without it, loading fails with
/// [`Error::NotAvailable`] and the reason. The library is loaded once per
/// process and stays loaded; every `Runtime` is a handle to the same one, and
/// cloning is cheap.
///
/// ```no_run
/// use parties_amf::{Error, Runtime};
///
/// match Runtime::load() {
///     Ok(runtime) => println!("AMF runtime {}", runtime.version()),
///     Err(Error::NotAvailable(reason)) => println!("no AMF here: {reason}"),
///     Err(other) => println!("AMF failed: {other}"),
/// }
/// ```
#[derive(Clone)]
pub struct Runtime {
    shared: Arc<RuntimeShared>,
}

impl core::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Runtime")
            .field("version", &self.shared.version)
            .finish()
    }
}

impl Runtime {
    /// Loads the AMF runtime, or returns the handle to the one already
    /// loaded.
    ///
    /// A failure is not remembered: a later call tries again, so a driver
    /// installed while the program runs is found.
    ///
    /// # Errors
    ///
    /// [`Error::NotAvailable`] with the reason: the platform has no AMF, the
    /// library is not installed, it lacks an entry point, it is older than
    /// [`MINIMUM_RUNTIME_VERSION`], or `AMFInit` refused.
    pub fn load() -> Result<Self, Error> {
        let mut loaded = lock(&LOADED);
        if let Some(runtime) = loaded.as_ref() {
            return Ok(runtime.clone());
        }
        let runtime = Self::load_now()?;
        *loaded = Some(runtime.clone());
        Ok(runtime)
    }

    fn load_now() -> Result<Self, Unavailable> {
        let entry = sys::load()?;

        let mut raw_version = 0u64;
        // SAFETY: `AMFQueryVersion` writes one 64-bit number through the
        // pointer, which is valid for the call.
        let result = AmfResult::from_raw(unsafe { (entry.query_version)(&mut raw_version) });
        if !result.is_ok() {
            return Err(Unavailable::VersionQueryFailed { result });
        }
        let version = Version::from_raw(raw_version);
        check_runtime_version(version)?;

        let mut factory: *mut ffi::AMFFactory = core::ptr::null_mut();
        // SAFETY: `AMFInit` takes the version of the headers the caller was
        // written from and writes the factory singleton through the pointer.
        let result = AmfResult::from_raw(unsafe { (entry.init)(SDK_VERSION.raw(), &mut factory) });
        let Some(factory) = NonNull::new(factory).filter(|_| result.is_ok()) else {
            return Err(Unavailable::InitFailed {
                result,
                runtime: version,
            });
        };

        let mut trace: *mut ffi::AMFTrace = core::ptr::null_mut();
        // SAFETY: the factory is the live singleton `AMFInit` returned; the
        // call writes the trace singleton through a valid pointer. No other
        // thread can call the factory yet: it has not been published.
        let trace_result = AmfResult::from_raw(unsafe {
            ((*factory.as_ref().vtbl).get_trace)(factory.as_ptr(), &mut trace)
        });
        if !trace_result.is_ok() {
            trace = core::ptr::null_mut();
        }

        Ok(Self {
            shared: Arc::new(RuntimeShared {
                factory,
                trace,
                version,
                calls: Mutex::new(()),
            }),
        })
    }

    /// The version of the installed runtime, as `AMFQueryVersion` reports it.
    #[must_use]
    pub fn version(&self) -> Version {
        self.shared.version
    }

    fn factory_vtbl(&self) -> &ffi::AMFFactoryVtbl {
        // SAFETY: the factory is a live singleton whose table lives as long
        // as the runtime library, which is never unloaded.
        unsafe { &*self.shared.factory.as_ref().vtbl }
    }

    /// Creates a context: the object that ties AMF to a graphics device.
    ///
    /// The context is empty until one of its `init_*` methods has given it a
    /// device.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the factory fails.
    pub fn create_context(&self) -> Result<Context, Error> {
        let mut context: *mut ffi::AMFContext = core::ptr::null_mut();
        let raw = {
            let _calls = lock(&self.shared.calls);
            // SAFETY: the factory is live, calls into it are serialized by
            // `calls`, and the output pointer is valid.
            unsafe {
                (self.factory_vtbl().create_context)(self.shared.factory.as_ptr(), &mut context)
            }
        };
        check("AMFFactory::CreateContext", raw)?;
        // SAFETY: on success the factory returns a context with one reference
        // for the caller.
        let context = unsafe { Owned::from_raw(context) }.ok_or(Error::NullObject {
            call: "AMFFactory::CreateContext",
        })?;
        Ok(Context::from_owned(self.clone(), context))
    }

    /// Creates a component on a context. Used by
    /// [`Context::create_component`].
    pub(crate) fn create_component(
        &self,
        context: *mut ffi::AMFContext,
        id: ComponentId,
    ) -> Result<Owned<ffi::AMFComponent>, Error> {
        let mut component: *mut ffi::AMFComponent = core::ptr::null_mut();
        let raw = {
            let _calls = lock(&self.shared.calls);
            // SAFETY: the factory is live and serialized; `context` is a live
            // context (the caller holds it), the name is a terminated wide
            // string with static lifetime, the output pointer is valid.
            unsafe {
                (self.factory_vtbl().create_component)(
                    self.shared.factory.as_ptr(),
                    context,
                    id.name().as_ptr(),
                    &mut component,
                )
            }
        };
        check("AMFFactory::CreateComponent", raw)?;
        // SAFETY: on success the factory returns a component with one
        // reference for the caller.
        unsafe { Owned::from_raw(component) }.ok_or(Error::NullObject {
            call: "AMFFactory::CreateComponent",
        })
    }

    /// The folder in which the runtime caches compiled kernels.
    #[must_use]
    pub fn cache_folder(&self) -> String {
        let _calls = lock(&self.shared.calls);
        // SAFETY: the factory is live and serialized. It returns null or a
        // terminated wide string it owns, which is copied before the lock is
        // released, so a concurrent `set_cache_folder` cannot free it first.
        unsafe {
            let text = (self.factory_vtbl().get_cache_folder)(self.shared.factory.as_ptr());
            wide::from_wide_ptr(text)
        }
    }

    /// Sets the folder in which the runtime caches compiled kernels.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the runtime refuses the path.
    pub fn set_cache_folder(&self, path: &str) -> Result<(), Error> {
        let path = wide::to_wide(path);
        let _calls = lock(&self.shared.calls);
        // SAFETY: the factory is live and serialized; `path` is a terminated
        // wide string that lives across the call, and the runtime copies it.
        let raw = unsafe {
            (self.factory_vtbl().set_cache_folder)(self.shared.factory.as_ptr(), path.as_ptr())
        };
        check("AMFFactory::SetCacheFolder", raw)
    }

    /// The trace (logging) facility of the runtime.
    #[must_use]
    pub fn trace(&self) -> Trace<'_> {
        Trace { runtime: self }
    }
}

/// Refuses a runtime that predates the interfaces this crate declares.
///
/// A runtime *older than the headers* the crate was written from is fine:
/// `AMFInit` accepts a newer header version (measured: runtime 1.4.37 with
/// the 1.5.0 headers, and with version numbers far beyond), and what an old
/// runtime lacks shows as an error where it is used.
fn check_runtime_version(runtime: Version) -> Result<(), Unavailable> {
    if runtime < MINIMUM_RUNTIME_VERSION {
        return Err(Unavailable::RuntimeTooOld {
            runtime,
            required: MINIMUM_RUNTIME_VERSION,
        });
    }
    Ok(())
}
amf_enum! {
    /// A trace level of the runtime (`AMF_TRACE_*`): how much it logs.
    pub enum TraceLevel {
        /// `AMF_TRACE_ERROR`.
        Error = 0,
        /// `AMF_TRACE_WARNING`.
        Warning = 1,
        /// `AMF_TRACE_INFO`: the default of the runtime.
        Info = 2,
        /// `AMF_TRACE_DEBUG`.
        Debug = 3,
        /// `AMF_TRACE_TRACE`.
        Trace = 4,
        /// `AMF_TRACE_TEST`.
        Test = 5,
        /// `AMF_TRACE_NOLOG`: nothing.
        NoLog = 100,
    }
}

/// One of the places the runtime writes its trace to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TraceWriter {
    /// `AMF_TRACE_WRITER_CONSOLE`: standard output.
    Console,
    /// `AMF_TRACE_WRITER_DEBUG_OUTPUT`: the debugger output.
    DebugOutput,
    /// `AMF_TRACE_WRITER_FILE`: a log file.
    File,
    /// The function registered with [`Trace::set_sink`].
    Sink,
}

impl TraceWriter {
    const fn id(self) -> WideName {
        match self {
            Self::Console => crate::wide_name!("Console"),
            Self::DebugOutput => crate::wide_name!("DebugOutput"),
            Self::File => crate::wide_name!("File"),
            Self::Sink => SINK_WRITER_ID,
        }
    }
}

/// The name under which the sink of this crate is registered as a writer.
const SINK_WRITER_ID: WideName = crate::wide_name!("parties-amf");

/// A function that receives trace messages: the scope (the part of the
/// runtime that speaks) and the message.
pub type TraceSink = dyn Fn(&str, &str) + Send + Sync + 'static;

/// The sink the writer object forwards to. One per process, like the trace
/// object of the runtime.
static SINK: Mutex<Option<Arc<TraceSink>>> = Mutex::new(None);

/// The writer object handed to the runtime: a C++ object with two virtual
/// functions and no data.
struct SinkWriter(ffi::AMFTraceWriter);

// SAFETY: the object is immutable: one pointer to an immutable table. The
// functions of the table take their state from `SINK`, which is a mutex.
unsafe impl Sync for SinkWriter {}

static SINK_WRITER_VTBL: ffi::AMFTraceWriterVtbl = ffi::AMFTraceWriterVtbl {
    write: sink_write,
    flush: sink_flush,
};
static SINK_WRITER: SinkWriter = SinkWriter(ffi::AMFTraceWriter {
    vtbl: &SINK_WRITER_VTBL,
});

/// `AMFTraceWriter::Write`, called by the runtime on whatever thread traces.
///
/// # Safety
///
/// Called by the runtime with two terminated wide strings (or null) that stay
/// valid for the call.
unsafe extern "C" fn sink_write(
    _this: *mut ffi::AMFTraceWriter,
    scope: *const ffi::WChar,
    message: *const ffi::WChar,
) {
    // The sink is taken out of the lock before it runs, so a sink that calls
    // back into this crate cannot deadlock on it.
    let Some(sink) = lock(&SINK).clone() else {
        return;
    };
    // SAFETY: guaranteed by the caller.
    let (scope, message) = unsafe { (wide::from_wide_ptr(scope), wide::from_wide_ptr(message)) };
    let message = message.trim_end_matches(['\r', '\n']);
    // A panic must not unwind into the runtime; the message is dropped.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink(&scope, message)));
}

/// `AMFTraceWriter::Flush`: the sink is not buffered here.
///
/// # Safety
///
/// None: the function does nothing.
unsafe extern "C" fn sink_flush(_this: *mut ffi::AMFTraceWriter) {}

/// The trace facility of the runtime: what it logs and where to.
///
/// The settings are process-wide, as the trace object of the runtime is.
#[derive(Clone, Copy, Debug)]
pub struct Trace<'r> {
    runtime: &'r Runtime,
}

impl Trace<'_> {
    /// Runs `call` with the trace object, under the lock that serializes
    /// calls into it. `None` when the runtime did not hand out a trace
    /// object.
    fn with<R>(&self, call: impl FnOnce(*mut ffi::AMFTrace, &ffi::AMFTraceVtbl) -> R) -> Option<R> {
        let trace = self.runtime.shared.trace;
        if trace.is_null() {
            return None;
        }
        let _calls = lock(&self.runtime.shared.calls);
        // SAFETY: the trace object is a live singleton whose table lives as
        // long as the runtime library, which is never unloaded.
        let vtbl = unsafe { &*(*trace).vtbl };
        Some(call(trace, vtbl))
    }

    /// Sets the level below which nothing is traced at all. Returns the
    /// previous level as the runtime reports it.
    pub fn set_global_level(&self, level: TraceLevel) -> Option<i32> {
        // SAFETY: the trace object is live and serialized (`with`).
        self.with(|trace, vtbl| unsafe { (vtbl.set_global_level)(trace, level.raw() as i32) })
    }

    /// The level below which nothing is traced at all.
    #[must_use]
    pub fn global_level(&self) -> Option<i32> {
        // SAFETY: the trace object is live and serialized (`with`).
        self.with(|trace, vtbl| unsafe { (vtbl.get_global_level)(trace) })
    }

    /// Turns a writer on or off. Returns whether it was on before.
    pub fn enable_writer(&self, writer: TraceWriter, enable: bool) -> bool {
        self.with(|trace, vtbl| {
            // SAFETY: the trace object is live and serialized; the writer
            // name is a terminated wide string with static lifetime.
            unsafe { (vtbl.enable_writer)(trace, writer.id().as_ptr(), u8::from(enable)) != 0 }
        })
        .unwrap_or(false)
    }

    /// Whether a writer is on.
    #[must_use]
    pub fn writer_enabled(&self, writer: TraceWriter) -> bool {
        self.with(|trace, vtbl| {
            // SAFETY: as in `enable_writer`.
            unsafe { (vtbl.writer_enabled)(trace, writer.id().as_ptr()) != 0 }
        })
        .unwrap_or(false)
    }

    /// Sets the level of one writer. Returns the previous level as the
    /// runtime reports it.
    pub fn set_writer_level(&self, writer: TraceWriter, level: TraceLevel) -> Option<i32> {
        self.with(|trace, vtbl| {
            // SAFETY: as in `enable_writer`.
            unsafe { (vtbl.set_writer_level)(trace, writer.id().as_ptr(), level.raw() as i32) }
        })
    }

    /// Sends the trace of the runtime, from `level` up in severity, to a
    /// function of the program, for example its own log.
    ///
    /// The function is called on whatever thread of the runtime traces, with
    /// the scope and the message. There is one sink per process: a new one
    /// replaces the old. Returns `false` when the runtime has no trace
    /// object, in which case nothing is registered.
    pub fn set_sink(
        &self,
        level: TraceLevel,
        sink: impl Fn(&str, &str) + Send + Sync + 'static,
    ) -> bool {
        *lock(&SINK) = Some(Arc::new(sink));
        self.with(|trace, vtbl| {
            let writer = (&raw const SINK_WRITER.0).cast_mut();
            // SAFETY: the trace object is live and serialized. The writer is a
            // static object with the layout of `AMFTraceWriter`; the runtime
            // only calls through its table and never writes to it. The name is
            // a terminated wide string with static lifetime.
            unsafe {
                (vtbl.register_writer)(trace, SINK_WRITER_ID.as_ptr(), writer, 1);
                (vtbl.set_writer_level)(trace, SINK_WRITER_ID.as_ptr(), level.raw() as i32);
            }
        })
        .is_some()
    }

    /// Removes the sink set with [`Trace::set_sink`].
    pub fn clear_sink(&self) {
        self.with(|trace, vtbl| {
            // SAFETY: the trace object is live and serialized; the name is a
            // terminated wide string with static lifetime.
            unsafe { (vtbl.unregister_writer)(trace, SINK_WRITER_ID.as_ptr()) }
        });
        *lock(&SINK) = None;
    }

    /// The text the runtime has for a result code. Empty when the runtime has
    /// no trace object.
    #[must_use]
    pub fn result_text(&self, result: AmfResult) -> String {
        self.with(|trace, vtbl| {
            // SAFETY: the trace object is live and serialized. It returns
            // null or a terminated wide string with static lifetime inside
            // the runtime.
            unsafe { wide::from_wide_ptr((vtbl.get_result_text)(trace, result.raw())) }
        })
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runtime_older_than_the_declared_interfaces_is_refused_with_both_versions() {
        let old = Version::new(1, 3, 0, 26);
        assert_eq!(
            check_runtime_version(old),
            Err(Unavailable::RuntimeTooOld {
                runtime: old,
                required: MINIMUM_RUNTIME_VERSION
            })
        );
        assert_eq!(
            Unavailable::RuntimeTooOld {
                runtime: old,
                required: MINIMUM_RUNTIME_VERSION
            }
            .to_string(),
            "the AMF runtime 1.3.0.26 is older than the required 1.4.0.0"
        );
    }

    #[test]
    fn a_runtime_older_or_newer_than_the_headers_is_accepted() {
        assert_eq!(check_runtime_version(MINIMUM_RUNTIME_VERSION), Ok(()));
        assert_eq!(check_runtime_version(Version::new(1, 4, 37, 0)), Ok(()));
        assert_eq!(check_runtime_version(SDK_VERSION), Ok(()));
        assert_eq!(check_runtime_version(Version::new(2, 0, 0, 0)), Ok(()));
    }

    #[test]
    fn trace_levels_have_the_numbers_of_the_header() {
        assert_eq!(TraceLevel::Error.raw(), 0);
        assert_eq!(TraceLevel::Warning.raw(), 1);
        assert_eq!(TraceLevel::Trace.raw(), 4);
        assert_eq!(TraceLevel::NoLog.raw(), 100);
    }
}
