//! The Media Foundation plumbing shared by the encoder and the decoder:
//! the runtime's lifetime, the transform enumeration, media types, the
//! codec properties and the copy out of a media buffer.

use windows::Win32::Media::MediaFoundation::{
    ICodecAPI, IMFActivate, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_VERSION, MFCreateMediaType, MFMediaType_Video, MFSTARTUP_FULL, MFShutdown, MFStartup,
    MFT_ENUM_FLAG, MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_AV1, MFVideoFormat_H264,
    MFVideoFormat_HEVC, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{
    CO_MTA_USAGE_COOKIE, CoDecrementMTAUsage, CoIncrementMTAUsage, CoTaskMemFree,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::GUID;

use super::pack_pair;
use crate::backends::hresult::is_device_lost;
use crate::codec::{Backend, Codec};
use crate::error::BackendFailure;

/// The failure of a Media Foundation call.
pub(super) const fn failure(
    operation: &'static str,
    error: &windows::core::Error,
) -> BackendFailure {
    BackendFailure {
        backend: Backend::MediaFoundation,
        operation,
        code: error.code().0 as i64,
    }
}

/// Whether a Media Foundation error means the Direct3D device is gone.
pub(super) fn device_lost(error: &windows::core::Error) -> bool {
    is_device_lost(error.code().0)
}

/// The media subtype of a codec.
pub(super) const fn subtype(codec: Codec) -> GUID {
    match codec {
        Codec::Av1 => MFVideoFormat_AV1,
        Codec::H265 => MFVideoFormat_HEVC,
        Codec::H264 => MFVideoFormat_H264,
    }
}

/// Media Foundation started (`MFStartup`) on a process with a
/// multithreaded apartment (`CoIncrementMTAUsage`), stopped when dropped.
///
/// The apartment lets any thread, including the encoder's event thread and
/// the caller's threads that never initialised COM, call the transforms:
/// a thread without COM initialisation runs in the implicit MTA when one
/// exists. Each `MFStartup` is paired with one `MFShutdown`, as Media
/// Foundation counts them.
pub(super) struct MfRuntime {
    cookie: CO_MTA_USAGE_COOKIE,
}

impl MfRuntime {
    pub(super) fn start() -> Result<Self, BackendFailure> {
        // SAFETY: no precondition; the cookie is released in `Drop`.
        #[allow(unsafe_code)]
        let cookie = unsafe { CoIncrementMTAUsage() }
            .map_err(|error| failure("CoIncrementMTAUsage", &error))?;
        // SAFETY: no precondition; paired with `MFShutdown` in `Drop`.
        #[allow(unsafe_code)]
        if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            // SAFETY: the cookie came from `CoIncrementMTAUsage` above and
            // is released once.
            #[allow(unsafe_code)]
            let _ = unsafe { CoDecrementMTAUsage(cookie) };
            return Err(failure("MFStartup", &error));
        }
        Ok(Self { cookie })
    }
}

// SAFETY: the cookie is an opaque token that `CoDecrementMTAUsage` takes
// back on any thread; `MFShutdown` may be called from any thread.
#[allow(unsafe_code)]
unsafe impl Send for MfRuntime {}
// SAFETY: as above; `&MfRuntime` gives access to nothing.
#[allow(unsafe_code)]
unsafe impl Sync for MfRuntime {}

impl Drop for MfRuntime {
    fn drop(&mut self) {
        // SAFETY: paired with the successful `MFStartup` of `start`; every
        // Media Foundation object of the owner is released before this
        // runtime (it is declared or held last).
        #[allow(unsafe_code)]
        let _ = unsafe { MFShutdown() };
        // SAFETY: the cookie came from `CoIncrementMTAUsage` and is
        // released once.
        #[allow(unsafe_code)]
        let _ = unsafe { CoDecrementMTAUsage(self.cookie) };
    }
}

/// A Media Foundation object that moves between threads.
///
/// The `windows` crate marks the Media Foundation interfaces neither `Send`
/// nor `Sync` because COM objects in general are bound to an apartment.
/// The transforms, samples, buffers and media types used here are
/// free-threaded objects of the MTA ([`MfRuntime`] keeps one alive), which
/// Microsoft documents as callable from any thread; an asynchronous
/// transform must be (its events arrive on Media Foundation's threads).
pub(super) struct Shared<T>(pub(super) T);

// SAFETY: see the type's documentation: the wrapped objects are
// free-threaded MTA objects.
#[allow(unsafe_code)]
unsafe impl<T> Send for Shared<T> {}
// SAFETY: as above; the objects synchronise their own state.
#[allow(unsafe_code)]
unsafe impl<T> Sync for Shared<T> {}

/// The first transform of `category` that turns `input` into `output`,
/// activated, or `None` when there is none (`MFTEnumEx` and
/// `ActivateObject` of `activates[0]`, as the C++ does).
pub(super) fn first_transform(
    category: GUID,
    flags: MFT_ENUM_FLAG,
    input: Option<GUID>,
    output: Option<GUID>,
) -> Result<Option<IMFTransform>, BackendFailure> {
    let info = |subtype: GUID| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let input = input.map(info);
    let output = output.map(info);
    let mut activates: *mut Option<IMFActivate> = core::ptr::null_mut();
    let mut count = 0_u32;
    // SAFETY: the type infos outlive the call; `activates` and `count`
    // are valid to write the result to.
    #[allow(unsafe_code)]
    unsafe {
        MFTEnumEx(
            category,
            flags,
            input.as_ref().map(core::ptr::from_ref),
            output.as_ref().map(core::ptr::from_ref),
            &raw mut activates,
            &raw mut count,
        )
    }
    .map_err(|error| failure("MFTEnumEx", &error))?;
    if activates.is_null() {
        return Ok(None);
    }
    let mut owned = Vec::with_capacity(count as usize);
    for index in 0..count as usize {
        // SAFETY: `MFTEnumEx` returned an array of `count` activation
        // objects; each is moved out once and released by `owned`.
        #[allow(unsafe_code)]
        owned.push(unsafe { activates.add(index).read() });
    }
    // SAFETY: the array was allocated by `MFTEnumEx` with the COM task
    // allocator, its elements moved out above.
    #[allow(unsafe_code)]
    unsafe {
        CoTaskMemFree(Some(activates.cast_const().cast()));
    }
    let Some(Some(first)) = owned.into_iter().next() else {
        return Ok(None);
    };
    // SAFETY: `first` is a live activation object.
    #[allow(unsafe_code)]
    let transform = unsafe { first.ActivateObject::<IMFTransform>() }
        .map_err(|error| failure("ActivateObject", &error))?;
    Ok(Some(transform))
}

/// A video media type of `subtype` and size, progressive, at `fps` when
/// given.
pub(super) fn video_type(
    subtype: GUID,
    width: u32,
    height: u32,
    fps: Option<u32>,
) -> Result<IMFMediaType, BackendFailure> {
    let build = || -> windows::core::Result<IMFMediaType> {
        // SAFETY: plain attribute calls on the new media type.
        #[allow(unsafe_code)]
        unsafe {
            let media_type = MFCreateMediaType()?;
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            if width != 0 && height != 0 {
                media_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_pair(width, height))?;
            }
            if let Some(fps) = fps {
                media_type.SetUINT64(&MF_MT_FRAME_RATE, pack_pair(fps, 1))?;
                media_type
                    .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            }
            Ok(media_type)
        }
    };
    build().map_err(|error| failure("MFCreateMediaType", &error))
}

/// Sets a `VT_UI4` codec property (`set_codec_u32`).
pub(super) fn set_u32(api: &ICodecAPI, property: &GUID, value: u32) -> windows::core::Result<()> {
    let value = VARIANT::from(value);
    // SAFETY: both pointers are valid for the call.
    #[allow(unsafe_code)]
    unsafe {
        api.SetValue(property, &raw const value)
    }
}

/// Sets a `VT_BOOL` codec property (`set_codec_bool`).
pub(super) fn set_bool(api: &ICodecAPI, property: &GUID, value: bool) -> windows::core::Result<()> {
    let value = VARIANT::from(value);
    // SAFETY: both pointers are valid for the call.
    #[allow(unsafe_code)]
    unsafe {
        api.SetValue(property, &raw const value)
    }
}

/// Copies the bytes of a sample into `out` (cleared first), refusing more
/// than `max` bytes. `Ok(false)` when the sample is larger than `max`.
pub(super) fn copy_sample(
    sample: &IMFSample,
    max: usize,
    out: &mut Vec<u8>,
) -> windows::core::Result<bool> {
    // SAFETY: a live sample.
    #[allow(unsafe_code)]
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }?;
    with_locked(&buffer, |bytes| {
        out.clear();
        if bytes.len() > max {
            return false;
        }
        out.extend_from_slice(bytes);
        true
    })
}

/// Runs `body` on the current bytes of a locked media buffer.
pub(super) fn with_locked<T>(
    buffer: &IMFMediaBuffer,
    body: impl FnOnce(&[u8]) -> T,
) -> windows::core::Result<T> {
    let mut data: *mut u8 = core::ptr::null_mut();
    let mut len = 0_u32;
    // SAFETY: the out pointers are valid to write to.
    #[allow(unsafe_code)]
    unsafe { buffer.Lock(&raw mut data, None, Some(&raw mut len)) }?;
    let bytes: &[u8] = if data.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: a locked buffer holds `len` readable bytes at `data`
        // until `Unlock`, which runs after the last use of `bytes`.
        #[allow(unsafe_code)]
        unsafe {
            core::slice::from_raw_parts(data, len as usize)
        }
    };
    let result = body(bytes);
    // SAFETY: paired with the successful `Lock` above.
    #[allow(unsafe_code)]
    let _ = unsafe { buffer.Unlock() };
    Ok(result)
}

/// Runs `body` on the writable bytes of a locked media buffer (its maximum
/// length) and sets its current length to what `body` returns.
pub(super) fn with_locked_mut(
    buffer: &IMFMediaBuffer,
    body: impl FnOnce(&mut [u8]) -> Option<u32>,
) -> windows::core::Result<Option<u32>> {
    let mut data: *mut u8 = core::ptr::null_mut();
    let mut max = 0_u32;
    // SAFETY: the out pointers are valid to write to.
    #[allow(unsafe_code)]
    unsafe { buffer.Lock(&raw mut data, Some(&raw mut max), None) }?;
    let written = if data.is_null() {
        None
    } else {
        // SAFETY: a locked buffer holds `max` writable bytes at `data`,
        // exclusively ours until `Unlock`.
        #[allow(unsafe_code)]
        let bytes = unsafe { core::slice::from_raw_parts_mut(data, max as usize) };
        body(bytes).filter(|&len| len <= max)
    };
    // SAFETY: paired with the successful `Lock` above.
    #[allow(unsafe_code)]
    let _ = unsafe { buffer.Unlock() };
    if let Some(len) = written {
        // SAFETY: `len` is at most the buffer's maximum length (checked
        // above).
        #[allow(unsafe_code)]
        unsafe { buffer.SetCurrentLength(len) }?;
    }
    Ok(written)
}
