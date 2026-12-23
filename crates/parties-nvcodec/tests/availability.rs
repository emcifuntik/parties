//! Loading the libraries on any machine: it works, or it says why not.
//! These tests need no GPU and run everywhere.

use parties_nvcodec::cuda::Cuda;
use parties_nvcodec::nvdec::Cuvid;
use parties_nvcodec::nvenc::Nvenc;
use parties_nvcodec::{Error, Unavailable};

/// The reason a load failed; anything but "not available" fails the test.
fn reason<T>(name: &str, result: Result<T, Error>) -> Option<Unavailable> {
    match result {
        Ok(_) => {
            println!("{name}: available");
            None
        }
        Err(Error::NotAvailable(reason)) => {
            println!("{name}: not available: {reason}");
            Some(reason)
        }
        Err(other) => panic!("{name}: loading failed with something else: {other}"),
    }
}

#[test]
fn loading_works_or_says_why_not() {
    let cuda = Cuda::load();
    let cuvid = cuda.as_ref().ok().map(Cuvid::load);
    let reasons = [
        reason("CUDA", cuda.map(drop)),
        reason("NVENC", Nvenc::load().map(drop)),
        cuvid.and_then(|cuvid| reason("cuvid", cuvid.map(drop))),
    ];

    // Off Windows on x86-64 nothing is loaded at all.
    if !cfg!(all(windows, target_arch = "x86_64")) {
        assert_eq!(reasons[0], Some(Unavailable::UnsupportedPlatform));
        assert_eq!(reasons[1], Some(Unavailable::UnsupportedPlatform));
    }
    // Every reason reads as a sentence a user can act on.
    for reason in reasons.into_iter().flatten() {
        let message = Error::from(reason).to_string();
        assert!(
            message.starts_with("NVIDIA codec support is not available: "),
            "{message}"
        );
    }
}

#[test]
fn loading_twice_gives_independent_handles() {
    // The second handle keeps the library loaded after the first is gone.
    let (Ok(first), Ok(second)) = (Nvenc::load(), Nvenc::load()) else {
        return;
    };
    let version = first.driver_api_version();
    drop(first);
    assert_eq!(second.driver_api_version(), version);
    assert!(version >= parties_nvcodec::nvenc::API_VERSION);
}

/// The encoder and the decoders run on threads of their own, so the
/// pipeline's traits ask for `Send`. This fails to compile if a type loses
/// it.
#[test]
fn the_types_move_between_threads() {
    fn send<T: Send>() {}
    fn shared<T: Send + Sync>() {}

    shared::<Cuda>();
    shared::<Nvenc>();
    shared::<Cuvid>();
    shared::<parties_nvcodec::cuda::Context>();
    send::<parties_nvcodec::nvenc::Session>();
    send::<parties_nvcodec::nvenc::Encoder>();
    send::<parties_nvcodec::nvenc::InputBuffer>();
    send::<parties_nvcodec::nvenc::BitstreamBuffer>();
    send::<parties_nvcodec::nvdec::Parser>();
    send::<parties_nvcodec::nvdec::Decoder>();
    send::<parties_nvcodec::nvdec::HostDecoder>();
    #[cfg(windows)]
    {
        send::<parties_nvcodec::nvenc::RegisteredResource>();
        send::<parties_nvcodec::nvdec::D3d12Decoder>();
        // A frame is handed to the renderer and may be dropped there.
        shared::<parties_nvcodec::nvdec::D3d12Frame>();
    }
}
