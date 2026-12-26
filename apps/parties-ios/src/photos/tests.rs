use std::sync::Mutex;

use super::*;

const LIBRARY: Care = Care::WithoutPlace;

/// A system that reads pictures of one line: "public.heic 4032 3024 here", the
/// last word for one that says where it was taken.
#[derive(Default)]
struct OneLine {
    /// The sides of the JPEGs that were asked for.
    sides: Mutex<Vec<u32>>,
}

fn write(to: &Path, head: &Head) -> bool {
    let place = if head.has_place { " here" } else { "" };
    let line = format!("{} {} {}{place}", head.kind, head.width, head.height);
    fs::write(to, line).is_ok()
}

impl Images for OneLine {
    fn head(&self, file: &Path) -> Option<Head> {
        let line = fs::read_to_string(file).ok()?;
        let mut words = line.split(' ');
        Some(Head {
            kind: words.next()?.to_owned(),
            width: words.next()?.parse().ok()?,
            height: words.next()?.parse().ok()?,
            has_place: words.next().is_some(),
        })
    }

    fn copy_without_place(&self, file: &Path, to: &Path) -> bool {
        let head = self.head(file).expect("it was read before");
        let has_place = head.kind == "a.stubborn";
        matches!(
            head.kind.as_str(),
            "public.jpeg" | "public.png" | "a.stubborn"
        ) && write(to, &Head { has_place, ..head })
    }

    fn write_jpeg(&self, file: &Path, to: &Path, side: u32) -> bool {
        self.sides.lock().expect("one thread").push(side);
        let head = self.head(file).expect("it was read before");
        let jpeg = Head {
            kind: "public.jpeg".to_owned(),
            has_place: false,
            ..head
        };
        head.kind != "a.broken" && write(to, &jpeg)
    }
}

struct Bench {
    images: OneLine,
    temporary: Temporary,
    place: tempfile::TempDir,
}

impl Bench {
    fn new() -> Self {
        let place = tempfile::tempdir().expect("a directory");
        Self {
            images: OneLine::default(),
            temporary: Temporary::cleared(place.path().join("tmp"), "app"),
            place,
        }
    }

    fn file(&self, name: &str, line: &str) -> PathBuf {
        let file = self.place.path().join(name);
        fs::write(&file, line).expect("a file");
        file
    }

    fn prepared(&self, care: Care, file: &Path) -> Result<PathBuf, NotPrepared> {
        prepared(&self.images, &self.temporary, care, file)
    }

    /// The name and the content of what is sent for a file.
    fn sent(&self, care: Care, name: &str, line: &str) -> (String, String) {
        let ready = self.prepared(care, &self.file(name, line)).expect("a file");
        let name = ready.file_name().expect("a name").to_string_lossy();
        (
            name.into_owned(),
            fs::read_to_string(&ready).expect("it is there"),
        )
    }

    /// How many files were made and are still there.
    fn made(&self) -> usize {
        let folders = fs::read_dir(self.place.path().join("tmp/parties-chosen"));
        folders
            .into_iter()
            .flatten()
            .flatten()
            .map(|folder| fs::read_dir(folder.path()).expect("a folder").count())
            .sum()
    }
}

#[test]
fn only_a_photo_of_the_library_loses_its_place_and_no_video_is_opened_as_a_picture() {
    let attach = Wanted::Files { most: 10 };
    for (wanted, kind, care) in [
        (attach, Kind::Photo, Care::WithoutPlace),
        (attach, Kind::Video, Care::None),
        (attach, Kind::File, Care::None),
        (Wanted::Picture, Kind::Photo, Care::Shown),
        (Wanted::Picture, Kind::Video, Care::None),
        (Wanted::Picture, Kind::File, Care::Shown),
    ] {
        assert_eq!(Care::of(wanted, kind), care, "{wanted:?} {kind:?}");
    }
}

#[test]
fn a_heic_becomes_a_jpeg_without_its_place() {
    for care in [LIBRARY, Care::Shown] {
        for kind in ["public.heic", "public.heif", "public.avci"] {
            let bench = Bench::new();
            let sent = bench.sent(care, "IMG 1.HEIC", &format!("{kind} 4032 3024 here"));
            let expected = ("IMG 1.jpg", "public.jpeg 4032 3024");
            assert_eq!((sent.0.as_str(), sent.1.as_str()), expected);
            assert_eq!(*bench.images.sides.lock().expect("one thread"), [4032]);
        }
    }
}

/// The content decides, not the name: an iPhone hands over a HEIC under a name
/// the user gave it.
#[test]
fn a_heic_with_another_name_is_a_heic() {
    let bench = Bench::new();
    let (name, content) = bench.sent(LIBRARY, "cat.png", "public.heic 10 10");
    assert_eq!(
        (name.as_str(), content.as_str()),
        ("cat.jpg", "public.jpeg 10 10")
    );
}

#[test]
fn another_photo_keeps_its_pixels_and_loses_its_place() {
    let bench = Bench::new();
    let sent = bench.sent(LIBRARY, "a.jpeg", "public.jpeg 9000 9000 here");
    assert_eq!(
        sent,
        ("a.jpeg".to_owned(), "public.jpeg 9000 9000".to_owned())
    );
    assert!(bench.images.sides.lock().expect("one thread").is_empty());
    // The user's own picture is encoded anew anyway.
    let own = bench.file("b.jpeg", "public.jpeg 10 10 here");
    assert_eq!(bench.prepared(Care::Shown, &own).expect("a file"), own);
}

/// A GIF moves, and would not as a JPEG: it goes as it is, unless it says where
/// it was made.
#[test]
fn a_photo_that_cannot_be_copied_without_its_place_goes_only_if_it_has_none() {
    let bench = Bench::new();
    let still = bench.file("a.gif", "com.compuserve.gif 10 10");
    assert_eq!(bench.prepared(LIBRARY, &still).expect("a file"), still);
    assert_eq!(bench.made(), 0, "nothing is left of the try");
    for (name, kind) in [("b.gif", "com.compuserve.gif"), ("c.x", "a.stubborn")] {
        let (_, content) = bench.sent(LIBRARY, name, &format!("{kind} 10 10 here"));
        assert_eq!(content, "public.jpeg 10 10");
    }
}

#[test]
fn a_broken_photo_is_left_out_and_leaves_nothing() {
    let bench = Bench::new();
    for (name, line) in [
        ("a.heic", "not a picture"),
        ("a.HEIF", ""),
        ("a.jpg", "public.jpeg"),
        // Whatever it is called, it may say where it was taken.
        ("a.dng", "not a picture"),
        ("a.hif", "not a picture"),
        ("a.mov", "not a picture"),
        ("a name that lost its ending", "not a picture"),
        ("b.heic", "public.heic 0 10"),
        ("c.raw", "a.broken 10 10 here"),
    ] {
        let left_out = bench.prepared(LIBRARY, &bench.file(name, line));
        assert!(matches!(left_out, Err(NotPrepared::Unreadable)), "{name}");
    }
    let gone = bench.prepared(LIBRARY, &bench.place.path().join("gone.jpg"));
    assert!(matches!(gone, Err(NotPrepared::Unreadable)));
    assert_eq!(bench.made(), 0);
    // What the user takes for a picture is the window's to judge.
    let own = bench.file("own.jpg", "not a picture");
    assert_eq!(bench.prepared(Care::Shown, &own).expect("a file"), own);
    // Nothing is looked at that is to go as it is.
    let file = bench.place.path().join("gone.heic");
    assert_eq!(bench.prepared(Care::None, &file).expect("a file"), file);
}

#[test]
fn a_photo_beyond_the_bounds_is_left_out_before_it_is_decoded() {
    let bench = Bench::new();
    for size in ["10001 10000", "18446744073709551615 2"] {
        let file = bench.file("a.heic", &format!("public.heic {size}"));
        let left_out = bench.prepared(LIBRARY, &file);
        assert!(matches!(left_out, Err(NotPrepared::TooLarge)), "{size}");
    }
    let long = bench.file("b.heic", "public.heic 10 10");
    let file = fs::File::options().write(true).open(&long).expect("a file");
    file.set_len(MAX_PHOTO_BYTES + 1).expect("a sparse file");
    let left_out = bench.prepared(LIBRARY, &long);
    assert!(matches!(left_out, Err(NotPrepared::TooLarge)));
    assert!(bench.images.sides.lock().expect("one thread").is_empty());
    // Nothing is decoded for a copy without the place.
    let (_, content) = bench.sent(LIBRARY, "c.jpg", "public.jpeg 10001 10000 here");
    assert_eq!(content, "public.jpeg 10001 10000");
}

#[test]
fn a_jpeg_has_no_more_pixels_than_other_clients_show() {
    let side = |width, height| jpeg_side(width, height).expect("a size");
    // A photo of 12 megapixels, standing or lying, stays as large as it is.
    assert_eq!((side(4032, 3024), side(3024, 4032)), (4032, 4032));
    assert_eq!(side(1, 1), 1);
    for (width, height) in [
        (8064, 6048),
        (10_000, 10_000),
        (16_000, 4_000),
        (3_500, 3_600),
    ] {
        let long = u64::from(side(width, height));
        let short = |long: u64| (long * width.min(height)).div_ceil(width.max(height));
        assert!(
            long * short(long) <= MAX_JPEG_PIXELS,
            "{width}x{height}: {long}"
        );
        let more = long + 1;
        assert!(
            more * short(more) > MAX_JPEG_PIXELS || long == u64::from(MAX_PREVIEW_SIDE),
            "{width}x{height} could be larger than {long}"
        );
    }
    // A strip as long as nobody takes one.
    assert_eq!(side(100_000_000, 1), MAX_PREVIEW_SIDE);
}
