//! The window as a test drives it (feature `mcp`).
//!
//! lurq can serve an MCP endpoint from inside the window: screenshots, the
//! element tree, synthetic pointer and keyboard input, waiting for frames,
//! resizing, on `127.0.0.1` behind a token it writes to a discovery file
//! (`lurq::mcp`). [`enable`] starts it and adds what a test of this client
//! needs on top, as tools of the scope `parties`:
//!
//! | Tool | What it does |
//! |---|---|
//! | `app_state` | The state of the window ([`crate::ShellState`]) as JSON, read from its `Debug` text ([`debug_json`]), with a hash of it, and what the host adds |
//! | `record_frames` | Starts recording the frames the window presents, whole or the rectangle of an element; one extra frame is drawn at once, so the recording begins with the picture as it is |
//! | `frames_sheet` | Waits for the recording to end, folds the frames into one contact sheet (a PNG it writes), and answers with its path, the time of each frame and the measures that tell an animation from a jump cut ([`sheet`]) |
//! | `layout_tree` | Every element with its tag, id, classes, text and exact bounds, for a layout audit |
//! | `window_mode` | Maximises, restores, minimises the window or makes it fill its screen |
//!
//! and the tools of the host ([`McpOptions::tools`]): the platform shell
//! adds what only it knows (the clipboard a test reads, the file dialogs a
//! test answers).
//!
//! Recording is two tools because of who may wait. A tool that reads the
//! tree runs on the window's thread and must answer at once; the frames
//! come later, while the test does what it records. So `record_frames`
//! starts and answers, and `frames_sheet`, which needs no tree, waits off
//! the window's thread and does the heavy work there.
//!
//! A recording is the toolkit's own: lurq's profiler keeps a copy of every
//! frame a window presents while a recording with screenshots runs
//! (`lurq::app::profiler`), read back after the present, so that the frame
//! itself does not wait.
//!
//! Nothing here is in a build that ships: the feature is off by default,
//! `apps/parties-desktop` refuses it in a release build, and without
//! `--mcp` on its command line nothing listens.

pub mod debug_json;
mod frames;
mod label;
mod layout;
pub mod sheet;
mod state;

use std::sync::Arc;

use lurq::app::Tree;
use lurq::mcp::{McpConfig, McpHandle, McpTool, Scope};
use serde_json::Value;

use crate::ShellModel;
use crate::window::Host;

pub use frames::{
    DEFAULT_FRAME_WIDTH, DEFAULT_FRAMES, DEFAULT_WAIT, FRAMES_BUDGET, MAX_FRAMES, MAX_WAIT,
};
pub use layout::{MAX_LAYOUT_NODES, MAX_LAYOUT_TEXT};

/// The scope of the tools of this module and of the host.
pub const SCOPE: &str = "parties";

/// What the host adds to `app_state`, under `"system"`.
pub type HostState = Arc<dyn Fn() -> Value + Send + Sync>;

/// What a tool of the host runs.
pub type HostRun = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// A tool of the host: it runs on the window's thread and must not wait.
#[derive(Clone)]
pub struct HostTool {
    pub name: &'static str,
    pub description: &'static str,
    /// The JSON schema of its arguments.
    pub input: Value,
    /// It changes nothing.
    pub read_only: bool,
    pub run: HostRun,
}

/// How the window serves MCP.
#[derive(Clone, Default)]
pub struct McpOptions {
    /// A fixed port on `127.0.0.1`; the system's choice when `None`.
    pub port: Option<u16>,
    /// What the host knows that a test asserts on.
    pub state: Option<HostState>,
    /// The tools of the host.
    pub tools: Vec<HostTool>,
}

impl core::fmt::Debug for McpOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("McpOptions")
            .field("port", &self.port)
            .field("tools", &self.tools.len())
            .finish_non_exhaustive()
    }
}

pub(crate) fn number(args: &Value, name: &str) -> Option<f64> {
    args.get(name).and_then(Value::as_f64)
}

pub(crate) fn text<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// Starts lurq's MCP server on `tree`, the tree of the main window, with
/// the tools of this module and of the host. `window` is the main window as
/// the host holds it.
pub(crate) fn enable(
    tree: &mut Tree,
    model: &ShellModel,
    window: Option<Host>,
    options: McpOptions,
) -> McpHandle {
    let recorder = frames::Recorder::new(tree.profiling_handle());
    let mut config = McpConfig::new()
        .scopes([
            Scope::Observe,
            Scope::Interact,
            Scope::Navigate,
            Scope::custom(SCOPE),
        ])
        .app_name("parties")
        .instructions(
            "Parties adds: app_state (the window's state as JSON), record_frames then \
             frames_sheet (a contact sheet of the frames an interaction presents, with \
             measures), layout_tree (every element with exact bounds), window_mode. \
             Record an animation in three calls: record_frames, the interaction, \
             frames_sheet.",
        )
        .tool(state::tool(model.clone(), options.state.clone()))
        .tool(frames::record_tool(Arc::clone(&recorder)))
        .tool(frames::sheet_tool(recorder))
        .tool(layout::tree_tool());
    if let Some(window) = window {
        config = config.tool(layout::window_mode_tool(window));
    }
    if let Some(port) = options.port {
        config = config.port(port);
    }
    for tool in options.tools {
        let run = tool.run;
        let mut registered = McpTool::new(tool.name)
            .description(tool.description)
            .scope(SCOPE)
            .input_schema(tool.input)
            .handler(move |_ctx, args| run(&args));
        if tool.read_only {
            registered = registered.read_only();
        }
        config = config.tool(registered);
    }
    tree.enable_mcp(config)
}
