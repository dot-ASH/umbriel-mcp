mod actions;
mod aiming;
mod approval;
mod capture_target;
mod capturing;
mod checked_actions;
mod compositor;
mod config_change;
mod config_edit;
mod desktop;
mod doctor;
mod handles;
mod input;
mod input_gate;
mod ipc;
mod keyboard;
mod listing;
mod live_state;
mod placement;
mod profile;
mod recording;
mod register;
mod rules;
mod saving;
mod screen;
mod seat;
mod setting;
mod text_search;
mod uninstall;
mod update;
mod wayland_display;
mod window_capture;
mod workspaces;

use base64::prelude::{BASE64_STANDARD, Engine};
use capture_target::{CaptureTarget, Purpose};
use capturing::Tools;
use clap::Parser;
use desktop::Desktop;
use profile::Profile;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{Peer, RoleServer};
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use std::sync::Arc;

fn failed(error: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(format!("{error:#}"), None)
}

fn as_pretty_json(value: serde_json::Value) -> Result<String, ErrorData> {
    serde_json::to_string_pretty(&value).map_err(|cause| failed(cause.into()))
}

const DEFAULT_KEPT_BACKUPS: u32 = 5;
const FOCUS_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const FOCUS_POLL: std::time::Duration = std::time::Duration::from_millis(25);

fn wait_for_keyboard_focus(window_id: &str, pointer_was_warped: bool) -> anyhow::Result<String> {
    let deadline = std::time::Instant::now() + FOCUS_WAIT;
    loop {
        let holder = seat::keyboard_holder_now();
        if holder.window_id() == Some(window_id) {
            return Ok(format!("ok: {window_id} now has keyboard focus"));
        }
        if std::time::Instant::now() >= deadline {
            return Err(anyhow::anyhow!(
                "window {window_id} did not receive keyboard focus within {} seconds ({}). {} \
                 Typing now would not reach {window_id}.",
                FOCUS_WAIT.as_secs(),
                holder.who_holds_it(),
                seat::why_focus_did_not_move(&holder, pointer_was_warped)
            ));
        }
        std::thread::sleep(FOCUS_POLL);
    }
}

const DEFAULT_SCROLL_NOTCHES: i32 = 3;

fn wheel_turn_text(turn: input::WheelTurn) -> String {
    let unit = if turn.notches == 1 {
        "notch"
    } else {
        "notches"
    };
    format!("scrolled {} {} {unit}", turn.direction.name(), turn.notches)
}

fn crashed_tool_error(tool: &str, crash: tokio::task::JoinError) -> ErrorData {
    let reason = match crash.try_into_panic() {
        Ok(payload) => payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_owned()),
        Err(cancelled) => cancelled.to_string(),
    };
    ErrorData::internal_error(
        format!(
            "{tool} failed inside umbriel-mcp ({reason}). This is a bug; please report it at \
             https://github.com/dot-ASH/umbriel-mcp/issues. Other tools still work."
        ),
        None,
    )
}

fn start_program(launch: &approval::Launch) -> Result<(), ErrorData> {
    match launch {
        approval::Launch::App(command) => {
            ipc::perform(&actions::CompositorAction::spawn(command)).map_err(failed)
        }
        approval::Launch::Action(action) => ipc::perform_text(action).map_err(failed),
    }
}

fn tool_answer(answer: Result<String, String>) -> Result<String, ErrorData> {
    answer.map_err(|reason| ErrorData::internal_error(reason, None))
}

fn workspaces_of(desktop: &Desktop) -> Result<&[workspaces::Workspace], ErrorData> {
    desktop.workspaces().map_err(failed)
}

fn with_positions(
    mut listing: serde_json::Value,
    known: &[workspaces::Workspace],
    workspace_id_field: &str,
    position_field: &str,
) -> serde_json::Value {
    for entry in listing.as_array_mut().into_iter().flatten() {
        let position = entry
            .get(workspace_id_field)
            .and_then(serde_json::Value::as_str)
            .and_then(|id| known.iter().find(|workspace| workspace.id == id))
            .map(workspaces::Workspace::position);
        if let (Some(position), Some(fields)) = (position, entry.as_object_mut()) {
            fields.insert(position_field.to_owned(), serde_json::json!(position));
        }
    }
    listing
}

fn refused(reason: String) -> ErrorData {
    ErrorData::invalid_request(reason, None)
}

fn locked_session_refusal(tool: &str) -> String {
    format!(
        "`{tool}` cannot run while the session is locked, so nothing was done. The lock screen \
         holds the keyboard and your windows are hidden behind it; ask the user to unlock first. \
         Read-only tools such as input_state and list_windows still work."
    )
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct WindowFilter {
    /// Also include every field Umbriel reports (effects, tabs, scratchpad and so on); omit for
    /// the brief form
    detail: Option<bool>,
    /// Workspace (ws) to list: a position such as "4" for "ws 4" (that workspace on every monitor),
    /// a name, a monitor and position such as "HDMI-A-1:4", or the id from list_workspaces
    workspace: Option<String>,
    /// Only list windows on this output, such as "DP-1"
    output: Option<String>,
    /// Only list windows of this application id, such as "firefox" (case does not matter)
    app_id: Option<String>,
    /// Only list windows owned by this process id
    pid: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct DetailRequest {
    /// Also include every field Umbriel reports; omit for the brief form
    detail: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct WorkspaceTarget {
    /// Workspace (ws): a position such as "2" (on the focused monitor unless output is given), a
    /// name, a monitor and position such as "DP-1:2", or the id from list_workspaces
    workspace: String,
    /// Restrict the selection to this output, such as "HDMI-A-1"
    output: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct WindowTarget {
    /// Window id from list_windows; omit to act on the focused window
    window_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FocusedWindowGuard {
    /// Only act if this window has keyboard focus; otherwise nothing is done
    window_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FocusTarget {
    /// Window id from list_windows
    window_id: String,
    /// Also warp the pointer onto the window
    warp_cursor: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ResizeRequest {
    /// Which edge to move: left, right, up or down
    edge: String,
    /// Signed fraction between -0.9 and 0.9
    delta: f64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RawAction {
    /// An action with its arguments as list_actions shows them, such as "overview-toggle" or
    /// "workspace-switch 2 --output DP-1"; the older "workspace-switch:2/DP-1" form also works
    action: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SpawnRequest {
    /// Command line to run
    command: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct PointerPosition {
    /// Screen x in logical pixels, or relative to window_id's top-left, or a pixel of the capture
    /// image
    x: i32,
    /// Screen y in logical pixels, or relative to window_id's top-left, or a pixel of the capture
    /// image
    y: i32,
    #[serde(flatten)]
    place: PointerPlace,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
struct PointerPlace {
    /// Make x and y relative to this window's top-left, in logical pixels; refused if it is not
    /// on screen
    window_id: Option<String>,
    /// Make x and y pixels of this screenshot's image, using the handle screenshot returned (such
    /// as "c7"); refused when what it shows has moved or changed since
    capture: Option<String>,
}

impl PointerPlace {
    fn space(&self) -> Result<aiming::PointSpace<'_>, ErrorData> {
        aiming::PointSpace::chosen(self.window_id.as_deref(), self.capture.as_deref())
            .map_err(|reason| ErrorData::invalid_params(reason, None))
    }
}

fn refused_aim(reason: String) -> ErrorData {
    ErrorData::invalid_params(reason, None)
}

fn move_pointer_onto(aimed: &aiming::Aim) -> Result<(), ErrorData> {
    let (x, y) = aimed.point;
    let moving = format!("could not move the pointer to screen ({x}, {y})");
    let motion = aimed
        .motion()
        .map_err(|reason| ErrorData::internal_error(format!("{moving}: {reason}"), None))?;
    input::move_pointer(motion).map_err(|error| failed(error.context(moving)))
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ClickRequest {
    /// left, right, middle or side
    button: Option<String>,
    /// Issue a double click
    double: Option<bool>,
    /// Click at this x instead of where the pointer is: logical screen pixels, or relative to
    /// window_id or capture
    x: Option<i32>,
    /// Click at this y instead of where the pointer is: logical screen pixels, or relative to
    /// window_id or capture
    y: Option<i32>,
    #[serde(flatten)]
    place: PointerPlace,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ScrollRequest {
    /// up, down, left or right; down by default
    direction: Option<String>,
    /// Wheel notches to turn, 1 to 100; 3 by default
    amount: Option<i32>,
    /// Scroll at this x instead of where the pointer is: logical screen pixels, or relative to
    /// window_id or capture
    x: Option<i32>,
    /// Scroll at this y instead of where the pointer is: logical screen pixels, or relative to
    /// window_id or capture
    y: Option<i32>,
    #[serde(flatten)]
    place: PointerPlace,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct DragRequest {
    from_x: i32,
    from_y: i32,
    to_x: i32,
    to_y: i32,
    /// left, right, middle or side
    button: Option<String>,
    #[serde(flatten)]
    place: PointerPlace,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct TypeRequest {
    /// Literal text to type into the focused surface
    text: String,
    /// Only type if this window has keyboard focus; otherwise nothing is typed
    window_id: Option<String>,
    /// Delay between keystrokes in milliseconds
    delay_ms: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct KeyRequest {
    /// Chord such as "ctrl+c", "alt+Tab" or "Return"
    keys: String,
    /// Only press if this window has keyboard focus; otherwise nothing is pressed
    window_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
struct RegionRequest {
    /// Left edge in logical screen pixels
    x: i64,
    /// Top edge in logical screen pixels
    y: i64,
    /// Width in logical pixels
    width: u32,
    /// Height in logical pixels
    height: u32,
}

impl From<RegionRequest> for screen::Region {
    fn from(region: RegionRequest) -> Self {
        Self {
            x: region.x,
            y: region.y,
            width: region.width,
            height: region.height,
        }
    }
}

fn area_from(
    output: Option<String>,
    window_id: Option<String>,
    region: Option<RegionRequest>,
) -> Result<screen::Area, ErrorData> {
    screen::Area::from_choice(output, window_id, region.map(Into::into))
        .map_err(|error| ErrorData::invalid_params(error.to_string(), None))
}

fn nothing_taken(message: String) -> input_gate::Captured<CallToolResult> {
    input_gate::Captured::NothingTaken(CallToolResult::success(vec![ContentBlock::text(message)]))
}

fn marked_as_error(error: ErrorData) -> CallToolResponse {
    let mut result = CallToolResult::error(vec![ContentBlock::text(error.message)]);
    result.structured_content = error.data;
    result.into()
}

fn with_facts(mut result: CallToolResult, facts: serde_json::Value) -> CallToolResult {
    result.structured_content = Some(facts);
    result
}

fn saved_where(
    save_to: Option<&str>,
    shot: &screen::Capture,
) -> Result<Option<std::path::PathBuf>, ErrorData> {
    save_to
        .map(|path| saving::save_png(path, &shot.native_png))
        .transpose()
        .map_err(|error| ErrorData::invalid_params(format!("{error:#}"), None))
}

fn saved_note(saved_to: Option<&std::path::Path>) -> String {
    saved_to
        .map(|path| format!("\nSaved the full-resolution capture to {}.", path.display()))
        .unwrap_or_default()
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CaptureRequest {
    /// Capture only this output, such as "HDMI-A-1"
    output: Option<String>,
    /// Capture only this window id, even if it is on a workspace that is not shown. Prefer this
    /// over whole-monitor captures: it is sharper and leaves out the user's other windows
    window_id: Option<String>,
    /// Capture only this rectangle of the screen, to zoom in on a detail at full resolution
    region: Option<RegionRequest>,
    /// Also save the full-resolution capture as a PNG at this absolute path (or ~/...); an
    /// existing file is replaced only if it is a PNG
    save_to: Option<String>,
    /// Downscale so the image is at most this wide
    max_width: Option<u32>,
    /// True only when the user asked for this screenshot without saying what to capture: they
    /// then choose the whole screen, a monitor or a window. Leave false when you capture for your
    /// own purposes, so you are never kept waiting.
    ask_user_what_to_capture: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RecordingRequest {
    /// Record this whole output, such as "DP-1"
    output: Option<String>,
    /// Record the screen area of this window; it must be on screen
    window_id: Option<String>,
    /// True only when the user asked for this recording without saying what to record: they then
    /// choose a monitor or a window. Leave false when you start a recording yourself, so you are
    /// never kept waiting.
    ask_user_what_to_capture: Option<bool>,
    /// Also record audio (default false)
    audio: Option<bool>,
    /// Stop automatically after this many seconds, 1 to 3600 (default 30). Pass the length the
    /// user asked for, if any.
    duration_seconds: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct TextSearchRequest {
    /// Text to look for on screen, matched case-insensitively
    target: String,
    /// Restrict the search to this output
    output: Option<String>,
    /// Restrict the search to this window; faster and more precise than searching a monitor
    window_id: Option<String>,
    /// Restrict the search to this rectangle of the screen
    region: Option<RegionRequest>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct TextWaitRequest {
    /// Text to wait for, matched case-insensitively
    target: String,
    /// Watch only this output
    output: Option<String>,
    /// Watch only this window
    window_id: Option<String>,
    /// Watch only this rectangle of the screen
    region: Option<RegionRequest>,
    /// Give up after this many milliseconds (default 10000, at most 30000)
    timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ChangeWaitRequest {
    /// Watch only this output
    output: Option<String>,
    /// Watch only this window
    window_id: Option<String>,
    /// Watch only this rectangle of the screen
    region: Option<RegionRequest>,
    /// Give up after this many milliseconds (default 10000, at most 30000)
    timeout_ms: Option<u64>,
    /// How long the picture must stay still to count as settled, in milliseconds (default 500,
    /// at most 5000)
    settle_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ActionFilter {
    /// Only list actions whose name, description or group contains this text, such as "workspace"
    filter: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct OptionQuery {
    /// Words that must all appear in the option path, such as "gap" or "blur enabled"; omit for a
    /// per-section summary
    query: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ConfigSection {
    /// Only return this section and its subsections, such as "keybinds", "layout" or "window_rule"
    section: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct KeybindRequest {
    /// Key chord as Umbriel writes it, such as "Mod+F" or "Mod+Shift+Return"
    chord: String,
    /// Umbriel action, as listed by list_actions, such as "window-toggle-fullscreen" or "spawn:kitty"
    action: String,
    /// Repeat the action while the keys are held; omit to keep Umbriel's default
    repeat: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct OptionChange {
    /// Setting key from config_options, such as "layout.gap" or "output.DP-1.scale"
    key: String,
    /// New value: a number, true/false, a string, or a list, matching the setting's type
    value: serde_json::Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct OptionKey {
    /// Setting key to reset to Umbriel's default, such as "layout.gap"
    key: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct NewRule {
    /// Rule list: window_rule, layer_rule, workspace, scratchpad, input.device or
    /// security_context_rule
    list: String,
    /// The rule as a JSON object, such as {"match": {"app_id": "^mpv$"}, "default_floating": true};
    /// config_options with the list name as query shows the fields
    rule: serde_json::Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ReplacedRule {
    /// Rule list, such as window_rule
    list: String,
    /// Which entry, counting from 1 in the order read_config shows them
    position: usize,
    /// The complete new rule as a JSON object; it replaces the whole entry
    rule: serde_json::Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RulePosition {
    /// Rule list, such as window_rule
    list: String,
    /// Which entry, counting from 1 in the order read_config shows them
    position: usize,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ConfirmationCode {
    /// Confirmation code returned with the previewed change
    confirmation: String,
    /// Whether the user wants a backup of the previous config kept; omit to keep one
    backup: Option<bool>,
    /// True only if the user explicitly said to stop asking for config changes for the rest of
    /// this session; never set it on your own
    allow_rest_of_session: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LaunchConfirmation {
    /// Confirmation code returned by launch_app or run_action
    confirmation: String,
    /// True only if the user explicitly said to stop asking about programs for the rest of this
    /// session; never set it on your own
    allow_rest_of_session: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct KeybindChord {
    /// Key chord to unbind, such as "Mod+F"
    chord: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ClipboardWriteRequest {
    text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LayoutRequest {
    /// scrolling, dwindle, master or stacking (floating on older Umbriel)
    mode: String,
}

#[derive(Clone)]
struct UmbrielServer {
    profile: Profile,
    keep_backups: usize,
    pending_changes: Arc<approval::PendingChanges>,
    recorder: Arc<recording::Recorder>,
    camera: Arc<capturing::Camera>,
    pending_launches: Arc<approval::PendingLaunches>,
}

enum Chosen {
    Target {
        output: Option<String>,
        window_id: Option<String>,
        seconds: Option<u32>,
    },
    Nothing(String),
}

fn focused_or_first_output() -> anyhow::Result<String> {
    let desktop = Desktop::fresh();
    let enabled = desktop.enabled_outputs()?;
    enabled
        .iter()
        .find(|output| output.focused)
        .or_else(|| enabled.first())
        .map(|output| output.name.clone())
        .ok_or_else(|| anyhow::anyhow!("Umbriel reports no enabled output to record"))
}

fn recording_area(
    output: Option<String>,
    window_id: Option<String>,
) -> anyhow::Result<(capture_target::RecordingArea, String)> {
    if let Some(id) = window_id {
        let placement = placement::window_placement(&Desktop::fresh(), &id)?;
        if !placement.shown_on_screen {
            return Err(anyhow::anyhow!(
                "window {id} is not on screen; a recording captures a screen area, so switch to \
                 its workspace first or record a monitor"
            ));
        }
        let description = format!("the screen area of window {id} ({})", placement.geometry());
        return Ok((
            capture_target::RecordingArea::Region {
                geometry: placement.geometry(),
            },
            description,
        ));
    }
    let name = match output {
        Some(name) => name,
        None => focused_or_first_output()?,
    };
    let description = format!("monitor {name}");
    Ok((capture_target::RecordingArea::Output(name), description))
}

impl UmbrielServer {
    fn new(profile: Profile, keep_backups: u32) -> Self {
        Self {
            profile,
            keep_backups: keep_backups as usize,
            pending_changes: Arc::default(),
            recorder: Arc::default(),
            camera: Arc::default(),
            pending_launches: Arc::default(),
        }
    }

    fn aimed(
        &self,
        place: &PointerPlace,
        x: i32,
        y: i32,
        desktop: &Desktop,
    ) -> Result<aiming::Aim, ErrorData> {
        let handles = self.camera.handles();
        aiming::aim(place.space()?, x, y, desktop, &handles).map_err(refused_aim)
    }

    fn aimed_if_given(
        &self,
        place: &PointerPlace,
        x: Option<i32>,
        y: Option<i32>,
        desktop: &Desktop,
    ) -> Result<Option<aiming::Aim>, ErrorData> {
        let handles = self.camera.handles();
        aiming::aim_if_given(
            place.window_id.as_deref(),
            place.capture.as_deref(),
            (x, y),
            desktop,
            &handles,
        )
        .map_err(refused_aim)
    }

    async fn choose_target(
        &self,
        peer: &Peer<RoleServer>,
        output: &Option<String>,
        window_id: &Option<String>,
        ask_user: Option<bool>,
        purpose: Purpose,
        seconds: Option<u32>,
    ) -> Result<Chosen, ErrorData> {
        let already_chosen = output.is_some() || window_id.is_some();
        if already_chosen || ask_user != Some(true) {
            return Ok(Chosen::Target {
                output: output.clone(),
                window_id: window_id.clone(),
                seconds,
            });
        }
        let ask_length = purpose == Purpose::Recording && seconds.is_none();
        let choices = {
            let desktop = Desktop::fresh();
            capture_target::capture_choices(
                desktop.outputs().map_err(failed)?,
                desktop.windows().map_err(failed)?,
                purpose,
            )
        };
        match approval::ask_what_to_capture(peer, purpose, &choices, ask_length)
            .await
            .map_err(failed)?
        {
            approval::CaptureAnswer::Chosen {
                target,
                seconds: chosen_seconds,
            } => {
                let seconds = seconds.or(chosen_seconds);
                let (output, window_id) = match target {
                    CaptureTarget::WholeScreen => (None, None),
                    CaptureTarget::Output(name) => (Some(name), None),
                    CaptureTarget::Window(id) => (None, Some(id)),
                };
                Ok(Chosen::Target {
                    output,
                    window_id,
                    seconds,
                })
            }
            approval::CaptureAnswer::NotChosen(message) => {
                Err(ErrorData::invalid_request(message, None))
            }
            approval::CaptureAnswer::NoDialog => {
                let length_question = if ask_length {
                    format!(
                        " Also ask how long to record (default {}) and pass it as \
                         duration_seconds.",
                        capture_target::human_duration(capture_target::DEFAULT_RECORDING_SECONDS)
                    )
                } else {
                    String::new()
                };
                Ok(Chosen::Nothing(format!(
                    "Nothing was captured yet. This client cannot ask the user directly, so ask \
                     them what to capture, then call this tool again with their choice and \
                     ask_user_what_to_capture unset.{length_question}\n{}",
                    capture_target::choices_for_the_model(&choices)
                )))
            }
        }
    }

    async fn launch_after_asking(
        &self,
        peer: &Peer<RoleServer>,
        launch: approval::Launch,
    ) -> Result<String, ErrorData> {
        match approval::ask_before_launching(peer, &self.pending_launches, &launch)
            .await
            .map_err(failed)?
        {
            approval::LaunchDecision::Start { asked } => {
                start_program(&launch)?;
                let how = if asked {
                    ""
                } else {
                    " without asking, because the user allowed starting programs for the rest of \
                     this session"
                };
                Ok(format!("Started {:?}{how}.", launch.program()))
            }
            approval::LaunchDecision::HeldForConfirmation(message) => Ok(message),
        }
    }

    async fn area_to_capture(
        &self,
        peer: &Peer<RoleServer>,
        request: &CaptureRequest,
    ) -> Result<Result<screen::Area, String>, ErrorData> {
        let area = area_from(
            request.output.clone(),
            request.window_id.clone(),
            request.region.clone(),
        )?;
        if area != screen::Area::WholeScreen {
            return Ok(Ok(area));
        }
        match self
            .choose_target(
                peer,
                &None,
                &None,
                request.ask_user_what_to_capture,
                Purpose::Screenshot,
                None,
            )
            .await?
        {
            Chosen::Target {
                output, window_id, ..
            } => Ok(Ok(area_from(output, window_id, None)?)),
            Chosen::Nothing(message) => Ok(Err(message)),
        }
    }

    async fn change_config(
        &self,
        peer: &Peer<RoleServer>,
        change: config_change::Change,
    ) -> Result<String, ErrorData> {
        let desk = config_change::Live {
            peer,
            pending: &self.pending_changes,
            keep_backups: self.keep_backups,
        };
        config_change::perform(&desk, self.profile, change).await
    }
}

#[tool_router]
impl UmbrielServer {
    #[tool(
        description = "List the windows open on this desktop with id, app_id, title, geometry, monitor and workspace (ws); filter by workspace, output, app_id or pid. Use it to answer what is open or what is on workspace 4; pass workspace \"4\" for that workspace on every monitor, a name, \"DP-1:4\" for one monitor's fourth workspace, or the id from list_workspaces. workspace is Umbriel's workspace id, which is not always the position; workspace_position gives the monitor and position. has_keyboard_focus is true for the one window that receives typing. on_screen is fully, partly, scrolled_out_of_view (on the shown workspace but scrolled away) or hidden (another workspace, minimized or a hidden tab). Umbriel's own visible means only that its workspace is shown, and its focused is each workspace's remembered focus, true on several windows at once; detail adds those and every other field Umbriel reports. Geometry is in logical pixels, the same space every tool uses."
    )]
    fn list_windows(
        &self,
        Parameters(filter): Parameters<WindowFilter>,
    ) -> Result<String, ErrorData> {
        let desktop = Desktop::followed();
        let known = workspaces_of(&desktop)?;
        let wanted_workspaces: Option<Vec<String>> = match &filter.workspace {
            Some(wanted) => Some(
                workspaces::matching(wanted, filter.output.as_deref(), known)
                    .map_err(|reason| ErrorData::invalid_params(reason, None))?
                    .into_iter()
                    .map(|workspace| workspace.id.clone())
                    .collect(),
            ),
            None => None,
        };
        let text = |field: &Option<String>| field.as_deref().unwrap_or_default().to_owned();
        let kept: Vec<&desktop::Window> = desktop
            .windows()
            .map_err(failed)?
            .iter()
            .filter(|window| {
                wanted_workspaces
                    .as_ref()
                    .is_none_or(|ids| ids.iter().any(|id| *id == text(&window.workspace)))
                    && filter
                        .output
                        .as_ref()
                        .is_none_or(|wanted| text(&window.output) == *wanted)
                    && filter.app_id.as_ref().is_none_or(|wanted| {
                        text(&window.app_id).eq_ignore_ascii_case(wanted.trim())
                    })
                    && filter.pid.is_none_or(|wanted| window.pid == Some(wanted))
            })
            .collect();
        let keyboard_holder = seat::keyboard_holder_now();
        let keyboard_focus = keyboard_holder.window_id();
        let outputs = desktop.outputs().unwrap_or_default();
        let shown = if filter.detail.unwrap_or(false) {
            kept.iter().map(|window| window.raw.clone()).collect()
        } else {
            kept.iter()
                .map(|window| listing::brief_window(window, keyboard_focus, outputs))
                .collect()
        };
        as_pretty_json(with_positions(
            serde_json::Value::Array(shown),
            known,
            "workspace",
            "workspace_position",
        ))
    }

    #[tool(
        description = "List this desktop's workspaces (ws) with monitor, index, layout, window count and focus. Each monitor has its own numbered workspaces. id is Umbriel's workspace id, which does not always match the position; position gives the monitor and index, such as \"DP-1:2\"."
    )]
    fn list_workspaces(&self) -> Result<String, ErrorData> {
        let desktop = Desktop::followed();
        let listing =
            serde_json::Value::Array(desktop.workspace_listing().map_err(failed)?.to_vec());
        as_pretty_json(with_positions(
            listing,
            workspaces_of(&desktop)?,
            "id",
            "position",
        ))
    }

    #[tool(
        description = "List this desktop's monitors (outputs): name, position, size, current mode, scale, focus and the workspace each one shows. Pass detail for every mode and field. Position and logical_size are logical pixels, the space every other tool uses; scale says how many captured pixels make one."
    )]
    fn list_outputs(
        &self,
        Parameters(request): Parameters<DetailRequest>,
    ) -> Result<String, ErrorData> {
        as_pretty_json(listing::shown(
            serde_json::Value::Array(
                Desktop::followed()
                    .output_listing()
                    .map_err(failed)?
                    .to_vec(),
            ),
            request.detail.unwrap_or(false),
            listing::brief_output,
        ))
    }

    #[tool(
        description = "Get the window that currently has focus on this desktop. has_keyboard_focus is false when the lock screen or a layer surface such as a launcher holds the keyboard instead; input_state says which. Geometry is in logical pixels."
    )]
    fn get_active_window(
        &self,
        Parameters(request): Parameters<DetailRequest>,
    ) -> Result<String, ErrorData> {
        let desktop = Desktop::fresh();
        let focused = desktop.focused_window_reply().map_err(failed)?.clone();
        let outputs = desktop.outputs().unwrap_or_default();
        let keyboard_holder = seat::keyboard_holder_now();
        as_pretty_json(listing::shown(
            focused,
            request.detail.unwrap_or(false),
            |window| {
                listing::brief_window(
                    &desktop::Window::read(window),
                    keyboard_holder.window_id(),
                    outputs,
                )
            },
        ))
    }

    #[tool(
        description = "Report what can block input on this desktop: whether the session is locked, which window, layer surface or lock screen holds the keyboard, layer surfaces that take the keyboard exclusively, whether the overview is open and whether focus follows the mouse. Use it when focus_window, typing or a click had no effect, to tell \"blocked\" apart from \"nothing happened\". It also lists what Umbriel does not report, such as pointer grabs."
    )]
    fn input_state(&self) -> Result<String, ErrorData> {
        as_pretty_json(seat::input_state())
    }

    #[tool(
        description = "List layer-shell surfaces such as bars, panels and wallpapers, with their geometry in logical pixels."
    )]
    fn list_layers(&self) -> Result<String, ErrorData> {
        as_pretty_json(serde_json::Value::Array(
            Desktop::followed()
                .layer_listing()
                .map_err(failed)?
                .to_vec(),
        ))
    }

    #[tool(
        description = "Switch to a workspace (ws) by position, name, monitor and position (\"DP-1:2\") or id; a bare position means the focused monitor unless output is given, and a name on several monitors needs output. \"ws 2\" means workspace \"2\"."
    )]
    fn switch_workspace(
        &self,
        Parameters(target): Parameters<WorkspaceTarget>,
    ) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::SwitchWorkspace {
                workspace: target.workspace,
                output: target.output,
            },
        ))
    }

    #[tool(
        description = "Focus a window by id, optionally warping the pointer onto it. Returns only once the window has keyboard focus, so typing right after goes to it; fails if focus does not move (for example while the screen is locked)."
    )]
    async fn focus_window(
        &self,
        Parameters(target): Parameters<FocusTarget>,
    ) -> Result<String, ErrorData> {
        let warp_cursor = target.warp_cursor.unwrap_or(false);
        let verb = if warp_cursor {
            "window-focus-warp"
        } else {
            "window-focus"
        };
        let window_id = target.window_id.trim().to_owned();
        let holder = seat::keyboard_holder_now();
        if let Some(reason) = holder.why_nothing_else_can_take_it()
            && holder != seat::KeyboardHolder::Nobody
        {
            return Err(failed(anyhow::anyhow!(
                "did not focus window {window_id}: {reason} ({}).",
                holder.who_holds_it()
            )));
        }
        ipc::perform(&actions::CompositorAction::on_window(
            verb,
            Some(&window_id),
        ))
        .map_err(failed)?;
        let waited =
            tokio::task::spawn_blocking(move || wait_for_keyboard_focus(&window_id, warp_cursor))
                .await
                .map_err(|error| failed(anyhow::anyhow!("the focus check failed: {error}")))?;
        waited.map_err(failed)
    }

    #[tool(description = "Ask a window to close; acts on the focused window when no id is given.")]
    fn close_window(
        &self,
        Parameters(target): Parameters<WindowTarget>,
    ) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::Close {
                window_id: target.window_id,
            },
        ))
    }

    #[tool(
        description = "Kill the process owning a window; acts on the focused window when no id is given."
    )]
    fn kill_window(
        &self,
        Parameters(target): Parameters<WindowTarget>,
    ) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::Kill {
                window_id: target.window_id,
            },
        ))
    }

    #[tool(
        description = "Move the focused window to a workspace (ws) by position, name, monitor and position (\"DP-1:5\") or id; a bare position means the focused monitor unless output is given. \"ws 5\" means workspace \"5\"."
    )]
    fn move_window_to_workspace(
        &self,
        Parameters(target): Parameters<WorkspaceTarget>,
    ) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::MoveWindow {
                workspace: target.workspace,
                output: target.output,
                silently: false,
            },
        ))
    }

    #[tool(
        description = "Toggle fullscreen for the focused window. Pass window_id to toggle only if that window has keyboard focus, so another window is never fullscreened by mistake."
    )]
    fn toggle_fullscreen(
        &self,
        Parameters(guard): Parameters<FocusedWindowGuard>,
    ) -> Result<String, ErrorData> {
        if let Some(id) = &guard.window_id {
            input_gate::Reading::now().require_keyboard_focus(id, "nothing was toggled")?;
        }
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::ToggleFullscreen { window_id: None },
        ))
    }

    #[tool(description = "Float or tile a window; acts on the focused window when no id is given.")]
    fn toggle_floating(
        &self,
        Parameters(target): Parameters<WindowTarget>,
    ) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::ToggleFloating {
                window_id: target.window_id,
            },
        ))
    }

    #[tool(
        description = "Resize the focused window by moving one edge by a signed fraction (-0.9 to 0.9)."
    )]
    fn resize_window(
        &self,
        Parameters(request): Parameters<ResizeRequest>,
    ) -> Result<String, ErrorData> {
        let edge = checked_actions::ResizeEdge::named(&request.edge)
            .map_err(|reason| ErrorData::invalid_params(reason, None))?;
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::Resize {
                edge,
                delta: request.delta,
            },
        ))
    }

    #[tool(
        description = "Set the active workspace layout: scrolling, dwindle, master or stacking (older Umbriel calls stacking floating; either name works)."
    )]
    fn set_workspace_layout(
        &self,
        Parameters(request): Parameters<LayoutRequest>,
    ) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::SetLayout { mode: request.mode },
        ))
    }

    #[tool(description = "Toggle the workspace overview.")]
    fn toggle_overview(&self) -> Result<String, ErrorData> {
        tool_answer(checked_actions::perform(
            &checked_actions::LiveUmbriel,
            checked_actions::Request::ToggleOverview,
        ))
    }

    #[tool(
        description = "Launch a command through the compositor with an activation token. The user is asked first unless they allowed starting programs for the rest of this session.",
        annotations(destructive_hint = true)
    )]
    async fn launch_app(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<SpawnRequest>,
    ) -> Result<String, ErrorData> {
        self.launch_after_asking(&peer, approval::Launch::App(request.command))
            .await
    }

    #[tool(
        description = "Run any Umbriel action, for anything the other tools do not cover. Use list_actions for the names and argument syntax. Actions that start a program (spawn) ask the user first, like launch_app. Switching or moving to a workspace (silently or by column too), toggling floating, fullscreen or the overview, resizing, setting a layout, and closing or killing a window are checked like the dedicated tools, and no effect is an error; any other action reports whether windows, workspaces or the overview changed."
    )]
    async fn run_action(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<RawAction>,
    ) -> Result<String, ErrorData> {
        actions::words_for_command_line(&request.action).map_err(failed)?;
        self.profile
            .permit_action("run_action", &request.action)
            .map_err(refused)?;
        if profile::is_spawn_action(&request.action) {
            return self
                .launch_after_asking(&peer, approval::Launch::Action(request.action))
                .await;
        }
        tool_answer(checked_actions::perform_raw(
            &checked_actions::LiveUmbriel,
            &request.action,
        ))
    }

    #[tool(
        description = "Start a program the user has explicitly agreed to, using the confirmation code launch_app or run_action returned. Only call this after asking the user and getting their yes; never on their behalf.",
        annotations(destructive_hint = true)
    )]
    fn confirm_launch(
        &self,
        Parameters(request): Parameters<LaunchConfirmation>,
    ) -> Result<String, ErrorData> {
        let launch = self
            .pending_launches
            .take(&request.confirmation)
            .map_err(failed)?;
        if request.allow_rest_of_session == Some(true) {
            self.pending_launches.allow_rest_of_session();
        }
        start_program(&launch)?;
        Ok(format!("Started {:?}.", launch.program()))
    }

    #[tool(
        description = "Move the pointer to screen coordinates in logical pixels, to x, y inside a window (window_id), or to x, y in a screenshot's image (capture, the handle screenshot returned). Reports the screen point and the window or layer under it."
    )]
    fn mouse_move(
        &self,
        Parameters(position): Parameters<PointerPosition>,
    ) -> Result<String, ErrorData> {
        input_gate::Gate::live().input("the pointer was not moved", |entry| {
            let aimed = self.aimed(&position.place, position.x, position.y, entry.desktop())?;
            move_pointer_onto(&aimed)?;
            Ok(aiming::describe_pointer_action(
                "moved the pointer",
                Some(&aimed),
            ))
        })
    }

    #[tool(
        description = "Click a mouse button where the pointer is, at screen x, y in logical pixels, at x, y inside a window (window_id, from its top-left), or at x, y in a screenshot's image (capture, the handle screenshot returned, so no coordinate conversion is needed). Refused when the target window is not on screen, has moved since the screenshot, or something is drawn over the point. Reports the screen point, the window or layer under it, and which window has focus afterwards."
    )]
    fn mouse_click(
        &self,
        Parameters(request): Parameters<ClickRequest>,
    ) -> Result<String, ErrorData> {
        input_gate::Gate::live().input_reporting_focus("nothing was clicked", |entry| {
            let button = request.button.unwrap_or_else(|| "left".to_string());
            let target =
                self.aimed_if_given(&request.place, request.x, request.y, entry.desktop())?;
            if let Some(aimed) = &target {
                move_pointer_onto(aimed)?;
            }
            input::click(&button, request.double.unwrap_or(false)).map_err(failed)?;
            Ok(aiming::describe_pointer_action(
                &format!("clicked {button}"),
                target.as_ref(),
            ))
        })
    }

    #[tool(
        description = "Turn the mouse wheel up, down, left or right by whole notches, like a real wheel, at the current pointer position, at screen x, y in logical pixels, inside a window (window_id) or in a screenshot's image (capture). With x and y, reports the screen point and the window under it."
    )]
    fn mouse_scroll(
        &self,
        Parameters(request): Parameters<ScrollRequest>,
    ) -> Result<String, ErrorData> {
        input_gate::Gate::live().input("nothing was scrolled", |entry| {
            let direction: input::ScrollDirection = request
                .direction
                .as_deref()
                .unwrap_or("down")
                .parse()
                .map_err(|error: anyhow::Error| {
                    ErrorData::invalid_params(error.to_string(), None)
                })?;
            let turn =
                input::WheelTurn::new(direction, request.amount.unwrap_or(DEFAULT_SCROLL_NOTCHES))
                    .map_err(|error| ErrorData::invalid_params(error.to_string(), None))?;
            let target =
                self.aimed_if_given(&request.place, request.x, request.y, entry.desktop())?;
            if let Some(aimed) = &target {
                move_pointer_onto(aimed)?;
            }
            input::scroll(turn).map_err(failed)?;
            Ok(aiming::describe_pointer_action(
                &wheel_turn_text(turn),
                target.as_ref(),
            ))
        })
    }

    #[tool(
        description = "Press at one point, drag to another, and release. Points are screen coordinates in logical pixels, relative to a window (window_id), or pixels of a screenshot's image (capture). Reports both screen points and what is under each."
    )]
    fn mouse_drag(
        &self,
        Parameters(request): Parameters<DragRequest>,
    ) -> Result<String, ErrorData> {
        input_gate::Gate::live().input_reporting_focus("nothing was dragged", |entry| {
            let button = request.button.unwrap_or_else(|| "left".to_string());
            let desktop = entry.desktop();
            let from = self.aimed(&request.place, request.from_x, request.from_y, desktop)?;
            let to = self.aimed(&request.place, request.to_x, request.to_y, desktop)?;
            let dragging = format!(
                "could not drag from screen ({}, {}) to ({}, {})",
                from.point.0, from.point.1, to.point.0, to.point.1
            );
            let failed_drag =
                |reason: String| ErrorData::internal_error(format!("{dragging}: {reason}"), None);
            input::ensure_known_button(&button)
                .map_err(|error| failed_drag(format!("{error:#}")))?;
            let start = from.motion().map_err(failed_drag)?;
            let end = to.motion().map_err(failed_drag)?;
            input::drag(start, end, &button)
                .map_err(|error| failed(error.context(dragging.clone())))?;
            Ok(aiming::describe_drag(&button, &from, &to))
        })
    }

    #[tool(
        description = "Type literal text into the focused surface. Pass window_id to type only if that window has keyboard focus, so text never lands in another window. Reports where it went."
    )]
    fn type_text(&self, Parameters(request): Parameters<TypeRequest>) -> Result<String, ErrorData> {
        input_gate::Gate::live().input_reporting_focus("nothing was typed", |entry| {
            entry.require_keyboard_focus(request.window_id.as_deref())?;
            input::type_text(&request.text, request.delay_ms.unwrap_or(0)).map_err(failed)?;
            Ok(format!("typed {} characters", request.text.chars().count()))
        })
    }

    #[tool(
        description = "Press a key chord such as ctrl+c, alt+Tab or Return. Pass window_id to press only if that window has keyboard focus. Reports which window has focus afterwards."
    )]
    fn key_press(&self, Parameters(request): Parameters<KeyRequest>) -> Result<String, ErrorData> {
        input_gate::Gate::live().input_reporting_focus("nothing was pressed", |entry| {
            entry.require_keyboard_focus(request.window_id.as_deref())?;
            input::press_keys(&request.keys).map_err(failed)?;
            Ok(format!("pressed {}", request.keys))
        })
    }

    #[tool(
        description = "Capture the screen, one output, one window or one region as a downscaled image, with its capture time. Prefer window_id: it captures that window even on a hidden workspace, without switching to it, and leaves out the user's other windows. Use region to zoom in on a detail at full resolution. When the user asks for a screenshot without saying what to capture, set ask_user_what_to_capture so they choose; when you capture for yourself, leave it unset. Returns a capture handle such as \"c7\": pass it as capture with x, y in this image's pixels to the mouse tools instead of converting coordinates; the last 20 are kept, and a handle is refused once what it shows has moved or its monitor changed. The image's pixels are not screen pixels: the result says how they map onto logical screen pixels, which every other tool uses."
    )]
    async fn screenshot(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<CaptureRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        input_gate::Gate::live()
            .capture("nothing was captured", async {
                let area = match self.area_to_capture(&peer, &request).await? {
                    Ok(area) => area,
                    Err(message) => return Ok(nothing_taken(message)),
                };
                let max_width = request.max_width.unwrap_or(screen::DEFAULT_MAX_WIDTH);
                let sighting = self
                    .camera
                    .capture(
                        &capturing::LiveTools,
                        &area,
                        max_width,
                        capturing::Place::WithHandle,
                    )
                    .map_err(failed)?;
                let shot = &sighting.shot;
                let notes = &sighting.notes;
                let remembered = sighting.remembered().expect("a capture with a handle");
                let saved_to = saved_where(request.save_to.as_deref(), shot)?;
                let result = CallToolResult::success(vec![
                    ContentBlock::image(
                        BASE64_STANDARD.encode(shot.jpeg().map_err(failed)?),
                        "image/jpeg",
                    ),
                    ContentBlock::text(format!(
                        "{}{}",
                        capturing::capture_description(shot, notes, remembered),
                        saved_note(saved_to.as_deref())
                    )),
                ]);
                Ok(input_gate::Captured::Taken(with_facts(
                    result,
                    capturing::capture_facts(&area, shot, notes, saved_to.as_deref(), remembered),
                )))
            })
            .await
    }

    #[tool(
        description = "Capture the screen, one output, one window or one region and return the text found in it by OCR. A window_id reads that window even on a hidden workspace, without switching to it. When the user asks for this without saying what to capture, set ask_user_what_to_capture so they choose; when you capture for yourself, leave it unset. Returns a capture handle for the mouse tools, like screenshot. The result says how image pixels map onto logical screen pixels."
    )]
    async fn screenshot_with_ocr(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<CaptureRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        input_gate::Gate::live()
            .capture("nothing was captured", async {
                let area = match self.area_to_capture(&peer, &request).await? {
                    Ok(area) => area,
                    Err(message) => return Ok(nothing_taken(message)),
                };
                let max_width = request.max_width.unwrap_or(screen::DEFAULT_MAX_WIDTH);
                let sighting = self
                    .camera
                    .capture(
                        &capturing::LiveTools,
                        &area,
                        max_width,
                        capturing::Place::NoHandle,
                    )
                    .map_err(failed)?;
                let shot = &sighting.shot;
                let notes = &sighting.notes;
                let recognised = capturing::LiveTools
                    .read_text(&shot.native_png)
                    .map_err(failed)?;
                let remembered = self.camera.keep(&area, shot, &capturing::LiveTools);
                let remembered = &remembered;
                let saved_to = saved_where(request.save_to.as_deref(), shot)?;
                let result = CallToolResult::success(vec![
                    ContentBlock::image(
                        BASE64_STANDARD.encode(shot.jpeg().map_err(failed)?),
                        "image/jpeg",
                    ),
                    ContentBlock::text(format!(
                        "{}{}\n\nOCR text:\n{recognised}",
                        capturing::capture_description(shot, notes, remembered),
                        saved_note(saved_to.as_deref())
                    )),
                ]);
                let mut facts =
                    capturing::capture_facts(&area, shot, notes, saved_to.as_deref(), remembered);
                facts["text"] = serde_json::json!(recognised);
                Ok(input_gate::Captured::Taken(with_facts(result, facts)))
            })
            .await
    }

    #[tool(
        description = "Find text on screen and report absolute screen coordinates for each match. Pass window_id or region to search only there, which is faster and avoids matches elsewhere; \"no match\" comes back quickly instead of waiting. Icon-only buttons such as a close cross have no text to find. Coordinates are logical screen pixels. Matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses (Don't Save finds Don’t Save, Launch options... finds Launch options…), and a target of 8 or more letters also matches text that OCR misread slightly. A whole label ranks before the same word inside a longer one. On a miss the result lists up to five closest texts with their boxes."
    )]
    fn find_text_on_screen(
        &self,
        Parameters(request): Parameters<TextSearchRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        input_gate::Gate::live().capture_now("nothing was searched", || {
            let area = area_from(request.output, request.window_id, request.region)?;
            let sighting = self
                .camera
                .capture(
                    &capturing::LiveTools,
                    &area,
                    screen::DEFAULT_MAX_WIDTH,
                    capturing::Place::NoHandle,
                )
                .map_err(failed)?;
            let shot = &sighting.shot;
            let found = capturing::LiveTools
                .search_text(&shot.native_png, &request.target)
                .map_err(failed)?;
            let text = if found.matches.is_empty() {
                capturing::miss_described(&request.target, &area, shot, &found.closest)
            } else {
                capturing::matches_described(shot, &found.matches)
            };
            Ok(input_gate::Captured::Taken(with_facts(
                CallToolResult::success(vec![ContentBlock::text(text)]),
                serde_json::json!({
                    "area": capturing::area_facts(&area),
                    "matches": capturing::match_facts(shot, &found.matches),
                    "closest": capturing::match_facts(shot, &found.closest)
                }),
            )))
        })
    }

    #[tool(
        description = "Find text on screen and left-click its first match, then report which window has focus. Pass window_id or region to search only there; the window must be on screen. Coordinates are logical screen pixels. It clicks the best match. Matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses (Don't Save finds Don’t Save, Launch options... finds Launch options…), and a target of 8 or more letters also matches text that OCR misread slightly. A whole label ranks before the same word inside a longer one. On a miss the result lists up to five closest texts with their boxes."
    )]
    fn click_text(
        &self,
        Parameters(request): Parameters<TextSearchRequest>,
    ) -> Result<String, ErrorData> {
        input_gate::Gate::live().input_reporting_focus("nothing was clicked", |_| {
            let area = area_from(request.output, request.window_id, request.region)?;
            let sighting = self
                .camera
                .capture(
                    &capturing::LiveTools,
                    &area,
                    screen::DEFAULT_MAX_WIDTH,
                    capturing::Place::NoHandle,
                )
                .map_err(failed)?;
            let shot = &sighting.shot;
            if !shot.shown_on_screen {
                return Err(ErrorData::invalid_params(
                    format!(
                        "{} is not on screen, so a click would land on whatever covers it; switch to \
                     its workspace or call focus_window first",
                        area.describe()
                    ),
                    None,
                ));
            }
            let found = capturing::LiveTools
                .search_text(&shot.native_png, &request.target)
                .map_err(failed)?;
            let best = found.matches.first().ok_or_else(|| {
                ErrorData::internal_error(
                    capturing::miss_described(&request.target, &area, shot, &found.closest),
                    Some(serde_json::json!({
                        "area": capturing::area_facts(&area),
                        "closest": capturing::match_facts(shot, &found.closest)
                    })),
                )
            })?;
            let (x, y) = shot.screen_point(best.center_x, best.center_y);
            let aimed = aiming::aim_at_text_found_in(&area, (x, y), &Desktop::fresh())
                .map_err(refused_aim)?;
            move_pointer_onto(&aimed)?;
            input::click("left", false).map_err(failed)?;
            Ok(aiming::describe_pointer_action(
                &format!("clicked {:?}", best.text),
                Some(&aimed),
            ))
        })
    }

    #[tool(
        description = "Wait until text appears on screen, for example after a click or a page load, instead of sleeping and re-capturing. Returns the matches with screen coordinates, or \"no match\" at the timeout (default 10 s, at most 30 s). Pass window_id or region to watch only there. Coordinates are logical screen pixels. Matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses (Don't Save finds Don’t Save, Launch options... finds Launch options…), and a target of 8 or more letters also matches text that OCR misread slightly. A whole label ranks before the same word inside a longer one. On a miss the result lists up to five closest texts with their boxes."
    )]
    async fn wait_for_text(
        &self,
        Parameters(request): Parameters<TextWaitRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let waiting = async {
            let area = area_from(request.output, request.window_id, request.region)?;
            let timeout = capturing::bounded(
                request.timeout_ms,
                capturing::DEFAULT_WAIT,
                capturing::LONGEST_WAIT,
            );
            let camera = Arc::clone(&self.camera);
            let target = request.target.clone();
            let waited_area = area.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                camera.wait_for_text(
                    &capturing::LiveTools,
                    &waited_area,
                    &target,
                    timeout,
                    screen::DEFAULT_MAX_WIDTH,
                )
            })
            .await
            .map_err(|cause| failed(cause.into()))?
            .map_err(failed)?;
            Ok((area, timeout, outcome))
        };
        let report = |(area, timeout, outcome): (
            screen::Area,
            std::time::Duration,
            capturing::TextWait,
        ),
                      reading_after_wait: &input_gate::Reading| {
            let (text, facts) = match outcome {
                capturing::TextWait::Found {
                    matches,
                    sighting,
                    after,
                } => {
                    let shot = &sighting.shot;
                    let mut lines = vec![
                        format!(
                            "{:?} appeared after {}.",
                            request.target,
                            capturing::seconds(after)
                        ),
                        capturing::matches_described(shot, &matches),
                    ];
                    lines.extend(sighting.notes.iter().cloned());
                    let facts = serde_json::json!({
                        "found": true,
                        "after_ms": after.as_millis() as u64,
                        "area": capturing::area_facts(&area),
                        "matches": capturing::match_facts(shot, &matches),
                    });
                    (lines.join("\n"), facts)
                }
                capturing::TextWait::NotFound {
                    attempts,
                    sighting,
                    closest,
                } => {
                    let last_look = &sighting.shot;
                    let why = reading_after_wait.why_nothing_changed(&area);
                    (
                        format!(
                            "{} within {} ({attempts} looks). Why: {why}.",
                            capturing::miss_described(&request.target, &area, last_look, &closest),
                            capturing::seconds(timeout)
                        ),
                        serde_json::json!({"found": false, "area": capturing::area_facts(&area), "matches": [],
                                       "closest": capturing::match_facts(last_look, &closest), "why": why}),
                    )
                }
            };
            Ok(with_facts(
                CallToolResult::success(vec![ContentBlock::text(text)]),
                facts,
            ))
        };
        input_gate::Gate::live()
            .wait("nothing was watched", waiting, report)
            .await
    }

    #[tool(
        description = "Wait until the screen changes and then settles, for example after a click, a key press or a reload, and return the settled picture. It compares with your previous capture of the same window, monitor or region, so capture it before acting; that tells \"nothing happened\" apart from \"not updated yet\". Timeout default 10 s, at most 30 s. The settled picture comes with a capture handle for the mouse tools, like screenshot. Positions are logical screen pixels."
    )]
    async fn wait_for_change(
        &self,
        Parameters(request): Parameters<ChangeWaitRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let waiting = async {
            let area = area_from(request.output, request.window_id, request.region)?;
            let timeout = capturing::bounded(
                request.timeout_ms,
                capturing::DEFAULT_WAIT,
                capturing::LONGEST_WAIT,
            );
            let settle = capturing::bounded(
                request.settle_ms,
                capturing::DEFAULT_SETTLE,
                capturing::LONGEST_SETTLE,
            );
            let camera = Arc::clone(&self.camera);
            let waited_area = area.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                camera.wait_for_change(
                    &capturing::LiveTools,
                    &waited_area,
                    timeout,
                    settle,
                    screen::DEFAULT_MAX_WIDTH,
                )
            })
            .await
            .map_err(|cause| failed(cause.into()))?
            .map_err(failed)?;
            Ok((area, timeout, outcome))
        };
        let report = |(area, timeout, outcome): (
            screen::Area,
            std::time::Duration,
            capturing::ChangeWait,
        ),
                      reading_after_wait: &input_gate::Reading| {
            let (sighting, summary, change) = match outcome {
                capturing::ChangeWait::Settled {
                    sighting,
                    changed_after,
                    settled_after,
                } => {
                    let summary = format!(
                        "{} changed after {} and settled after {}.",
                        area.describe(),
                        capturing::seconds(changed_after),
                        capturing::seconds(settled_after)
                    );
                    let change = serde_json::json!({
                        "changed": true, "settled": true,
                        "changed_after_ms": changed_after.as_millis() as u64,
                        "settled_after_ms": settled_after.as_millis() as u64,
                    });
                    (sighting, summary, change)
                }
                capturing::ChangeWait::StillChanging {
                    sighting,
                    changed_after,
                } => {
                    let summary = format!(
                        "{} changed after {} but was still changing at the {} timeout (an \
                     animation or a loading indicator); this is the latest picture.",
                        area.describe(),
                        capturing::seconds(changed_after),
                        capturing::seconds(timeout)
                    );
                    let change = serde_json::json!({
                        "changed": true, "settled": false,
                        "changed_after_ms": changed_after.as_millis() as u64,
                    });
                    (sighting, summary, change)
                }
                capturing::ChangeWait::Unchanged {
                    since,
                    compared_with_earlier_capture,
                } => {
                    let compared_with = if compared_with_earlier_capture {
                        "your previous capture"
                    } else {
                        "the first look (there was no earlier capture of it to compare with)"
                    };
                    let why = reading_after_wait.why_nothing_changed(&area);
                    let text = format!(
                        "{} did not change within {}; it still matches {compared_with} from {}. \
                     Why: {why}.",
                        area.describe(),
                        capturing::seconds(timeout),
                        screen::clock_time(since)
                    );
                    return Ok(with_facts(
                        CallToolResult::success(vec![ContentBlock::text(text)]),
                        serde_json::json!({"changed": false, "area": capturing::area_facts(&area), "why": why}),
                    ));
                }
            };
            let shot = &sighting.shot;
            let notes = &sighting.notes;
            let remembered = self.camera.keep(&area, shot, &capturing::LiveTools);
            let remembered = &remembered;
            let mut facts = capturing::capture_facts(&area, shot, notes, None, remembered);
            facts["change"] = change;
            Ok(with_facts(
                CallToolResult::success(vec![
                    ContentBlock::image(
                        BASE64_STANDARD.encode(shot.jpeg().map_err(failed)?),
                        "image/jpeg",
                    ),
                    ContentBlock::text(format!(
                        "{summary}\n{}",
                        capturing::capture_description(shot, notes, remembered)
                    )),
                ]),
                facts,
            ))
        };
        input_gate::Gate::live()
            .wait("nothing was watched", waiting, report)
            .await
    }

    #[tool(
        description = "Describe the Umbriel compositor itself: installed version, keyboard layouts, active keybind submap, color management and tearing state."
    )]
    fn umbriel_info(&self) -> Result<String, ErrorData> {
        as_pretty_json(compositor::info())
    }

    #[tool(
        description = "List the actions Umbriel can perform (what run_action and keybinds accept), with descriptions. Filter by text such as \"workspace\" or \"focus\"."
    )]
    fn list_actions(
        &self,
        Parameters(request): Parameters<ActionFilter>,
    ) -> Result<String, ErrorData> {
        compositor::list_actions(request.filter.as_deref()).map_err(failed)
    }

    #[tool(
        description = "Search Umbriel's configuration options by path, such as \"gap\" or \"blur\", returning exact key names, types, defaults, ranges and allowed values. Use it before suggesting config changes."
    )]
    fn config_options(
        &self,
        Parameters(request): Parameters<OptionQuery>,
    ) -> Result<String, ErrorData> {
        as_pretty_json(compositor::config_options(request.query.as_deref()).map_err(failed)?)
    }

    #[tool(
        description = "Read the user's Umbriel config, or one section such as \"keybinds\", together with whether it validates. Use it for questions like what a key does or how a setting is configured."
    )]
    fn read_config(
        &self,
        Parameters(request): Parameters<ConfigSection>,
    ) -> Result<String, ErrorData> {
        compositor::read_config(request.section.as_deref()).map_err(failed)
    }

    #[tool(
        description = "Bind a key chord to an Umbriel action in the user's config, replacing any existing binding for it. The change is checked with `umbriel config validate` and is only written after the user approves it and they choose whether to keep a backup. Use list_actions for valid actions.",
        annotations(destructive_hint = true)
    )]
    async fn set_keybind(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<KeybindRequest>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::SetKeybind {
                chord: request.chord,
                action: request.action,
                repeat: request.repeat,
            },
        )
        .await
    }

    #[tool(
        description = "Remove a key chord's binding from the user's Umbriel config. Only written after the user approves it, and they choose whether to keep a backup.",
        annotations(destructive_hint = true)
    )]
    async fn remove_keybind(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<KeybindChord>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::RemoveKeybind {
                chord: request.chord,
            },
        )
        .await
    }

    #[tool(
        description = "Change one Umbriel setting in the user's config, such as \"layout.gap\" to 12 or \"appearance.blur.enabled\" to false. Keys and values are checked against Umbriel's schema (see config_options) and with `umbriel config validate`; the change is only written after the user approves it, and they choose whether to keep a backup. Not for keybinds or rule lists.",
        annotations(destructive_hint = true)
    )]
    async fn set_option(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<OptionChange>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::SetOption {
                key: request.key,
                value: request.value,
            },
        )
        .await
    }

    #[tool(
        description = "Remove one setting from the user's Umbriel config so Umbriel uses its default again. Only written after the user approves it, and they choose whether to keep a backup.",
        annotations(destructive_hint = true)
    )]
    async fn reset_option(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<OptionKey>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::ResetOption { key: request.key },
        )
        .await
    }

    #[tool(
        description = "Add a rule to one of Umbriel's rule lists (window_rule, layer_rule, workspace, scratchpad, input.device, security_context_rule) in the user's config. Fields are checked against Umbriel's schema and the config with `umbriel config validate`; the change is only written after the user approves it, and they choose whether to keep a backup.",
        annotations(destructive_hint = true)
    )]
    async fn add_rule(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<NewRule>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::AddRule {
                list: request.list,
                rule: request.rule,
            },
        )
        .await
    }

    #[tool(
        description = "Replace one rule in a rule list of the user's Umbriel config with a complete new rule. Use read_config first to see the entries; position counts from 1. Only written after the user approves it, and they choose whether to keep a backup.",
        annotations(destructive_hint = true)
    )]
    async fn replace_rule(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<ReplacedRule>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::ReplaceRule {
                list: request.list,
                position: request.position,
                rule: request.rule,
            },
        )
        .await
    }

    #[tool(
        description = "Remove one rule from a rule list of the user's Umbriel config. Use read_config first to see the entries; position counts from 1. Only written after the user approves it, and they choose whether to keep a backup.",
        annotations(destructive_hint = true)
    )]
    async fn remove_rule(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<RulePosition>,
    ) -> Result<String, ErrorData> {
        self.change_config(
            &peer,
            config_change::Change::RemoveRule {
                list: request.list,
                position: request.position,
            },
        )
        .await
    }

    #[tool(
        description = "Write a config change that the user has explicitly approved, using the confirmation code a config tool returned. Only call this after showing the user the change and getting their yes; never approve on their behalf.",
        annotations(destructive_hint = true)
    )]
    fn apply_config_change(
        &self,
        Parameters(request): Parameters<ConfirmationCode>,
    ) -> Result<String, ErrorData> {
        let change = self
            .pending_changes
            .take(&request.confirmation)
            .map_err(failed)?;
        let keep_backup = request
            .backup
            .unwrap_or_else(approval::keep_backup_unless_told_otherwise);
        if request.allow_rest_of_session == Some(true) {
            self.pending_changes.allow_rest_of_session(keep_backup);
        }
        config_edit::commit(
            &change,
            config_edit::BackupPolicy {
                keep_backup,
                keep_newest: self.keep_backups,
            },
        )
        .map_err(failed)
    }

    #[tool(
        description = "Start recording a video of one monitor or one on-screen window to a file in the user's Videos folder. When the user asks for a recording without saying what to record, set ask_user_what_to_capture so they choose; when you start one yourself, give output or window_id, or leave both unset for the focused monitor. Stops by itself after duration_seconds (default 30); stop sooner with stop_recording."
    )]
    async fn start_recording(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<RecordingRequest>,
    ) -> Result<String, ErrorData> {
        let recording = async {
            let longest = capture_target::LONGEST_RECORDING_SECONDS;
            if let Some(seconds) = request.duration_seconds
                && !(1..=longest).contains(&seconds)
            {
                return Err(ErrorData::invalid_params(
                    format!("duration_seconds must be between 1 and {longest}"),
                    None,
                ));
            }
            let (output, window_id, seconds) = match self
                .choose_target(
                    &peer,
                    &request.output,
                    &request.window_id,
                    request.ask_user_what_to_capture,
                    Purpose::Recording,
                    request.duration_seconds,
                )
                .await?
            {
                Chosen::Target {
                    output,
                    window_id,
                    seconds,
                } => (
                    output,
                    window_id,
                    seconds.unwrap_or(capture_target::DEFAULT_RECORDING_SECONDS),
                ),
                Chosen::Nothing(message) => {
                    return Ok(input_gate::Captured::NothingTaken(message));
                }
            };
            let (area, description) = recording_area(output, window_id).map_err(failed)?;
            let recorder = Arc::clone(&self.recorder);
            let audio = request.audio.unwrap_or(false);
            let started_description = description.clone();
            let started = tokio::task::spawn_blocking(move || {
                recorder.start(area, started_description, audio)
            })
            .await
            .map_err(|error| failed(anyhow::anyhow!("the recorder task failed: {error}")))?
            .map_err(failed)?;
            let recorder = Arc::clone(&self.recorder);
            let id = started.id;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(u64::from(seconds))).await;
                let _ = tokio::task::spawn_blocking(move || recorder.stop_at_time_limit(id)).await;
            });
            let audio_note = if audio {
                " with audio"
            } else {
                " without audio"
            };
            Ok(input_gate::Captured::Taken(format!(
                "Recording {description}{audio_note} to {}. It stops by itself after {}; call \
             stop_recording to stop sooner.",
                started.file.display(),
                capture_target::human_duration(seconds)
            )))
        };
        input_gate::Gate::live()
            .capture("nothing was recorded", recording)
            .await
    }

    #[tool(description = "Stop the current screen recording and report where the video was saved.")]
    async fn stop_recording(&self) -> Result<String, ErrorData> {
        let recorder = Arc::clone(&self.recorder);
        tokio::task::spawn_blocking(move || recorder.stop())
            .await
            .map_err(|error| failed(anyhow::anyhow!("the recorder task failed: {error}")))?
            .map_err(failed)
    }

    #[tool(description = "Read the current clipboard contents.")]
    fn clipboard_read(&self) -> Result<String, ErrorData> {
        input::clipboard_read().map_err(failed)
    }

    #[tool(description = "Replace the clipboard contents.")]
    fn clipboard_write(
        &self,
        Parameters(request): Parameters<ClipboardWriteRequest>,
    ) -> Result<String, ErrorData> {
        input::clipboard_write(&request.text).map_err(failed)?;
        Ok(format!(
            "copied {} characters",
            request.text.chars().count()
        ))
    }
}

#[tool_handler(
    name = "umbriel-mcp",
    instructions = "Inspect and control this desktop's windows, workspaces, monitors, input, screen and clipboard (Umbriel Wayland compositor).\n\nThis desktop runs Umbriel, not Hyprland, Sway, i3 or X11, so hyprctl, swaymsg, i3-msg, wmctrl and xdotool do not work here; answer questions about open windows, workspaces and monitors with these tools. Each monitor has its own numbered workspaces: list_windows with workspace \"4\" shows workspace 4 on every monitor. Users often write \"ws\" for workspace, as in \"ws 1\", \"ws1\" or \"ws2 on DP-1\": pass just the number or name (\"1\") as the workspace. When they say \"look at my ws 1\" or \"what's on workspace 1\", call list_windows with workspace \"1\", then screenshot each window there by window_id; that works without switching workspaces, even when workspace 1 is not shown. Only switch workspaces when they ask to go to one. Window and workspace state come from Umbriel's IPC socket and its event stream. Actions check their effect and say what changed; a result marked as an error means nothing changed or the action was refused, and says what is true instead. Use run_action for any compositor action without a dedicated tool. For questions about Umbriel itself, use umbriel_info (version and state), list_actions (what it can do), config_options (valid config keys) and read_config (the user's keybinds and settings) instead of guessing. Change settings with set_option and reset_option, keybinds with set_keybind and remove_keybind, and rule lists such as window_rule with add_rule, replace_rule and remove_rule, rather than editing the config file directly. Every config change needs the user's approval: where the client supports it the user is asked in a dialog; otherwise the tool returns a preview and a confirmation code, and you must show the user the change, ask whether to apply it and whether to keep a backup, and wait for their explicit answer before calling apply_config_change. Never approve a change on the user's behalf. Starting a program (launch_app, or run_action with spawn) asks the user the same way; without a dialog it returns a code for confirm_launch, which you may use only after the user agrees. When the user asks for a screenshot or a recording without saying what to capture, set ask_user_what_to_capture so they choose the whole screen, a monitor or a window; when you capture for your own purposes, leave it unset so you are never kept waiting.\n\nThe mouse and keyboard are the user's own, on a desktop they may be using at the same time. Ask the user before you click, type or press keys in their windows, unless they asked you to. Prefer capturing one window by window_id over whole monitors: it is sharper and leaves out their other windows. Pass window_id to type_text and key_press so nothing is typed when another window has focus. To click something you saw in a screenshot, pass the capture handle it returned with x, y in the image's own pixels; every other coordinate is in logical screen pixels. After acting, use wait_for_change (it compares with your previous capture of the same window) or wait_for_text instead of sleeping and re-capturing. If focus or a window title changed without you, the user is probably using the desktop: stop and ask."
)]
impl ServerHandler for UmbrielServer {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let tool = request.name.to_string();
        if !Self::tool_router().has_route(&tool) {
            return Err(ErrorData::invalid_params(
                format!("tool not found: {tool}"),
                None,
            ));
        }
        if let Err(reason) = self.profile.permit_tool(&request.name) {
            return Ok(marked_as_error(refused(reason)));
        }
        if profile::refused_while_locked(&tool) && seat::session_lock() == seat::SessionLock::Locked
        {
            return Ok(marked_as_error(refused(locked_session_refusal(&tool))));
        }
        let server = self.clone();
        let outcome = tokio::spawn(async move {
            let tool_call = ToolCallContext::new(&server, request, context);
            Self::tool_router().call(tool_call).await
        })
        .await
        .unwrap_or_else(|crash| Err(crashed_tool_error(&tool, crash)));
        Ok(outcome.unwrap_or_else(marked_as_error))
    }
}

#[derive(Parser)]
#[command(version, about = "MCP server for the Umbriel Wayland compositor")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// How much authority the server grants: read-only observes only, no-exec adds input and
    /// window control but cannot start programs, full allows everything
    #[arg(long, value_enum, default_value_t = Profile::Full)]
    profile: Profile,

    /// How many config backups to keep; older umbriel-mcp backups are deleted when a new one is
    /// written
    #[arg(long, default_value_t = DEFAULT_KEPT_BACKUPS, value_parser = clap::value_parser!(u32).range(1..=1000))]
    keep_backups: u32,
}

#[derive(clap::Subcommand)]
enum Command {
    /// Check that Umbriel, its input protocols, screen capture, and OCR are ready
    Doctor,
    /// Download and install the latest release in place of this binary
    Update {
        /// Only report whether a newer release exists
        #[arg(long)]
        check: bool,
    },
    /// Register this server with an AI coding harness, or print the config to paste
    Install {
        harness: register::Harness,
        /// Restrict the registered server to this profile (default: no restriction)
        #[arg(long, value_enum)]
        profile: Option<Profile>,
        /// For pi, do not install the extension that shows approval dialogs
        #[arg(long)]
        no_extension: bool,
    },
    /// Unregister umbriel-mcp from every harness and remove this binary
    Uninstall {
        /// Do not ask before removing
        #[arg(long)]
        yes: bool,
        /// Only unregister; leave the umbriel-mcp binary installed
        #[arg(long)]
        keep_binary: bool,
    },
}

fn main() -> anyhow::Result<std::process::ExitCode> {
    wayland_display::export_display_when_missing();
    run()
}

#[tokio::main]
async fn run() -> anyhow::Result<std::process::ExitCode> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Doctor) => return Ok(doctor::run()),
        Some(Command::Update { check }) => return Ok(update::run(check)),
        Some(Command::Install {
            harness,
            profile,
            no_extension,
        }) => return Ok(register::run(harness, profile, !no_extension)),
        Some(Command::Uninstall { yes, keep_binary }) => {
            return Ok(uninstall::run(yes, keep_binary));
        }
        None => {}
    }
    live_state::start();
    let service = UmbrielServer::new(cli.profile, cli.keep_backups)
        .serve(stdio())
        .await?;
    service.waiting().await?;
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::UmbrielServer;
    use crate::profile::TOOL_ACCESS;
    use crate::register::SERVER_SUMMARY;
    use rmcp::ServerHandler;

    #[test]
    fn the_registration_summary_is_the_first_line_of_the_server_instructions() {
        let instructions =
            UmbrielServer::new(crate::profile::Profile::Full, super::DEFAULT_KEPT_BACKUPS)
                .get_info()
                .instructions
                .expect("server instructions");

        assert_eq!(instructions.lines().next(), Some(SERVER_SUMMARY));
    }

    #[test]
    fn every_advertised_tool_is_explicitly_classified_and_nothing_stale_remains() {
        let mut advertised: Vec<String> = UmbrielServer::tool_router()
            .list_all()
            .into_iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let mut classified: Vec<String> = TOOL_ACCESS
            .iter()
            .map(|(name, _, _)| (*name).to_owned())
            .collect();
        advertised.sort();
        classified.sort();

        assert_eq!(
            advertised, classified,
            "TOOL_ACCESS must list exactly the advertised tools"
        );
    }
}
