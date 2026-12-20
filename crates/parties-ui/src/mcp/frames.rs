//! `record_frames` and `frames_sheet`: the frames an interaction presents,
//! as one picture and as numbers.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lurq::app::Tree;
use lurq::app::profiler::{
    ProfilingHandle, RecordingOptions, ScreenshotOptions, SessionId, SessionStatus,
};
use lurq::mcp::{McpTool, McpToolCtx};
use serde_json::{Value, json};

use super::sheet::{self, Crop, Frame};
use super::{SCOPE, number, text};

/// The most frames one recording keeps.
pub const MAX_FRAMES: usize = 240;
/// How many frames a recording keeps when the call does not say.
pub const DEFAULT_FRAMES: usize = 48;
/// The longest `frames_sheet` waits for a recording to end.
pub const MAX_WAIT: Duration = Duration::from_secs(60);
/// How long `frames_sheet` waits when the call does not say.
pub const DEFAULT_WAIT: Duration = Duration::from_secs(4);
/// The memory the frames of one recording may take: frames are kept
/// smaller rather than fewer when they would pass it.
pub const FRAMES_BUDGET: u64 = 640 * 1024 * 1024;
/// The widest a frame of a whole window is kept when the call does not
/// say; a recording of a rectangle keeps its pixels as they are.
pub const DEFAULT_FRAME_WIDTH: u32 = 1280;

/// How often `frames_sheet` looks whether the recording has its frames.
const POLL: Duration = Duration::from_millis(8);
/// How long the frames that were presented get to be read back from the
/// graphics card once the recording is over.
const READBACK_GRACE: Duration = Duration::from_millis(120);

/// A recording that runs.
struct Recording {
    number: u64,
    session: SessionId,
    /// The window whose frames are kept, as lurq names it.
    window: String,
    frames: usize,
    /// The rectangle to keep, and the size of the window it was measured
    /// in, both in physical pixels.
    crop: Option<([f32; 4], [f32; 2])>,
}

/// The recordings of a window: one at a time.
pub(super) struct Recorder {
    profiling: ProfilingHandle,
    running: Mutex<Option<Recording>>,
    next: AtomicU64,
}

impl Recorder {
    pub(super) fn new(profiling: ProfilingHandle) -> Arc<Self> {
        Arc::new(Self {
            profiling,
            running: Mutex::new(None),
            next: AtomicU64::new(1),
        })
    }

    fn take(&self) -> Option<Recording> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Ends the recording that runs, if one does, and forgets its frames.
    fn abandon(&self) {
        if let Some(recording) = self.take() {
            let _ = self.profiling.end(recording.session);
        }
    }
}

/// The size of the main window in physical pixels, from its last layout.
fn window_size(tree: &Tree) -> Option<[f32; 2]> {
    let scale = tree.scale_factor();
    tree.last_layout()
        .map(|layout| [layout.size.width * scale, layout.size.height * scale])
}

pub(super) fn record_tool(recorder: Arc<Recorder>) -> McpTool {
    McpTool::new("record_frames")
        .description(
            "Start recording the next frames the window presents: the whole window, or \
             the rectangle of an element (`element_id`, grown by `margin` pixels) or \
             `rect`, in screenshot pixels. One frame is drawn at once, so frame 0 is the \
             picture as it is now. Answers at once with `recording`; do the interaction, \
             then call frames_sheet. A recording that runs already is dropped. Only \
             frames that are presented are recorded: a window that draws nothing records \
             nothing, and a window whose only change is a live picture (a stream, a \
             camera preview) records almost nothing: compare `window.frames` of \
             app_state before and after to see how many frames the window drew.",
        )
        .scope(SCOPE)
        .input_schema(json!({
            "type": "object",
            "properties": {
                "frames": {
                    "type": "integer", "minimum": 2, "maximum": MAX_FRAMES,
                    "description": format!("How many frames to keep (default {DEFAULT_FRAMES})")
                },
                "element_id": { "type": "string", "description": "Record the rectangle of this element of the main window" },
                "margin": { "type": "number", "description": "Pixels added around the element's rectangle (default 0)" },
                "rect": {
                    "type": "object",
                    "description": "Record this rectangle, in screenshot pixels",
                    "properties": {
                        "x": { "type": "number" }, "y": { "type": "number" },
                        "width": { "type": "number" }, "height": { "type": "number" }
                    },
                    "required": ["x", "y", "width", "height"]
                },
                "window": { "type": "string", "description": "The window to record, as lurq_windows names it (default \"main\")" },
                "max_width": {
                    "type": "integer", "minimum": 64,
                    "description": format!("Frames of a whole window are kept at most this wide (default {DEFAULT_FRAME_WIDTH})")
                }
            }
        }))
        .handler(move |ctx, args| record(ctx, &recorder, &args))
}

fn record(ctx: &mut McpToolCtx<'_>, recorder: &Recorder, args: &Value) -> Result<Value, String> {
    let frames = number(args, "frames")
        .map_or(DEFAULT_FRAMES, |frames| frames as usize)
        .clamp(2, MAX_FRAMES);
    let window = text(args, "window").unwrap_or("main").to_owned();
    let scale = ctx.tree.scale_factor();
    let size = window_size(ctx.tree).filter(|_| window == "main");
    let margin = number(args, "margin").unwrap_or(0.0).max(0.0) as f32;
    let rect = if let Some(id) = text(args, "element_id") {
        let bounds = ctx
            .tree
            .get_element_by_id_mut(id)
            .ok_or_else(|| format!("no element with id {id:?}"))?
            .bounds()
            .ok_or_else(|| format!("element {id:?} is not laid out yet"))?;
        Some([
            bounds.x * scale - margin,
            bounds.y * scale - margin,
            bounds.width * scale + 2.0 * margin,
            bounds.height * scale + 2.0 * margin,
        ])
    } else if let Some(rect) = args.get("rect") {
        let field = |name: &str| {
            number(rect, name)
                .map(|value| value as f32)
                .ok_or("rect needs numeric x, y, width and height")
        };
        Some([field("x")?, field("y")?, field("width")?, field("height")?])
    } else {
        None
    };
    let crop = match (rect, size) {
        (Some(rect), Some(size)) => Some((rect, size)),
        (Some(_), None) => {
            return Err("a rectangle can only be recorded in the main window".to_owned());
        }
        (None, _) => None,
    };
    // A rectangle keeps the pixels of the window as they are, unless that
    // many frames of it would pass the budget; a whole window is kept
    // smaller to begin with.
    let (max_width, max_height) = if let Some((_, [width, height])) = crop {
        let (width, height) = (f64::from(width.max(1.0)), f64::from(height.max(1.0)));
        let bytes = width * height * 4.0 * frames as f64;
        let shrink = (FRAMES_BUDGET as f64 / bytes).sqrt().min(1.0);
        (
            (width * shrink).ceil() as u32,
            (height * shrink).ceil() as u32,
        )
    } else {
        let wanted = number(args, "max_width").map_or(DEFAULT_FRAME_WIDTH, |width| width as u32);
        (wanted.clamp(64, 8192), 8192)
    };
    recorder.abandon();
    let started = recorder
        .profiling
        .start_recording(RecordingOptions {
            max_bytes: FRAMES_BUDGET * 2,
            screenshots: Some(ScreenshotOptions {
                // Every frame: the limit is a frame a millisecond.
                max_per_second: 1000,
                max_width,
                max_height,
            }),
            ..RecordingOptions::default()
        })
        .map_err(|error| format!("the recording could not start: {error:?}"))?;
    let number = recorder.next.fetch_add(1, Ordering::Relaxed);
    *recorder
        .running
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(Recording {
        number,
        session: started.id,
        window: window.clone(),
        frames,
        crop,
    });
    // The picture as it is, before whatever the test does next.
    ctx.tree.request_redraw();
    Ok(json!({
        "recording": number,
        "window": window,
        "frames": frames,
        "rect": rect,
        "window_size": size,
    }))
}

pub(super) fn sheet_tool(recorder: Arc<Recorder>) -> McpTool {
    McpTool::new("frames_sheet")
        .description(
            "End the recording record_frames started and fold its frames into one \
             contact sheet: a PNG grid written to `dir`, each cell labelled with the \
             frame's number and its time in ms since the first (yellow when the frame \
             differs from the one before). Waits until the recording has its frames, \
             until no frame came for `idle_ms`, or for `timeout_ms`, whichever is \
             first. Answers with `sheet` (the path), `verdict` (`still`, `jump_cut` or \
             `animated`: at least two frames between the first picture and the last, \
             none covering more than 0.7 of the way, over 40 ms or more), `progress` \
             per frame (how far it is on that way, 0 to 1) and `transit` (the frames \
             between, the largest step, when the way began and ended, and `took_ms`: \
             that time and one frame of the way more, for the frame before it began), \
             `times_ms`, \
             `changed` and `step` \
             per frame, and the measures: `changed_frames` (frames that differ from \
             their predecessor), `largest_step_share` (the largest change between two \
             consecutive frames against the change from the first frame to the last: \
             about 1 for a jump cut, far below for an animation), \
             `largest_step_share_of_path` (against the sum of all steps), \
             `first_change_ms`, `last_change_ms`, and `frame_ms` (min, avg, max between \
             frames from the first change on).",
        )
        .scope(SCOPE)
        .input_schema(json!({
            "type": "object",
            "properties": {
                "dir": { "type": "string", "description": "The directory the sheet is written to (made if missing)" },
                "name": { "type": "string", "description": "The file name without its extension (default frames-<recording>)" },
                "idle_ms": { "type": "integer", "minimum": 1, "description": "Stop once no frame came for this long (default 250)" },
                "timeout_ms": { "type": "integer", "minimum": 1, "description": "Stop after this long at the latest (default 4000, at most 60000)" },
                "stride": { "type": "integer", "minimum": 1, "description": "The sheet shows every stride-th frame, and the last (default 1); the measures are of every frame" },
                "columns": { "type": "integer", "minimum": 1, "description": "Cells in a row (default: a sheet about as wide as high)" },
                "cell_width": { "type": "integer", "minimum": 16, "description": "The width of a cell in pixels (default 320)" }
            },
            "required": ["dir"]
        }))
        .async_handler(move |args| {
            let recorder = Arc::clone(&recorder);
            async move { finish(&recorder, &args).await }
        })
}

fn screenshots(status: &SessionStatus) -> u64 {
    status
        .recording
        .map_or(0, |recording| recording.screenshots)
}

/// What the call asked the sheet to look like.
struct SheetOptions {
    dir: PathBuf,
    name: String,
    stride: usize,
    columns: u32,
    cell_width: u32,
}

async fn finish(recorder: &Recorder, args: &Value) -> Result<Value, String> {
    let dir = PathBuf::from(text(args, "dir").ok_or("`dir` is required")?);
    let Some(recording) = recorder.take() else {
        return Err("no recording runs: call record_frames first".to_owned());
    };
    let idle = Duration::from_millis(number(args, "idle_ms").map_or(250, |ms| ms as u64).max(1));
    let timeout = number(args, "timeout_ms")
        .map_or(DEFAULT_WAIT, |ms| Duration::from_millis(ms as u64))
        .min(MAX_WAIT);
    let called = Instant::now();
    let mut last_count = 0_u64;
    let mut last_frame = called;
    let ended_by = loop {
        let Ok(status) = recorder.profiling.status(recording.session) else {
            break "closed";
        };
        let count = screenshots(&status);
        if count != last_count {
            last_count = count;
            last_frame = Instant::now();
        }
        if status
            .recording
            .is_some_and(|recording| recording.stopped_at_limit)
        {
            break "limit";
        }
        if count >= recording.frames as u64 {
            break "frames";
        }
        if last_frame.elapsed() >= idle {
            break "idle";
        }
        if called.elapsed() >= timeout {
            break "timeout";
        }
        tokio::time::sleep(POLL).await;
    };
    if ended_by != "frames" {
        // What was presented last may still be on its way back.
        tokio::time::sleep(READBACK_GRACE).await;
    }
    let report = recorder
        .profiling
        .end(recording.session)
        .map_err(|error| format!("the recording could not be read: {error:?}"))?;
    let options = SheetOptions {
        dir,
        name: text(args, "name")
            .map_or_else(|| format!("frames-{}", recording.number), str::to_owned),
        stride: number(args, "stride")
            .map_or(1, |stride| stride as usize)
            .max(1),
        columns: number(args, "columns").map_or(0, |columns| columns as u32),
        cell_width: number(args, "cell_width").map_or(320, |width| width as u32),
    };
    // Cropping, comparing and encoding take a while: not on the thread
    // that serves the other calls.
    tokio::task::spawn_blocking(move || {
        let mut shots: Vec<_> = report
            .screenshots
            .iter()
            .filter(|shot| shot.window == recording.window)
            .collect();
        shots.sort_by(|a, b| a.captured_ms.total_cmp(&b.captured_ms));
        shots.truncate(recording.frames);
        let start = shots.first().map_or(0.0, |shot| shot.captured_ms);
        let frames: Vec<Frame> = shots
            .iter()
            .map(|shot| {
                let frame = Frame {
                    at_ms: shot.captured_ms - start,
                    width: shot.width,
                    height: shot.height,
                    rgba: shot.rgba.clone(),
                };
                match recording.crop {
                    Some((rect, size)) => frame.cropped(crop_of(rect, size, &frame)),
                    None => frame,
                }
            })
            .collect();
        write_sheet(
            &frames,
            &options,
            recording.number,
            &recording.window,
            ended_by,
        )
    })
    .await
    .map_err(|error| format!("the sheet could not be made: {error}"))?
}

/// The rectangle `rect` of a window of `size` in the pixels of `frame`,
/// which may be kept smaller than the window.
fn crop_of(rect: [f32; 4], size: [f32; 2], frame: &Frame) -> Crop {
    let across = frame.width as f32 / size[0].max(1.0);
    let down = frame.height as f32 / size[1].max(1.0);
    let left = (rect[0] * across).floor().max(0.0);
    let top = (rect[1] * down).floor().max(0.0);
    let right = ((rect[0] + rect[2]) * across).ceil().max(left + 1.0);
    let bottom = ((rect[1] + rect[3]) * down).ceil().max(top + 1.0);
    Crop {
        x: left as u32,
        y: top as u32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    }
}

fn write_sheet(
    frames: &[Frame],
    options: &SheetOptions,
    recording: u64,
    window: &str,
    ended_by: &str,
) -> Result<Value, String> {
    let Some(first) = frames.first() else {
        return Err(format!(
            "no frame of window {window:?} was presented while the recording ran"
        ));
    };
    let measures = sheet::measure(frames);
    let picture = sheet::contact_sheet(
        frames,
        &measures.steps,
        options.stride,
        options.columns,
        options.cell_width,
    );
    std::fs::create_dir_all(&options.dir)
        .map_err(|error| format!("{} could not be made: {error}", options.dir.display()))?;
    let path = options.dir.join(format!("{}.png", options.name));
    image::save_buffer_with_format(
        &path,
        &picture.rgba,
        picture.width,
        picture.height,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(|error| format!("{} could not be written: {error}", path.display()))?;
    let round = |value: f64| (value * 100.0).round() / 100.0;
    Ok(json!({
        "sheet": path,
        "recording": recording,
        "window": window,
        "ended_by": ended_by,
        "frames": frames.len(),
        "frame_size": [first.width, first.height],
        "sheet_size": [picture.width, picture.height],
        "shown": picture.shown,
        "times_ms": frames.iter().map(|frame| round(frame.at_ms)).collect::<Vec<_>>(),
        "changed": measures.steps.iter().map(sheet::Difference::differs).collect::<Vec<_>>(),
        "step": measures.steps.iter().map(|step| step.amount).collect::<Vec<_>>(),
        "step_pixels": measures.steps.iter().map(|step| step.pixels).collect::<Vec<_>>(),
        "changed_frames": measures.changed_frames,
        "total_change": measures.total.amount,
        "total_pixels": measures.total.pixels,
        "path_change": measures.path,
        "largest_step": measures.largest_step,
        "largest_step_frame": measures.largest_step_frame,
        "largest_step_share": measures.largest_step_share,
        "largest_step_share_of_path": measures.largest_step_share_of_path,
        "first_change_ms": measures.first_change_ms.map(round),
        "last_change_ms": measures.last_change_ms.map(round),
        "verdict": measures.verdict().name(),
        "progress": measures.progress.iter().map(|&at| round(at)).collect::<Vec<_>>(),
        "transit": measures.transit.map(|transit| json!({
            "between_frames": transit.between_frames,
            "largest_step": round(transit.largest_step),
            "began_ms": round(transit.began_ms),
            "ended_ms": round(transit.ended_ms),
            "took_ms": round(transit.took_ms()),
        })),
        "frame_ms": measures.frame_ms.map(|(min, avg, max)| json!({
            "min": round(min), "avg": round(avg), "max": round(max),
        })),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_of_the_window_is_found_in_a_smaller_frame() {
        let frame = Frame {
            at_ms: 0.0,
            width: 500,
            height: 250,
            rgba: Vec::new(),
        };
        // The window is 1000 by 500: the frame is half of it each way.
        let crop = crop_of([100.0, 50.0, 201.0, 100.0], [1000.0, 500.0], &frame);
        assert_eq!(
            crop,
            Crop {
                x: 50,
                y: 25,
                width: 101,
                height: 50
            }
        );
        // A rectangle left of the window starts at its edge.
        let crop = crop_of([-20.0, -20.0, 40.0, 40.0], [1000.0, 500.0], &frame);
        assert_eq!((crop.x, crop.y, crop.width, crop.height), (0, 0, 10, 10));
    }

    #[test]
    fn a_sheet_is_written_with_its_measures() {
        let dir = std::env::temp_dir().join(format!("parties-mcp-sheet-{}", std::process::id()));
        let frame = |at_ms: f64, value: u8| Frame {
            at_ms,
            width: 32,
            height: 16,
            rgba: [value, value, value, 255].repeat(32 * 16),
        };
        let frames = [frame(0.0, 0), frame(16.0, 100), frame(33.0, 200)];
        let options = SheetOptions {
            dir: dir.clone(),
            name: "probe".to_owned(),
            stride: 1,
            columns: 0,
            cell_width: 32,
        };
        let answer = write_sheet(&frames, &options, 3, "main", "frames").unwrap();
        assert_eq!(answer["frames"], 3);
        assert_eq!(answer["changed_frames"], 2);
        assert_eq!(answer["largest_step_share"], 0.5);
        assert_eq!(answer["times_ms"], json!([0.0, 16.0, 33.0]));
        assert_eq!(answer["frame_ms"]["max"], 17.0);
        // Two steps of the same size: one frame between the pictures,
        // which is no animation.
        assert_eq!(answer["progress"], json!([0.0, 0.5, 1.0]));
        assert_eq!(answer["transit"]["between_frames"], 1);
        assert_eq!(answer["verdict"], "jump_cut");
        assert_eq!(answer["ended_by"], "frames");
        let path = dir.join("probe.png");
        let picture = image::open(&path).unwrap();
        assert_eq!(
            json!([picture.width(), picture.height()]),
            answer["sheet_size"]
        );
        std::fs::remove_dir_all(&dir).unwrap();
        // Without frames there is nothing to fold.
        assert!(write_sheet(&[], &options, 3, "main", "idle").is_err());
    }
}
