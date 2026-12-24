//! Where the program was: the addresses of the calls and the modules they lie
//! in. Nothing here allocates: a trace is also taken inside a crash.

/// The most calls of a trace: the innermost ones.
pub(crate) const MAX_FRAMES: usize = 64;
/// The most modules of a trace.
pub(crate) const MAX_IMAGES: usize = 32;
/// The longest name of a module kept.
pub(crate) const MAX_NAME: usize = 48;
/// The longest identity of a module: a build id of Linux.
pub(crate) const MAX_ID: usize = 20;
/// What stands for a call that lies in no module. The address itself is not
/// kept: a broken pointer or a stack that was written over makes an "address"
/// of whatever lay in memory, a key or a message.
const NOWHERE: u64 = 0;

/// Whose a module is, which decides whether it is told which one it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The program itself.
    Own,
    /// The operating system or a driver, from the folder of the system.
    System,
    /// Anything else that is loaded into the program: it says what else is
    /// installed on the machine, so neither its name nor its identity is kept.
    #[default]
    Other,
}

/// A module in memory, with what finds its debug information: no path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Image {
    pub(crate) base: u64,
    pub(crate) size: u64,
    pub(crate) owner: Owner,
    /// The identity the linker gave it.
    pub(crate) id: Short<MAX_ID>,
    /// Windows alone: how often the debug information was written, and the
    /// time stamp of the module.
    pub(crate) age: u32,
    pub(crate) stamp: u32,
    /// The file name of a module of the system; empty for any other.
    pub(crate) name: Short<MAX_NAME>,
}

impl Image {
    /// A module of somebody else.
    pub(crate) fn of_others(base: u64, size: u64) -> Self {
        Self {
            base,
            size,
            ..Self::default()
        }
    }

    pub(crate) fn holds(&self, address: u64) -> bool {
        (self.base..self.base.saturating_add(self.size)).contains(&address)
    }
}

/// At most `N` bytes, in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Short<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Default for Short<N> {
    fn default() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }
}

impl<const N: usize> Short<N> {
    /// The first `N` of `bytes`.
    pub(crate) fn of(bytes: impl IntoIterator<Item = u8>) -> Self {
        let mut short = Self::default();
        for (slot, byte) in short.bytes.iter_mut().zip(bytes) {
            *slot = byte;
            short.len += 1;
        }
        short
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }
}

/// The calls, innermost first, and the modules they lie in.
#[derive(Debug)]
pub(crate) struct Trace {
    frames: [u64; MAX_FRAMES],
    frame_count: usize,
    images: [Image; MAX_IMAGES],
    image_count: usize,
}

impl Default for Trace {
    fn default() -> Self {
        Self {
            frames: [0; MAX_FRAMES],
            frame_count: 0,
            images: [Image::default(); MAX_IMAGES],
            image_count: 0,
        }
    }
}

impl Trace {
    pub(crate) fn frames(&self) -> &[u64] {
        self.frames.get(..self.frame_count).unwrap_or_default()
    }

    pub(crate) fn images(&self) -> &[Image] {
        self.images.get(..self.image_count).unwrap_or_default()
    }

    /// Adds the next outer call; `false` once there is no room.
    pub(crate) fn push_frame(&mut self, address: u64) -> bool {
        let Some(slot) = self.frames.get_mut(self.frame_count) else {
            return false;
        };
        *slot = address;
        self.frame_count += 1;
        true
    }

    /// Adds a module; `false` once there is no room.
    pub(crate) fn push_image(&mut self, image: Image) -> bool {
        let Some(slot) = self.images.get_mut(self.image_count) else {
            return false;
        };
        *slot = image;
        self.image_count += 1;
        true
    }

    /// Begins anew.
    #[cfg(target_os = "linux")]
    pub(crate) fn clear(&mut self) {
        self.frame_count = 0;
        self.image_count = 0;
    }

    /// Drops the calls before `address`, which are those of the handler of
    /// the crash. Without the address among them it is put before them all.
    #[cfg(any(test, target_os = "linux"))]
    pub(crate) fn begin_at(&mut self, address: u64) {
        let found = self.frames().iter().position(|frame| *frame == address);
        if let Some(found) = found {
            self.frames.copy_within(found..self.frame_count, 0);
            self.frame_count -= found;
        } else {
            self.frames.copy_within(..MAX_FRAMES - 1, 1);
            self.frames[0] = address;
            self.frame_count = MAX_FRAMES.min(self.frame_count + 1);
        }
    }

    /// The module `address` lies in, if it is one of the trace.
    pub(crate) fn module_of(&self, address: u64) -> Option<&Image> {
        self.images().iter().find(|image| image.holds(address))
    }

    /// Forgets every address that lies in none of the modules, once these are
    /// known. The innermost call may be such a one, a call through a broken
    /// pointer; from the next one on the calls are guesses, and they end
    /// there.
    pub(crate) fn keep_to_modules(&mut self) {
        let is_known = |trace: &Self, address: u64| trace.module_of(address).is_some();
        let outer = self.frames().get(1..).unwrap_or_default();
        if let Some(lost) = outer.iter().position(|frame| !is_known(self, *frame)) {
            self.frame_count = lost + 1;
        }
        if let Some(first) = self.frames().first().copied()
            && !is_known(self, first)
        {
            self.frames[0] = NOWHERE;
        }
    }

    /// Whether a call lies in `from..to`.
    #[cfg(unix)]
    pub(crate) fn touches(&self, from: u64, to: u64) -> bool {
        self.frames().iter().any(|frame| (from..to).contains(frame))
    }

    /// The place of the innermost call that lies in a module, the same in
    /// every start of one build: how far into the module it lies.
    pub(crate) fn innermost(&self) -> Option<u64> {
        self.frames()
            .iter()
            .find_map(|frame| Some(frame - self.module_of(*frame)?.base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(frames: impl IntoIterator<Item = u64>) -> Trace {
        let mut trace = Trace::default();
        for frame in frames {
            trace.push_frame(frame);
        }
        trace
    }

    #[test]
    fn a_trace_is_bounded() {
        let mut full = trace(0..1000);
        assert_eq!(full.frames().len(), MAX_FRAMES);
        assert!(!full.push_frame(1));
        for _ in 0..1000 {
            full.push_image(Image::default());
        }
        assert_eq!(full.images().len(), MAX_IMAGES);
        assert_eq!(Short::<4>::of(*b"parties").as_slice(), b"part");
    }

    #[test]
    fn the_handler_is_not_part_of_the_crash() {
        let mut found = trace([1, 2, 30, 40]);
        found.begin_at(30);
        assert_eq!(found.frames(), [30, 40]);
        let mut lost = trace([1, 2]);
        lost.begin_at(30);
        assert_eq!(lost.frames(), [30, 1, 2]);
        let mut full = trace(1..1000);
        full.begin_at(0);
        assert_eq!(full.frames().len(), MAX_FRAMES);
        assert_eq!(full.frames()[..2], [0, 1]);
    }

    #[test]
    fn a_place_does_not_depend_on_where_the_module_was_loaded() {
        let at = |base: u64| {
            let mut trace = trace([base + 0x20]);
            trace.push_image(Image {
                base,
                size: 0x100,
                ..Image::default()
            });
            assert!(trace.module_of(base + 0xff).is_some());
            assert!(trace.module_of(base + 0x100).is_none());
            trace.innermost()
        };
        assert_eq!(at(0x1000), Some(0x20));
        assert_eq!(at(0x1000), at(0x7000));
    }

    #[test]
    fn what_lies_in_no_module_is_forgotten() {
        let word = u64::from_ne_bytes(*b"see you ");
        let kept = |frames: &[u64]| {
            let mut trace = trace(frames.iter().copied());
            trace.push_image(Image::of_others(0x1000, 0x100));
            trace.keep_to_modules();
            trace.frames().to_vec()
        };
        assert_eq!(kept(&[0x1010, 0x1020]), [0x1010, 0x1020]);
        // A call through a broken pointer, from a place that is known.
        assert_eq!(kept(&[word, 0x1020]), [NOWHERE, 0x1020]);
        assert_eq!(kept(&[0x1010, word, word, 0x1020]), [0x1010]);
        assert_eq!(kept(&[word, word]), [NOWHERE]);
        assert_eq!(kept(&[]), [] as [u64; 0]);
    }
}
