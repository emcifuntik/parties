//! How the audio threads ask the system to be woken in time.
//!
//! On Windows the highest priority of a thread is enough for that. macOS gathers the timers of ordinary threads, whatever their
//! priority: on Apple's machines at GitHub a sleep of 16 ms came back up to
//! 60 ms late, and up to 0.5 ms late on a thread that says how often it
//! runs and for how long. The audio worker says so there, and on iOS, which
//! has the same call; how late it is there was not measured. The threads that
//! `cpal` calls back are CoreAudio's, which made them such threads itself;
//! a priority would only take that from them.

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) fn raise_worker() {
    // A refusal leaves the thread at normal priority.
    let _ = thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max);
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) use apple::raise_worker;

/// Raises the priority of a thread of the device: `THREAD_PRIORITY_HIGHEST`
/// on Windows. The callbacks of AAudio and of the unit of an iPhone come on
/// threads the system made for them.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn raise_device_callback() {
    #[cfg(not(target_os = "macos"))]
    {
        // A refusal is not worth breaking the stream over.
        let _ = thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max);
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[allow(unsafe_code)]
mod apple {
    use mach2::kern_return::KERN_SUCCESS;
    use mach2::mach_init::mach_thread_self;
    use mach2::mach_port::mach_port_deallocate;
    use mach2::mach_time::{mach_timebase_info, mach_timebase_info_data_t};
    use mach2::thread_policy::{
        THREAD_TIME_CONSTRAINT_POLICY, THREAD_TIME_CONSTRAINT_POLICY_COUNT, thread_policy_set,
        thread_time_constraint_policy_data_t,
    };
    use mach2::traps::mach_task_self;

    use crate::worker::WORKER_TICK_MS;

    /// Makes the calling thread one of real time: it runs every
    /// [`WORKER_TICK_MS`], for half of that at most as a rule, and the
    /// system may interrupt it.
    pub(crate) fn raise_worker() {
        let mut base = mach_timebase_info_data_t { numer: 0, denom: 0 };
        // SAFETY: the pointer is to a live, writable value.
        let known = unsafe { mach_timebase_info(&mut base) } == KERN_SUCCESS;
        if !known || base.numer == 0 {
            return;
        }
        // In ticks of the system's clock.
        let tick = WORKER_TICK_MS * 1_000_000 * u64::from(base.denom) / u64::from(base.numer);
        let Ok(tick) = u32::try_from(tick) else {
            return;
        };
        let mut policy = thread_time_constraint_policy_data_t {
            period: tick,
            computation: tick / 2,
            constraint: tick,
            preemptible: 1,
        };
        // SAFETY: the port is this thread's own and is given back once;
        // the policy is a live structure of the size that is named. A
        // refusal leaves the thread as it was.
        unsafe {
            let thread = mach_thread_self();
            let _ = thread_policy_set(
                thread,
                THREAD_TIME_CONSTRAINT_POLICY,
                (&raw mut policy).cast(),
                THREAD_TIME_CONSTRAINT_POLICY_COUNT,
            );
            let _ = mach_port_deallocate(mach_task_self(), thread);
        }
    }
}
