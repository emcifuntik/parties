//! A client under test: its process, and its window as a person uses it.
//!
//! Everything here goes through the client's MCP endpoint. A press is a
//! synthetic pointer press at a point of the window, which the toolkit
//! hit-tests like a real one: a control that is covered or outside its
//! list is not pressed. Text is typed or pasted into the focused input.
//! The real pointer, the real keyboard and the real clipboard are never
//! touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::mcp::{Answer, Discovery, Mcp, McpError};
use crate::motion::Motion;
use crate::proc::{Proc, ProcError};
use crate::tree::{Layout, Node, Rect};

/// Why a step could not be done. A scenario that meets one ends; the
/// runner reports it with a picture of every window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault(pub String);

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<McpError> for Fault {
    fn from(error: McpError) -> Self {
        Self(error.to_string())
    }
}

impl From<ProcError> for Fault {
    fn from(error: ProcError) -> Self {
        Self(error.to_string())
    }
}

impl From<std::io::Error> for Fault {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<String> for Fault {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl From<&str> for Fault {
    fn from(text: &str) -> Self {
        Self(text.to_owned())
    }
}

pub type Res<T> = Result<T, Fault>;

/// How long a client gets to open its window and its endpoint.
pub const START_TIMEOUT: Duration = Duration::from_secs(40);
/// How long something that should happen at once is waited for.
pub const SOON: Duration = Duration::from_secs(4);
/// How long something that takes a round trip to the server is waited
/// for.
pub const NETWORK: Duration = Duration::from_secs(12);
/// How often a wait looks again.
const POLL: Duration = Duration::from_millis(50);

/// What is recorded: the whole window, or the rectangle of an element.
#[derive(Clone, Debug)]
pub enum Area {
    Window,
    Element { id: String, margin: f32 },
    Rect(Rect),
}

/// The state of a client as `app_state` answers it.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub hash: String,
    /// The window's state: `state["join"]`, `state["me"]["muted"]`.
    pub state: Value,
    /// What the client asked of the system.
    pub system: Value,
    pub window: Value,
}

impl State {
    /// A field of the window's state by its path: `at("me.muted")`.
    #[must_use]
    pub fn at(&self, path: &str) -> &Value {
        path.split('.')
            .fold(&self.state, |value, part| &value[part])
    }
}

/// A running client.
#[derive(Debug)]
pub struct Client {
    pub name: String,
    proc: Mutex<Proc>,
    mcp: Mutex<Mcp>,
    shots: PathBuf,
    sheets: PathBuf,
    counter: AtomicU32,
    /// The size of the window and its scale, as the last layout said.
    bounds: Mutex<Option<(f32, f32, f32)>>,
    /// Where the window was started, and belongs between the steps: its
    /// top left corner in physical pixels of the screen.
    pub home: (i32, i32),
}

/// The rectangles of the windows that show, from `system.window` of the
/// state of a client: left, top, width, height.
fn rects_of(window: &Value) -> Vec<(i64, i64, i64, i64)> {
    window["fence"]["showing"]
        .as_array()
        .map(|rects| {
            rects
                .iter()
                .filter_map(|rect| {
                    Some((
                        rect[0].as_i64()?,
                        rect[1].as_i64()?,
                        rect[2].as_i64()?,
                        rect[3].as_i64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// How near to an edge of the window no button is pressed, in logical
/// pixels. The window has no frame of the system: its edges are handles
/// that resize it, and a press on one begins a resize of the system,
/// which holds the window's thread until a real mouse button comes up.
pub const EDGE: f32 = 10.0;

/// How a client is started.
#[derive(Clone, Debug)]
pub struct Start<'a> {
    pub name: &'a str,
    pub program: &'a Path,
    pub data_dir: &'a Path,
    /// Where its window opens, in physical pixels of the screen.
    pub position: (i32, i32),
    /// A join link, as the system passes one.
    pub link: Option<&'a str>,
    /// Where what it prints goes.
    pub log: &'a Path,
    /// The report's folders for screenshots and contact sheets.
    pub shots: &'a Path,
    pub sheets: &'a Path,
}

/// The arguments every client under test is started with: nothing of the
/// machine is used (no device, no key store of the system, no global
/// shortcut, no notification, no entry in the system, no tray icon) and
/// the window does not take the focus.
#[must_use]
pub fn arguments(data_dir: &Path, position: (i32, i32)) -> Vec<String> {
    let mut args: Vec<String> = vec!["--data-dir".to_owned(), data_dir.display().to_string()];
    args.extend(
        [
            "--keystore",
            "file",
            "--audio",
            "none",
            "--video",
            "none",
            "--no-hotkeys",
            "--no-notifications",
            "--no-autostart-change",
            "--no-tray",
            "--no-activate",
            "--mcp",
            "--position",
        ]
        .map(str::to_owned),
    );
    args.push(format!("{},{}", position.0, position.1));
    args
}

fn file_name(text: &str) -> String {
    let name: String = text
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let mut out = String::new();
    for character in name.chars() {
        if character == '-' && out.ends_with('-') {
            continue;
        }
        out.push(character);
    }
    out.trim_matches('-').chars().take(80).collect()
}

impl Client {
    /// Starts a client and opens a session with its endpoint.
    ///
    /// # Errors
    ///
    /// When the program does not start or its endpoint does not come up.
    pub fn start(start: &Start<'_>) -> Res<Self> {
        std::fs::create_dir_all(start.data_dir)?;
        let mut args = arguments(start.data_dir, start.position);
        if let Some(link) = start.link {
            args.push(link.to_owned());
        }
        let mut proc = Proc::start(start.name, start.program, &args, start.log)?;
        let file = Discovery::file_of(proc.pid())
            .ok_or("the system names no folder for the discovery file")?;
        let deadline = Instant::now() + START_TIMEOUT;
        let mcp = loop {
            if let Some(status) = proc.exited() {
                let said = std::fs::read_to_string(start.log).unwrap_or_default();
                return Err(
                    format!("client {} ended at once ({status}): {said}", start.name).into(),
                );
            }
            if file.exists()
                && let Ok(discovery) = Discovery::read(&file)
                && let Ok(mcp) = Mcp::connect(discovery)
            {
                break mcp;
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "client {} did not serve MCP within {START_TIMEOUT:?} ({} is missing or not answered)",
                    start.name,
                    file.display()
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let client = Self {
            name: start.name.to_owned(),
            proc: Mutex::new(proc),
            mcp: Mutex::new(mcp),
            shots: start.shots.to_path_buf(),
            sheets: start.sheets.to_path_buf(),
            counter: AtomicU32::new(1),
            bounds: Mutex::new(None),
            home: start.position,
        };
        client.wait_layout("the window is laid out", START_TIMEOUT, |layout| {
            !layout.nodes.is_empty()
        })?;
        Ok(client)
    }

    /// The process, for the list of what runs.
    pub fn with_proc<T>(&self, read: impl FnOnce(&mut Proc) -> T) -> T {
        read(&mut self.proc.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Calls a tool of the client.
    ///
    /// # Errors
    ///
    /// What the tool or the connection failed with.
    pub fn call(&self, tool: &str, arguments: Value) -> Result<Answer, McpError> {
        self.mcp
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .call(tool, arguments)
    }

    fn call_json(&self, tool: &str, arguments: Value) -> Res<Value> {
        Ok(self.call(tool, arguments)?.json()?)
    }

    pub fn state(&self) -> Res<State> {
        let value = self.call_json("app_state", json!({}))?;
        Ok(State {
            hash: value["hash"].as_str().unwrap_or_default().to_owned(),
            state: value["state"].clone(),
            system: value["system"].clone(),
            window: value["window"].clone(),
        })
    }

    pub fn layout(&self) -> Res<Layout> {
        let layout = Layout::from_json(&self.call_json("layout_tree", json!({}))?);
        if layout.width > 0.0 {
            *self.bounds.lock().unwrap_or_else(PoisonError::into_inner) =
                Some((layout.width, layout.height, layout.scale));
        }
        Ok(layout)
    }

    /// Refuses a point on an edge of the window, where a press would
    /// begin a resize ([`EDGE`]).
    fn off_the_edges(&self, x: f32, y: f32) -> Res<()> {
        let known = *self.bounds.lock().unwrap_or_else(PoisonError::into_inner);
        let (width, height, scale) = match known {
            Some(bounds) => bounds,
            None => {
                let layout = self.layout()?;
                (layout.width, layout.height, layout.scale)
            }
        };
        let edge = EDGE * scale;
        if x < edge || y < edge || x > width - edge || y > height - edge {
            return Err(format!(
                "[{}] no button is pressed at {x:.0},{y:.0}: it is on an edge of the window of {width:.0}x{height:.0}, where a press resizes it",
                self.name
            )
            .into());
        }
        Ok(())
    }

    /// Waits until the window has nothing left to draw, or `limit` is
    /// over: a page that animates by itself never comes to rest.
    pub fn settle_within(&self, limit: Duration) {
        let _ = self.call(
            "lurq_wait",
            json!({ "timeout_ms": limit.as_millis() as u64 }),
        );
    }

    pub fn settle(&self) {
        self.settle_within(Duration::from_millis(1500));
    }

    /// Waits for `frames` presented frames.
    pub fn frames(&self, frames: u32) {
        let _ = self.call("lurq_wait", json!({ "frames": frames, "timeout_ms": 1000 }));
    }

    /// Waits until `met` says yes to the state and the layout.
    ///
    /// # Errors
    ///
    /// When it does not within `timeout`: the fault names `what`.
    pub fn wait(
        &self,
        what: &str,
        timeout: Duration,
        met: impl Fn(&State, &Layout) -> bool,
    ) -> Res<(State, Layout)> {
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.state()?;
            let layout = self.layout()?;
            if met(&state, &layout) {
                return Ok((state, layout));
            }
            if Instant::now() >= deadline {
                return Err(
                    format!("[{}] waited {timeout:?} in vain for: {what}", self.name).into(),
                );
            }
            std::thread::sleep(POLL);
        }
    }

    pub fn wait_state(
        &self,
        what: &str,
        timeout: Duration,
        met: impl Fn(&State) -> bool,
    ) -> Res<State> {
        let deadline = Instant::now() + timeout;
        loop {
            let state = self.state()?;
            if met(&state) {
                return Ok(state);
            }
            if Instant::now() >= deadline {
                return Err(
                    format!("[{}] waited {timeout:?} in vain for: {what}", self.name).into(),
                );
            }
            std::thread::sleep(POLL);
        }
    }

    pub fn wait_layout(
        &self,
        what: &str,
        timeout: Duration,
        met: impl Fn(&Layout) -> bool,
    ) -> Res<Layout> {
        let deadline = Instant::now() + timeout;
        loop {
            let layout = self.layout()?;
            if met(&layout) {
                return Ok(layout);
            }
            if Instant::now() >= deadline {
                return Err(
                    format!("[{}] waited {timeout:?} in vain for: {what}", self.name).into(),
                );
            }
            std::thread::sleep(POLL);
        }
    }

    /// Waits for the element with `id` to be in the window.
    pub fn wait_id(&self, id: &str) -> Res<Layout> {
        self.wait_layout(&format!("#{id} to appear"), SOON, |layout| layout.has(id))
    }

    pub fn wait_gone(&self, id: &str) -> Res<Layout> {
        self.wait_layout(&format!("#{id} to go away"), SOON, |layout| !layout.has(id))
    }

    /// The element with `id`, scrolled to where it can be pressed.
    ///
    /// # Errors
    ///
    /// When there is none, or no part of it can be brought into view.
    pub fn reach(&self, id: &str) -> Res<Node> {
        let layout = self.layout()?;
        let node = layout
            .by_id(id)
            .ok_or_else(|| format!("[{}] there is no element #{id}", self.name))?;
        let seen = layout.visible_part(node);
        let (x, y) = node.rect.center();
        if seen.contains(x, y) {
            return Ok(node.clone());
        }
        // Out of view in something that scrolls: bring it in.
        let found = self.call("lurq_find_by_id", json!({ "id": id }))?;
        let handle = found
            .text
            .split_whitespace()
            .find(|word| word.starts_with("ref_"))
            .ok_or_else(|| format!("[{}] #{id} has no handle: {}", self.name, found.text))?
            .to_owned();
        self.call(
            "lurq_interact",
            json!({ "action": "scroll_to", "ref": handle }),
        )?;
        self.settle();
        let layout = self.layout()?;
        let node = layout
            .by_id(id)
            .ok_or_else(|| format!("[{}] #{id} went away while it was scrolled to", self.name))?;
        let seen = layout.visible_part(node);
        if seen.area() < 4.0 {
            return Err(format!(
                "[{}] #{id} cannot be brought into view: it is at {:.0},{:.0} {:.0}x{:.0} in a window of {:.0}x{:.0}",
                self.name, node.rect.x, node.rect.y, node.rect.w, node.rect.h, layout.width, layout.height
            )
            .into());
        }
        let mut node = node.clone();
        // Press the part that is seen.
        if !seen.contains(node.rect.center().0, node.rect.center().1) {
            node.rect = seen;
        }
        Ok(node)
    }

    pub fn click_at(&self, x: f32, y: f32) -> Res<()> {
        self.off_the_edges(x, y)?;
        self.call(
            "lurq_interact",
            json!({ "action": "click", "x": x, "y": y }),
        )?;
        Ok(())
    }

    pub fn right_click_at(&self, x: f32, y: f32) -> Res<()> {
        self.off_the_edges(x, y)?;
        self.call(
            "lurq_interact",
            json!({ "action": "click", "x": x, "y": y, "button": "right" }),
        )?;
        Ok(())
    }

    pub fn double_click_at(&self, x: f32, y: f32) -> Res<()> {
        self.off_the_edges(x, y)?;
        self.call(
            "lurq_interact",
            json!({ "action": "double_click", "x": x, "y": y }),
        )?;
        Ok(())
    }

    /// Moves the pointer to a point of the window.
    pub fn hover_at(&self, x: f32, y: f32) -> Res<()> {
        self.call("lurq_interact", json!({ "action": "move", "x": x, "y": y }))?;
        Ok(())
    }

    /// Presses the element with `id` in its middle and lets the window
    /// come to rest.
    pub fn click(&self, id: &str) -> Res<()> {
        let node = self.reach(id)?;
        let (x, y) = node.rect.center();
        self.click_at(x, y)?;
        self.settle();
        Ok(())
    }

    /// Presses the element with `id` when the window has one.
    pub fn click_if_there(&self, id: &str) -> Res<bool> {
        if self.layout()?.has(id) {
            self.click(id)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Types `text` into the focused input, key by key.
    pub fn type_text(&self, text: &str) -> Res<()> {
        self.call("lurq_interact", json!({ "action": "type", "text": text }))?;
        self.settle();
        Ok(())
    }

    /// Pastes `text` into the focused input, as from the clipboard.
    pub fn paste(&self, text: &str) -> Res<()> {
        self.call("lurq_interact", json!({ "action": "paste", "text": text }))?;
        self.settle();
        Ok(())
    }

    /// Presses a key, with modifiers held ("ctrl", "shift", "alt").
    pub fn key(&self, key: &str, modifiers: &[&str]) -> Res<()> {
        self.call(
            "lurq_interact",
            json!({ "action": "key", "key": key, "modifiers": modifiers }),
        )?;
        self.settle();
        Ok(())
    }

    pub fn escape(&self) -> Res<()> {
        self.key("Escape", &[])
    }

    /// Turns the wheel over a point; a positive `delta_y` moves the
    /// content up.
    pub fn wheel(&self, x: f32, y: f32, delta_y: f32) -> Res<()> {
        self.call(
            "lurq_interact",
            json!({ "action": "wheel", "x": x, "y": y, "delta_y": delta_y }),
        )?;
        self.settle();
        Ok(())
    }

    /// Drags with the left button from one point to another.
    pub fn drag(&self, from: (f32, f32), to: (f32, f32)) -> Res<()> {
        self.off_the_edges(from.0, from.1)?;
        self.call(
            "lurq_interact",
            json!({ "action": "drag", "x": from.0, "y": from.1, "to_x": to.0, "to_y": to.1 }),
        )?;
        self.settle();
        Ok(())
    }

    /// Presses the input with `id`, empties it and types `text`.
    pub fn fill(&self, id: &str, text: &str) -> Res<()> {
        self.click(id)?;
        self.key("a", &["ctrl"])?;
        self.key("Backspace", &[])?;
        if !text.is_empty() {
            self.type_text(text)?;
        }
        Ok(())
    }

    fn numbered(&self, folder: &Path, name: &str) -> PathBuf {
        let number = self.counter.fetch_add(1, Ordering::Relaxed);
        folder.join(format!("{number:03}-{}-{}.png", self.name, file_name(name)))
    }

    fn save_picture(&self, answer: &Answer, name: &str) -> Res<PathBuf> {
        let picture = answer
            .image
            .as_deref()
            .ok_or_else(|| format!("[{}] the screenshot has no picture", self.name))?;
        std::fs::create_dir_all(&self.shots)?;
        let path = self.numbered(&self.shots, name);
        std::fs::write(&path, picture)?;
        Ok(path)
    }

    /// Saves a picture of the window into the report.
    pub fn shot(&self, name: &str) -> Res<PathBuf> {
        let answer = self.call("lurq_screenshot", json!({}))?;
        self.save_picture(&answer, name)
    }

    /// Saves a picture of a rectangle of the window, cut to the window.
    pub fn shot_of(&self, name: &str, rect: Rect, margin: f32) -> Res<PathBuf> {
        let layout = self.layout()?;
        let wanted = Rect::new(
            rect.x - margin,
            rect.y - margin,
            rect.w + 2.0 * margin,
            rect.h + 2.0 * margin,
        )
        .intersection(&layout.window());
        if wanted.area() < 1.0 {
            return self.shot(name);
        }
        let answer = self.call(
            "lurq_screenshot",
            json!({ "region": {
                "x": wanted.x.floor(), "y": wanted.y.floor(),
                "width": wanted.w.ceil(), "height": wanted.h.ceil(),
            } }),
        )?;
        self.save_picture(&answer, name)
    }

    /// The bytes of a picture of a rectangle of the window, for a caller
    /// that compares pictures rather than keeps them.
    pub fn picture_of(&self, rect: Rect) -> Res<Vec<u8>> {
        let answer = self.call(
            "lurq_screenshot",
            json!({ "region": {
                "x": rect.x.floor(), "y": rect.y.floor(),
                "width": rect.w.ceil(), "height": rect.h.ceil(),
            } }),
        )?;
        answer
            .image
            .ok_or_else(|| format!("[{}] the screenshot has no picture", self.name).into())
    }

    /// A picture that is taken when it can be: a report is better with a
    /// step and no picture than without the step.
    pub fn shot_or_none(&self, name: &str) -> Vec<PathBuf> {
        self.shot(name).into_iter().collect()
    }

    /// Starts recording frames of `area`. The first frame is the picture
    /// as it is now.
    pub fn record(&self, area: &Area, frames: u32) -> Res<()> {
        let mut arguments = json!({ "frames": frames });
        match area {
            Area::Window => arguments["max_width"] = json!(960),
            Area::Element { id, margin } => {
                arguments["element_id"] = json!(id);
                arguments["margin"] = json!(margin);
            }
            Area::Rect(rect) => {
                arguments["rect"] =
                    json!({ "x": rect.x, "y": rect.y, "width": rect.w, "height": rect.h });
            }
        }
        self.call("record_frames", arguments)?;
        // The frame the recording begins with is on its way: let it be
        // presented before anything is pressed.
        self.frames(1);
        Ok(())
    }

    /// Ends the recording once no frame came for `idle`, or after
    /// `limit`, and folds it into a contact sheet in the report.
    pub fn sheet(&self, name: &str, idle: Duration, limit: Duration) -> Res<Motion> {
        std::fs::create_dir_all(&self.sheets)?;
        let path = self.numbered(&self.sheets, name);
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let answer = self.call_json(
            "frames_sheet",
            json!({
                "dir": self.sheets.display().to_string(),
                "name": stem,
                "idle_ms": idle.as_millis() as u64,
                "timeout_ms": limit.as_millis() as u64,
                "cell_width": 300,
            }),
        )?;
        let mut motion = Motion::from_json(&answer);
        motion.sheet = path;
        Ok(motion)
    }

    /// The ids of the elements a press does something to, as the toolkit
    /// sees it: those with a handler for a press.
    pub fn buttons(&self) -> Res<Vec<String>> {
        let value = self.call_json(
            "lurq_inspect",
            json!({ "role": "button", "max_nodes": 4000, "max_depth": 96 }),
        )?;
        Ok(value["matches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| node["id"].as_str().map(str::to_owned))
            .collect())
    }

    /// The windows of the client as `lurq_windows` lists them.
    pub fn windows(&self) -> Res<Vec<Value>> {
        let value = self.call_json("lurq_windows", json!({}))?;
        Ok(value["windows"].as_array().cloned().unwrap_or_default())
    }

    /// The main window as `lurq_windows` describes it.
    pub fn main_window(&self) -> Res<Value> {
        self.windows()?
            .into_iter()
            .find(|window| window["id"] == "main")
            .ok_or_else(|| format!("[{}] the client has no main window", self.name).into())
    }

    /// Asks for a size of the window in screenshot pixels and answers
    /// with the size it has afterwards.
    pub fn resize(&self, width: u32, height: u32) -> Res<(u32, u32)> {
        // A refusal is an answer too: the system may hold the window to
        // another size, which the caller reads back.
        let _ = self.call("lurq_resize", json!({ "width": width, "height": height }));
        self.settle();
        let layout = self.layout()?;
        Ok((layout.width.round() as u32, layout.height.round() as u32))
    }

    /// Where the windows of the client that show are, as the system says
    /// it: left, top, width and height in physical pixels of the screen.
    /// What the toolkit believes about its window is not asked: it
    /// believes a move that the system refused.
    pub fn rects(&self) -> Res<Vec<(i64, i64, i64, i64)>> {
        let state = self.state()?;
        Ok(rects_of(&state.system["window"]))
    }

    /// Where the main window is and how large: the largest of the
    /// windows that show.
    pub fn place(&self) -> Res<(i64, i64, i64, i64)> {
        self.rects()?
            .into_iter()
            .max_by_key(|(_, _, width, height)| width * height)
            .ok_or_else(|| format!("[{}] no window of the client shows", self.name).into())
    }

    /// Moves the window: its top left corner, in physical pixels of the
    /// screen. Waits until the system says that it is there.
    pub fn move_window(&self, x: i32, y: i32) -> Res<()> {
        self.call("window_mode", json!({ "mode": "normal", "x": x, "y": y }))?;
        self.wait_state("the window to be where it was sent", SOON, |state| {
            rects_of(&state.system["window"])
                .iter()
                .any(|(left, top, ..)| (*left, *top) == (i64::from(x), i64::from(y)))
        })?;
        self.settle();
        Ok(())
    }

    /// Out of every mode and back to where the window was started.
    pub fn go_home(&self) -> Res<()> {
        let window = self.main_window()?;
        if window["maximized"] == true
            || window["full_screen"] == true
            || window["minimized"] == true
        {
            self.window_mode("normal")?;
        }
        let (x, y, ..) = self.place()?;
        if (x, y) != (i64::from(self.home.0), i64::from(self.home.1)) {
            self.move_window(self.home.0, self.home.1)?;
        }
        Ok(())
    }

    /// The client's fence around the main monitor: the windows it is
    /// around, the changes of a window's place it refused, and the
    /// windows it saw on the main monitor and sent back. `None` when the
    /// client has no fence.
    pub fn fence(&self) -> Res<Option<(u64, u64, u64)>> {
        let state = self.state()?;
        let fence = &state.system["window"]["fence"];
        Ok(
            match (
                fence["windows"].as_u64(),
                fence["refused"].as_u64(),
                fence["breaches"].as_u64(),
            ) {
                (Some(windows), Some(refused), Some(breaches)) => {
                    Some((windows, refused, breaches))
                }
                _ => None,
            },
        )
    }

    /// What is wrong with where the windows are, when something is: the
    /// main one is in front, one reaches the main monitor, or the fence
    /// had to act. The main monitor has its corner at 0,0 and the
    /// windows of a run are to the left of it.
    pub fn strayed(&self) -> Res<Option<String>> {
        let state = self.state()?;
        let window = &state.system["window"];
        let mut wrong = Vec::new();
        if window["in_front"] == true {
            wrong.push("it is in front".to_owned());
        }
        for (x, y, width, height) in rects_of(window) {
            if x + width > crate::world::MAIN_MONITOR_REACH {
                wrong.push(format!(
                    "a window of {width}x{height} at {x},{y} reaches to x {} of the screen, onto the main monitor",
                    x + width
                ));
            }
        }
        match self.fence()? {
            Some((0, ..)) => wrong.push("its fence is around no window".to_owned()),
            Some((_, 0, 0)) => {}
            Some((_, refused, breaches)) => wrong.push(format!(
                "its fence refused {refused} changes that led onto the main monitor and saw a window there {breaches} times"
            )),
            None => wrong.push("it has no fence around the main monitor".to_owned()),
        }
        Ok((!wrong.is_empty()).then(|| format!("{}; the window: {window}", wrong.join("; "))))
    }

    pub fn window_mode(&self, mode: &str) -> Res<()> {
        self.call("window_mode", json!({ "mode": mode }))?;
        std::thread::sleep(Duration::from_millis(300));
        self.settle();
        Ok(())
    }

    /// Says whether somebody looks at the window. A window of a run never
    /// has the focus, which is how the client tells otherwise.
    pub fn attend(&self, attended: bool) -> Res<()> {
        self.call("system_attend", json!({ "attended": attended }))?;
        Ok(())
    }

    /// Queues the answer of the next file dialog of a kind.
    pub fn answer_dialog(&self, dialog: &str, paths: &[&Path]) -> Res<()> {
        let paths: Vec<String> = paths
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        self.call(
            "system_answer_dialog",
            json!({ "dialog": dialog, "paths": paths }),
        )?;
        Ok(())
    }

    /// Whether a point of the screen is on a monitor.
    pub fn point_on_screen(&self, x: i32, y: i32) -> Res<bool> {
        let value = self.call_json("system_point_on_screen", json!({ "x": x, "y": y }))?;
        Ok(value["on_screen"].as_bool() == Some(true))
    }

    /// Asks the window to close, as its close button does, and waits for
    /// the program to end. Answers with whether it ended by itself, and
    /// cleanly.
    pub fn close(&self) -> Res<bool> {
        let _ = self.call("lurq_interact", json!({ "action": "request_close" }));
        let status = self.with_proc(|proc| proc.wait_exit(Duration::from_secs(15)));
        Ok(status.is_some_and(|status| status.success()))
    }

    /// Whether the program still runs.
    pub fn runs(&self) -> bool {
        self.with_proc(|proc| proc.exited().is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_under_test_uses_nothing_of_the_machine() {
        let args = arguments(Path::new("work/a"), (-30000, 200));
        let line = args.join(" ");
        for flag in [
            "--data-dir work/a",
            "--keystore file",
            "--audio none",
            "--video none",
            "--no-hotkeys",
            "--no-notifications",
            "--no-autostart-change",
            "--no-tray",
            "--no-activate",
            "--mcp",
            "--position -30000,200",
        ] {
            assert!(line.contains(flag), "{flag} in {line}");
        }
    }

    #[test]
    fn a_name_becomes_a_file_name() {
        assert_eq!(
            file_name("Settings / Voice & audio @ 1280x720"),
            "settings-voice-audio-1280x720"
        );
        assert_eq!(file_name("  --  "), "");
    }

    #[test]
    fn a_field_of_the_state_is_read_by_its_path() {
        let state = State {
            hash: String::new(),
            state: json!({"me": {"muted": true, "room": null}}),
            system: Value::Null,
            window: Value::Null,
        };
        assert_eq!(state.at("me.muted"), &json!(true));
    }
}
