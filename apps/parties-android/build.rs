//! Makes the functions of the module `l10n` from the Fluent files, and links
//! the library for Android.

fn main() {
    parties_l10n_build::generate("android");

    // The assembly of the AV1 decoder reaches the tables of the decoder
    // directly. They are names the library shows to the outside, and one of
    // those could be replaced by another library, which the linker refuses to
    // combine with such an access. With this the library takes its own.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo::rustc-link-arg-cdylib=-Wl,-Bsymbolic");
    }
}
