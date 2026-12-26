//! What the examples share that take pictures of their own window: when a
//! picture may be taken, how it is waited for, and where a click goes.

use std::{
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use lurq::app::{Tree, window::WindowHandle};

/// The earliest moment of a capture: the window has been shown and laid out.
pub const CAPTURE_AFTER: Duration = Duration::from_millis(700);
/// How long the frames that show the decoded pictures get before the capture.
pub const CAPTURE_SETTLE: Duration = Duration::from_millis(400);
/// How often the harness checks where the capture stands.
pub const CAPTURE_POLL: Duration = Duration::from_millis(100);

/// The window of the harness, for what runs outside its components: the
/// loop's tick asks it for frames.
#[derive(Clone, Default)]
pub struct WindowSlot(Arc<Mutex<Option<WindowHandle>>>);

impl PartialEq for WindowSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl WindowSlot {
    pub fn get(&self) -> Option<WindowHandle> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set(&self, window: WindowHandle) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(window);
    }
}

/// Where a capture stands.
#[derive(Clone, Copy)]
enum Stage {
    /// Waiting for the first frames and for the pictures to decode.
    Settling,
    /// Every picture is decoded; waiting for the frames that show them.
    Decoded(Instant),
    /// The capture was requested; waiting for the file.
    Requested,
}

/// One picture of the window. Pictures decode on worker threads: it is
/// taken once none is pending and the frames that show them have been
/// drawn.
pub struct Capture {
    path: PathBuf,
    started: Instant,
    stage: Stage,
}

impl Capture {
    pub fn new(path: PathBuf) -> Self {
        // The file that appears says that the picture is there.
        let _ = std::fs::remove_file(&path);
        Self {
            path,
            started: Instant::now(),
            stage: Stage::Settling,
        }
    }

    /// Does what is due. Whether the picture is in its file. `decoded` runs
    /// once, before the last frames ahead of the picture.
    pub fn poll(&mut self, window: &WindowHandle, decoded: impl FnOnce()) -> bool {
        match self.stage {
            Stage::Settling => {
                let all = lurq::images::wait_for_decoded_images(Duration::ZERO);
                if all && self.started.elapsed() >= CAPTURE_AFTER {
                    decoded();
                    self.stage = Stage::Decoded(Instant::now());
                }
                false
            }
            Stage::Decoded(at) => {
                if at.elapsed() >= CAPTURE_SETTLE {
                    window.screenshot(self.path.clone());
                    self.stage = Stage::Requested;
                }
                false
            }
            Stage::Requested => is_written(&self.path),
        }
    }
}

/// Whether the picture at `path` has been written.
pub fn is_written(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|file| file.len() > 0)
}

/// The middle of the element with `id`, in physical pixels, as the tree
/// takes the pointer. `None` while the window has no such element.
pub fn center(tree: &mut Tree, id: &str) -> Option<(f32, f32)> {
    let bounds = tree.get_element_by_id_mut(id)?.bounds()?;
    let scale = tree.scale_factor();
    Some((
        (bounds.x + bounds.width / 2.0) * scale,
        (bounds.y + bounds.height / 2.0) * scale,
    ))
}

/// The two numbers of an option like `390x844` or `-1200,80`.
pub fn pair<T: FromStr>(text: &str, between: char) -> Option<(T, T)> {
    let (first, second) = text.split_once(between)?;
    Some((first.trim().parse().ok()?, second.trim().parse().ok()?))
}
