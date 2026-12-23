//! Packages for the tests, as small as they can be and say what a real one
//! says. The tests of this crate and the ones beside it use the same.

use parties_update::MadeFor;
use parties_update::bundle::pack;
use parties_update::mac::image_identifier;

/// The package of the client `of` that is called `name`: an installer or a
/// disk image, whose client was made for `made_for`.
pub fn package(name: &str, of: &str, made_for: &str) -> Vec<u8> {
    let made_for = MadeFor::parse(made_for).expect("what a client is made for");
    if name.ends_with(".dmg") {
        return disk_image(of.as_bytes(), Some(&image_identifier(&made_for)));
    }
    let version = parties_update::Version::new(2, 0, 1);
    let files = [("parties.exe", of.as_bytes())];
    let package = pack(&version, "windows-x86_64", &made_for, &files).expect("packed");
    [b"MZ code ", &package[..], b" resources"].concat()
}

/// A disk image with `content`, and a signature when it has an `identifier`.
pub fn disk_image(content: &[u8], identifier: Option<&str>) -> Vec<u8> {
    let words = |words: &[u32]| {
        let bytes = words.iter().flat_map(|word| word.to_be_bytes());
        bytes.collect::<Vec<u8>>()
    };
    let signature = identifier.map_or_else(Vec::new, |identifier| {
        // The magic, the length, the version, the flags, where the hashes are
        // and where the identifier is.
        let directory = [
            &words(&[0xfade_0c02, 0, 0x2_0400, 2, 0, 24])[..],
            identifier.as_bytes(),
            b"\0",
        ]
        .concat();
        // The requirements first: the parts are in no order to rely on.
        let parts = [0xfade_0cc0, 0, 2, 2, 28, 0, 36, 0xfade_0c01, 8];
        [&words(&parts)[..], &directory].concat()
    });
    let mut trailer = [0; 512];
    trailer[..4].copy_from_slice(b"koly");
    let place = |number: usize| (number as u64).to_be_bytes();
    trailer[296..304].copy_from_slice(&place(content.len()));
    trailer[304..312].copy_from_slice(&place(signature.len()));
    [content, &signature, &trailer].concat()
}
