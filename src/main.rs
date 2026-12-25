mod actions;
mod approval;
mod capture_target;
mod checks;
mod compositor;
mod config_edit;
mod desktop;
mod doctor;
mod handles;
mod input;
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
mod watching;
mod wayland_display;
mod window_capture;
mod workspaces;

use base64::prelude::{BASE64_STANDARD, Engine};
use capture_target::{CaptureTarget, Purpose};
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
use std::sync::{Arc, Mutex};

fn failed(error: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(format!("{error:#}"), None)
}

fn as_pretty_json(value: serde_json::Value) -> Result<String, ErrorData> {
    serde_json::to_string_pretty(&value).map_err(|cause| failed(cause.into()))
}

const DEFAULT_KEPT_BACKUPS: u32 = 5;
const FOCUS_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const FOCUS_POLL: std::time::Duration = std::time::Duration::from_millis(25);

fn who_holds_it(holder: &seat::KeyboardHolder) -> String {
    match holder {
        seat::KeyboardHolder::Nobody => "no window has it".to_owned(),
        other => format!("{} has it", other.describe()),
    }
}

fn why_focus_did_not_move(holder: &seat::KeyboardHolder, pointer_was_warped: bool) -> String {
    if let Some(reason) = holder.why_nothing_else_can_take_it() {
        return format!("{}.", capitalized(reason));
    }
    if !pointer_was_warped && seat::focus_follows_mouse_in_user_config() == Some(true) {
        return "Focus follows the mouse on this desktop, so the window under the pointer takes \
                focus back as soon as the pointer moves; call focus_window with warp_cursor: \
                true to put the pointer on the window as well."
            .to_owned();
    }
    "A menu, dialog or panel may be holding focus.".to_owned()
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().chain(characters).collect())
        .unwrap_or_default()
}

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
                who_holds_it(&holder),
                why_focus_did_not_move(&holder, pointer_was_warped)
            ));
        }
        std::thread::sleep(FOCUS_POLL);
    }
}

fn focus_report() -> String {
    match seat::keyboard_holder_now() {
        seat::KeyboardHolder::Nobody => {
            "No window has keyboard focus now; the screen may be locked.".to_owned()
        }
        holder => format!("Keyboard focus is now on {}.", holder.describe()),
    }
}

fn require_keyboard_focus(window_id: &str, nothing_done: &str) -> Result<(), ErrorData> {
    let holder = seat::keyboard_holder_now();
    if holder.window_id() == Some(window_id) {
        return Ok(());
    }
    let advice = match holder.why_nothing_else_can_take_it() {
        Some(reason) => format!("{}.", capitalized(reason)),
        None => "Call focus_window first. If focus moved without you, the user may be using the \
                 desktop: ask them before taking over."
            .to_owned(),
    };
    Err(ErrorData::invalid_params(
        format!(
            "window {window_id} does not have keyboard focus ({}), so {nothing_done}. {advice}",
            who_holds_it(&holder)
        ),
        None,
    ))
}

fn point_past_the_output_edge(
    window_id: &str,
    placement: &placement::WindowPlacement,
    output_area: placement::Rect,
    (x, y): (i64, i64),
) -> String {
    let output = placement.output.as_deref().unwrap_or("its monitor");
    match placement.workspace_layout.as_deref() {
        Some("scrolling") => format!(
            "screen point ({x}, {y}) of window {window_id} is scrolled out of view; call \
             focus_window to bring the window into view, then look again"
        ),
        layout => {
            let layout = layout
                .map(|name| format!("this {name} layout"))
                .unwrap_or_else(|| "this layout".to_owned());
            let window_area = placement.area;
            let visible_part = match window_area.intersection(&output_area) {
                Some(shown) => format!(
                    "Its visible part is x {} to {}, y {} to {} in window coordinates; pick a \
                     point inside it.",
                    shown.x - window_area.x,
                    shown.x + shown.width - 1 - window_area.x,
                    shown.y - window_area.y,
                    shown.y + shown.height - 1 - window_area.y
                ),
                None => "None of it is on the monitor.".to_owned(),
            };
            format!(
                "screen point ({x}, {y}) of window {window_id} is past the edge of {output}: in \
                 {layout} the window's reported size runs off the monitor, and nothing past the \
                 edge can receive the pointer. {visible_part}"
            )
        }
    }
}

fn refuse_unreachable_point(
    desktop: &Desktop,
    window_id: &str,
    placement: &placement::WindowPlacement,
    x: i64,
    y: i64,
) -> Result<(), ErrorData> {
    let refusal = |reason: String| Err(ErrorData::invalid_params(reason, None));
    if desktop.overview_open() == Some(true) {
        return refusal(format!(
            "the workspace overview is open and is drawn over every window, so a pointer action \
             meant for window {window_id} would land on the overview; close it with \
             toggle_overview first"
        ));
    }
    if !placement.shown_on_screen {
        return refusal(format!(
            "window {window_id} is not on screen, so the pointer would land on whatever is shown \
             there; switch to its workspace or call focus_window first"
        ));
    }
    if let Some(output_area) = placement.output_area
        && !output_area.contains_point(x, y)
    {
        return refusal(point_past_the_output_edge(
            window_id,
            placement,
            output_area,
            (x, y),
        ));
    }
    if let Some(cover) = placement
        .drawn_over
        .iter()
        .find(|cover| cover.area.contains_point(x, y))
    {
        return refusal(format!(
            "screen point ({x}, {y}) of window {window_id} is covered by {}, so the click would \
             land on that instead",
            cover.description
        ));
    }
    Ok(())
}

fn point_in_window(window_id: &str, x: i32, y: i32) -> Result<(i32, i32), ErrorData> {
    let desktop = Desktop::fresh();
    let placement = placement::window_placement(&desktop, window_id).map_err(failed)?;
    let (width, height) = (placement.area.width, placement.area.height);
    if x < 0 || y < 0 || i64::from(x) >= width || i64::from(y) >= height {
        return Err(ErrorData::invalid_params(
            format!(
                "({x}, {y}) is outside window {window_id}, which is {width}x{height}; x and y \
                 count from its top-left corner"
            ),
            None,
        ));
    }
    let screen_x = placement.area.x + i64::from(x);
    let screen_y = placement.area.y + i64::from(y);
    refuse_unreachable_point(&desktop, window_id, &placement, screen_x, screen_y)?;
    Ok((screen_x as i32, screen_y as i32))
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

struct PointedAt {
    point: (i32, i32),
    under: Result<placement::Under, String>,
}

impl PointedAt {
    fn at(point: (i32, i32)) -> PointedAt {
        PointedAt {
            point,
            under: surface_at(point.0, point.1),
        }
    }

    fn described(self) -> String {
        let (x, y) = self.point;
        match self.under {
            Ok(placement::Under::Surface(surface)) => format!("screen ({x}, {y}), over {surface}"),
            Ok(placement::Under::Several(surfaces)) => format!(
                "screen ({x}, {y}), over one of {}; Umbriel does not say which of them is on top",
                surfaces.join(" or ")
            ),
            Ok(placement::Under::Nothing) => format!("screen ({x}, {y}), over no window"),
            Err(reason) => {
                format!("screen ({x}, {y}); could not ask Umbriel what is there: {reason}")
            }
        }
    }
}

fn describe_pointer_action(done: &str, target: Option<PointedAt>) -> String {
    match target {
        Some(pointed_at) => format!("{done} at {}", pointed_at.described()),
        None => format!(
            "{done} where the pointer is; Umbriel does not report where that is, so pass x and y \
             to have the point and the window under it named"
        ),
    }
}

fn describe_drag(button: &str, from: PointedAt, to: PointedAt) -> String {
    format!(
        "dragged {button} from {}, to {}",
        from.described(),
        to.described()
    )
}

fn surface_at(x: i32, y: i32) -> Result<placement::Under, String> {
    let desktop = Desktop::fresh();
    let unreadable = |error: anyhow::Error| format!("{error:#}");
    Ok(placement::surface_under(
        i64::from(x),
        i64::from(y),
        desktop.windows().map_err(unreadable)?,
        desktop.outputs().map_err(unreadable)?,
        desktop.layers().map_err(unreadable)?,
        desktop.overview_open() == Some(true),
    ))
}

fn move_pointer_to(x: i32, y: i32) -> Result<(), ErrorData> {
    input::move_pointer(x, y).map_err(|error| {
        failed(error.context(format!("could not move the pointer to screen ({x}, {y})")))
    })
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

fn setting_that_always_asks(key: &str, value: &serde_json::Value) -> Option<&'static str> {
    match setting::policy(key.trim()) {
        setting::Policy::RunsProgramsOrLoadsFiles => {
            Some("this setting can start programs or load files")
        }
        setting::Policy::WeakensSecurity => Some("this setting can weaken a security check"),
        setting::Policy::TakesAnAction if profile::value_holds_spawn_action(value) => {
            Some("it starts a program")
        }
        _ => None,
    }
}

fn start_program(launch: &approval::Launch) -> Result<(), ErrorData> {
    match launch {
        approval::Launch::App(command) => {
            ipc::perform(&actions::CompositorAction::spawn(command)).map_err(failed)
        }
        approval::Launch::Action(action) => ipc::perform_text(action).map_err(failed),
    }
}

fn acted_and_checked(
    action: actions::CompositorAction,
    expectation: checks::Expectation,
) -> Result<String, ErrorData> {
    if let Some(nothing_to_do) = expectation.already(&Desktop::fresh()) {
        return Ok(nothing_to_do);
    }
    sent_and_checked(expectation, || ipc::perform(&action).map_err(failed))
}

fn sent_and_checked(
    expectation: checks::Expectation,
    send: impl FnOnce() -> Result<(), ErrorData>,
) -> Result<String, ErrorData> {
    send()?;
    let (_, desktop) = checks::wait_until(expectation.wait(), |desktop| {
        expectation.met(desktop) || expectation.answered_instead(desktop).is_some()
    });
    if expectation.met(&desktop) {
        Ok(expectation.success(&desktop))
    } else if let Some(answer) = expectation.answered_instead(&desktop) {
        Ok(answer)
    } else {
        Err(ErrorData::internal_error(
            expectation.no_effect(&desktop),
            None,
        ))
    }
}

fn closed_and_checked(
    action_name: &str,
    window_id: Option<&str>,
    nothing_done: &str,
) -> Result<String, ErrorData> {
    let desktop = Desktop::fresh();
    acted_and_checked(
        actions::CompositorAction::on_window(action_name, window_id),
        checks::Expectation::WindowGone {
            window_id: chosen_or_focused_window(&desktop, window_id, nothing_done)?,
            windows_before: checks::window_ids(&desktop),
        },
    )
}

fn checked_toggle(
    window_id: Option<&str>,
    action: actions::CompositorAction,
    flag: checks::WindowFlag,
) -> Result<String, ErrorData> {
    let desktop = Desktop::fresh();
    let window_id = chosen_or_focused_window(&desktop, window_id, "nothing was toggled")?;
    let was = desktop
        .window(&window_id)
        .ok()
        .flatten()
        .is_some_and(|window| flag.of(window));
    acted_and_checked(
        action,
        checks::Expectation::WindowFlagFlipped {
            window_id,
            flag,
            was,
        },
    )
}

fn chosen_or_focused_window(
    desktop: &Desktop,
    window_id: Option<&str>,
    nothing_done: &str,
) -> Result<String, ErrorData> {
    if let Some(id) = window_id {
        return Ok(id.to_owned());
    }
    desktop
        .focused_window()
        .map_err(failed)?
        .map(|window| window.id)
        .ok_or_else(|| {
            ErrorData::invalid_params(format!("no window has focus, so {nothing_done}"), None)
        })
}

fn refuse_an_unresolvable_workspace(action: &str) -> Result<(), ErrorData> {
    let Some(words) = actions::words_for_command_line(action)
        .ok()
        .and_then(|words| actions::ActionWords::read(&words))
    else {
        return Ok(());
    };
    let Some(selector) = words
        .argument
        .as_deref()
        .filter(|_| actions::selects_a_workspace(&words.name))
    else {
        return Ok(());
    };
    let desktop = Desktop::fresh();
    workspaces::the_one(selector, words.output.as_deref(), workspaces_of(&desktop)?)
        .map(|_| ())
        .map_err(|reason| ErrorData::invalid_params(format!("{reason}; nothing was sent"), None))
}

fn raw_expectation(action: &str) -> Option<checks::Expectation> {
    let words = actions::ActionWords::read(&actions::words_for_command_line(action).ok()?)?;
    let desktop = Desktop::fresh();
    let workspace = || {
        workspaces::the_one(
            words.argument.as_deref()?,
            words.output.as_deref(),
            desktop.workspaces().ok()?,
        )
        .ok()
        .cloned()
    };
    let window_id = || {
        let chosen = words.window.as_deref().or(words.argument.as_deref());
        chosen_or_focused_window(&desktop, chosen, "nothing was checked").ok()
    };
    let flipped = |flag: checks::WindowFlag| {
        let window_id = window_id()?;
        let was = desktop
            .window(&window_id)
            .ok()
            .flatten()
            .is_some_and(|window| flag.of(window));
        Some(checks::Expectation::WindowFlagFlipped {
            window_id,
            flag,
            was,
        })
    };
    match words.name.as_str() {
        "workspace-switch" => Some(checks::Expectation::WorkspaceShown {
            workspace: workspace()?,
        }),
        "window-move-to-workspace" => Some(checks::Expectation::WindowOnWorkspace {
            workspace: workspace()?,
            window_id: chosen_or_focused_window(
                &desktop,
                words.window.as_deref(),
                "nothing was checked",
            )
            .ok()?,
        }),
        "window-toggle-floating" => flipped(checks::WindowFlag::Floating),
        "window-toggle-fullscreen" => flipped(checks::WindowFlag::Fullscreen),
        "workspace-set-layout" => Some(checks::Expectation::LayoutIs {
            workspace: desktop
                .workspaces()
                .ok()?
                .iter()
                .find(|workspace| workspace.focused)?
                .clone(),
            layout: words.argument.as_deref()?.trim().to_lowercase(),
        }),
        "overview-toggle" => Some(checks::Expectation::OverviewOpen(!desktop.overview_open()?)),
        "window-close" | "window-kill" => Some(checks::Expectation::WindowGone {
            window_id: window_id()?,
            windows_before: checks::window_ids(&desktop),
        }),
        _ => None,
    }
}

fn what_changed(before: &Desktop, after: &Desktop) -> Vec<&'static str> {
    let mut changed = Vec::new();
    let without_titles = |desktop: &Desktop| -> Vec<serde_json::Value> {
        desktop
            .window_listing()
            .unwrap_or_default()
            .iter()
            .cloned()
            .map(|mut window| {
                if let Some(fields) = window.as_object_mut() {
                    fields.remove("title");
                }
                window
            })
            .collect()
    };
    if without_titles(before) != without_titles(after) {
        changed.push("windows");
    }
    if before.workspaces().unwrap_or_default() != after.workspaces().unwrap_or_default() {
        changed.push("workspaces");
    }
    if before.overview_open() != after.overview_open() {
        changed.push("the overview");
    }
    changed
}

fn acted_unchecked(action: actions::CompositorAction) -> Result<String, ErrorData> {
    ipc::perform(&action).map_err(failed)?;
    Ok(format!(
        "sent {}: its effect was not checked because Umbriel did not report the state it would \
         change",
        action.summary()
    ))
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

fn resolved_workspace(target: &WorkspaceTarget) -> Result<workspaces::Workspace, ErrorData> {
    let desktop = Desktop::fresh();
    workspaces::the_one(
        &target.workspace,
        target.output.as_deref(),
        workspaces_of(&desktop)?,
    )
    .cloned()
    .map_err(|reason| ErrorData::invalid_params(reason, None))
}

fn on_resolved_workspace(
    name: &str,
    workspace: &workspaces::Workspace,
) -> actions::CompositorAction {
    actions::CompositorAction::on_workspace(
        name,
        &workspace.index.to_string(),
        Some(&workspace.output),
    )
}

fn refused(reason: String) -> ErrorData {
    ErrorData::invalid_request(reason, None)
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

enum PointSpace<'a> {
    Screen,
    Window(&'a str),
    Capture(&'a str),
}

impl PointerPlace {
    fn space(&self) -> Result<PointSpace<'_>, ErrorData> {
        match (self.window_id.as_deref(), self.capture.as_deref()) {
            (Some(_), Some(_)) => Err(ErrorData::invalid_params(
                "pass capture or window_id, not both: capture takes the screenshot image's \
                 pixels, window_id the window's own",
                None,
            )),
            (Some(window_id), None) => Ok(PointSpace::Window(window_id)),
            (None, Some(capture)) => Ok(PointSpace::Capture(capture)),
            (None, None) => Ok(PointSpace::Screen),
        }
    }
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

fn capture_description(
    shot: &screen::Capture,
    notes: &[String],
    remembered: &handles::RememberedCapture,
) -> String {
    std::iter::once(shot.coordinate_note())
        .chain(std::iter::once(remembered.description()))
        .chain(notes.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn area_facts(area: &screen::Area) -> serde_json::Value {
    match area {
        screen::Area::WholeScreen => serde_json::json!({"kind": "screen"}),
        screen::Area::Output(name) => serde_json::json!({"kind": "output", "output": name}),
        screen::Area::Window(id) => serde_json::json!({"kind": "window", "window_id": id}),
        screen::Area::Region(region) => serde_json::json!({
            "kind": "region", "x": region.x, "y": region.y,
            "width": region.width, "height": region.height
        }),
    }
}

fn capture_facts(
    area: &screen::Area,
    shot: &screen::Capture,
    notes: &[String],
    saved_to: Option<&std::path::Path>,
    remembered: &handles::RememberedCapture,
) -> serde_json::Value {
    let unix_ms = shot
        .captured_at
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut facts = serde_json::json!({
        "capture": remembered.handle,
        "monitors": remembered.output_facts(),
        "area": area_facts(area),
        "image_width": shot.encoded_width,
        "image_height": shot.encoded_height,
        "covers": {
            "x": shot.origin_x, "y": shot.origin_y,
            "width": shot.screen_width, "height": shot.screen_height
        },
        "captured_pixels": {"width": shot.native_width, "height": shot.native_height},
        "screen_units_per_image_pixel": {
            "x": shot.screen_width as f64 / shot.encoded_width.max(1) as f64,
            "y": shot.screen_height as f64 / shot.encoded_height.max(1) as f64
        },
        "captured_at": screen::clock_time(shot.captured_at),
        "captured_at_unix_ms": unix_ms,
        "shown_on_screen": shot.shown_on_screen,
        "captured_by": shot.captured_by,
        "notes": shot.notes.iter().chain(notes).collect::<Vec<_>>(),
    });
    if let Some(path) = saved_to {
        facts["saved_to"] = serde_json::json!(path.display().to_string());
    }
    facts
}

struct ScreenText<'a> {
    found: &'a text_search::TextMatch,
    center: (i64, i64),
    top_left: (i64, i64),
    size: (i64, i64),
}

impl<'a> ScreenText<'a> {
    fn on(shot: &screen::Capture, found: &'a text_search::TextMatch) -> ScreenText<'a> {
        let top_left = shot.screen_point(found.left, found.top);
        let bottom_right = shot.screen_point(found.left + found.width, found.top + found.height);
        ScreenText {
            found,
            center: shot.screen_point(found.center_x, found.center_y),
            top_left,
            size: (bottom_right.0 - top_left.0, bottom_right.1 - top_left.1),
        }
    }

    fn facts(&self) -> serde_json::Value {
        serde_json::json!({
            "text": self.found.text,
            "confidence": self.found.confidence,
            "similarity": self.found.similarity,
            "x": self.center.0, "y": self.center.1,
            "left": self.top_left.0, "top": self.top_left.1,
            "width": self.size.0, "height": self.size.1
        })
    }

    fn described_as_candidate(&self) -> String {
        format!(
            "{:?} ({:.0}% alike, confidence {:.0}) at screen ({}, {}) in the box {},{} {}x{}",
            self.found.text,
            self.found.similarity * 100.0,
            self.found.confidence,
            self.center.0,
            self.center.1,
            self.top_left.0,
            self.top_left.1,
            self.size.0,
            self.size.1
        )
    }

    fn described_as_match(&self) -> String {
        format!(
            "{:?} confidence {:.0} at screen ({}, {})",
            self.found.text, self.found.confidence, self.center.0, self.center.1
        )
    }
}

fn match_facts(shot: &screen::Capture, matches: &[text_search::TextMatch]) -> serde_json::Value {
    matches
        .iter()
        .map(|found| ScreenText::on(shot, found).facts())
        .collect()
}

fn miss_described(
    target: &str,
    area: &screen::Area,
    shot: &screen::Capture,
    closest: &[text_search::TextMatch],
) -> String {
    let missed = format!("no match for {target:?} in {}", area.describe());
    if closest.is_empty() {
        return format!("{missed}; no text was recognised there");
    }
    let candidates: Vec<String> = closest
        .iter()
        .map(|candidate| ScreenText::on(shot, candidate).described_as_candidate())
        .collect();
    format!("{missed}; closest: {}", candidates.join(", "))
}

fn input_block_unless_locked(nothing_done: &str) -> Result<seat::InputBlock, ErrorData> {
    let block = seat::input_block_now();
    match block.refusal(nothing_done) {
        Some(message) => Err(ErrorData::invalid_request(message, None)),
        None => Ok(block),
    }
}

fn guarded_input(
    nothing_done: &str,
    send_input: impl FnOnce() -> Result<String, ErrorData>,
) -> Result<String, ErrorData> {
    let block = input_block_unless_locked(nothing_done)?;
    noted(&block, send_input())
}

fn still_unlocked_after_waiting() -> Result<seat::InputBlock, ErrorData> {
    let block = seat::input_block_now();
    if block.locked {
        return Err(ErrorData::invalid_request(
            "the session locked during the wait, so the screen shows the lock screen and \
             what was seen is not the desktop; ask the user to unlock it, then wait again",
            None,
        ));
    }
    Ok(block)
}

fn in_the_way(block: &seat::InputBlock) -> Option<String> {
    (!block.notes.is_empty()).then(|| format!("In the way: {}.", block.notes.join("; ")))
}

fn noted(
    block: &seat::InputBlock,
    outcome: Result<String, ErrorData>,
) -> Result<String, ErrorData> {
    let Some(note) = in_the_way(block) else {
        return outcome;
    };
    match outcome {
        Ok(text) => Ok(format!("{text} {note}")),
        Err(error) => Err(ErrorData {
            message: format!("{} {note}", error.message).into(),
            ..error
        }),
    }
}

fn noted_result(block: &seat::InputBlock, mut result: CallToolResult) -> CallToolResult {
    let Some(note) = in_the_way(block) else {
        return result;
    };
    result.content.push(ContentBlock::text(note));
    if let Some(serde_json::Value::Object(facts)) = result.structured_content.as_mut() {
        facts.insert("blocked_by".to_owned(), serde_json::json!(block.notes));
    }
    result
}

fn why_the_wait_was_quiet(area: &screen::Area) -> String {
    let block = seat::input_block_now();
    let desktop = Desktop::fresh();
    let watched = match area {
        screen::Area::Window(id) => seat::Watched::Window {
            id,
            entry: desktop.window(id).ok().flatten(),
        },
        _ => seat::Watched::Area,
    };
    seat::why_nothing_changed(&block, watched, desktop.outputs().unwrap_or_default())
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

fn matches_described(shot: &screen::Capture, matches: &[text_search::TextMatch]) -> String {
    let mut lines: Vec<String> = matches
        .iter()
        .map(|found| ScreenText::on(shot, found).described_as_match())
        .collect();
    if !shot.shown_on_screen {
        lines.push(
            "The window is not currently shown, so these coordinates only apply after switching \
             to its workspace."
                .to_owned(),
        );
    }
    lines.join("\n")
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
    watcher: Arc<watching::Watcher>,
    pending_launches: Arc<approval::PendingLaunches>,
    captures: Arc<Mutex<handles::CaptureHandles>>,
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
            watcher: Arc::default(),
            pending_launches: Arc::default(),
            captures: Arc::default(),
        }
    }

    fn remember_capture(
        &self,
        area: &screen::Area,
        shot: &screen::Capture,
    ) -> handles::RememberedCapture {
        let desktop = Desktop::fresh();
        let captured = handles::CapturedArea::taken(
            area,
            placement::Rect {
                x: shot.origin_x,
                y: shot.origin_y,
                width: i64::from(shot.screen_width),
                height: i64::from(shot.screen_height),
            },
            (shot.encoded_width, shot.encoded_height),
            desktop.windows().unwrap_or_default(),
            desktop.outputs().unwrap_or_default(),
        );
        handles::RememberedCapture {
            handle: self
                .captures
                .lock()
                .expect("capture handles lock")
                .remember(captured.clone()),
            captured,
        }
    }

    fn point_in_capture(&self, handle: &str, x: i32, y: i32) -> Result<(i32, i32), ErrorData> {
        let refusal = |reason: String| ErrorData::invalid_params(reason, None);
        let captured = self
            .captures
            .lock()
            .expect("capture handles lock")
            .recall(handle)
            .map_err(refusal)?;
        let desktop = Desktop::fresh();
        let stale = captured.stale_because(
            desktop.windows().map_err(failed)?,
            desktop.outputs().map_err(failed)?,
        );
        if let Some(reason) = stale {
            return Err(refusal(format!(
                "capture {} is stale: {reason}; take a new screenshot",
                handle.trim()
            )));
        }
        let (screen_x, screen_y) = captured.screen_point(x, y).map_err(refusal)?;
        if let handles::Covered::Window { window_id, .. } = &captured.covered {
            let placement = placement::window_placement(&desktop, window_id).map_err(failed)?;
            refuse_unreachable_point(&desktop, window_id, &placement, screen_x, screen_y)?;
        }
        Ok((screen_x as i32, screen_y as i32))
    }

    fn screen_point(&self, place: &PointerPlace, x: i32, y: i32) -> Result<(i32, i32), ErrorData> {
        match place.space()? {
            PointSpace::Screen => Ok((x, y)),
            PointSpace::Window(id) => point_in_window(id, x, y),
            PointSpace::Capture(handle) => self.point_in_capture(handle, x, y),
        }
    }

    fn optional_screen_point(
        &self,
        place: &PointerPlace,
        x: Option<i32>,
        y: Option<i32>,
    ) -> Result<Option<PointedAt>, ErrorData> {
        match (x, y) {
            (Some(x), Some(y)) => Ok(Some(PointedAt::at(self.screen_point(place, x, y)?))),
            (None, None) if place.window_id.is_none() && place.capture.is_none() => Ok(None),
            _ => Err(ErrorData::invalid_params(
                "give both x and y (with window_id or capture to make them relative to a window \
                 or a screenshot), or none of them to act where the pointer is",
                None,
            )),
        }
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

    fn permit_setting(
        &self,
        tool: &str,
        key: &str,
        value: Option<&serde_json::Value>,
    ) -> Result<(), ErrorData> {
        match setting::policy(key) {
            setting::Policy::UseKeybindTools => Err(ErrorData::invalid_params(
                format!(
                    "`{}` is a keybind; use set_keybind or remove_keybind for keybinds",
                    key.trim()
                ),
                None,
            )),
            setting::Policy::RunsProgramsOrLoadsFiles | setting::Policy::WeakensSecurity
                if value.is_some() && self.profile < Profile::Full =>
            {
                Err(refused(format!(
                    "`{tool}` cannot change `{}` in the `{}` profile: it can start programs, load \
                     files, or weaken a security check. Restart umbriel-mcp with `--profile full` to \
                     allow it.",
                    key.trim(),
                    self.profile
                )))
            }
            setting::Policy::TakesAnAction => match value {
                Some(value) => self.profile.permit_actions_in(tool, value).map_err(refused),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    fn permit_rule(
        &self,
        tool: &str,
        list: &str,
        fields: &[(String, toml_edit::Value)],
    ) -> Result<(), ErrorData> {
        match rules::needs_full_profile(list.trim(), fields) {
            Some(reason) if self.profile < Profile::Full => Err(refused(format!(
                "`{tool}` cannot change this {} rule in the `{}` profile: {reason}. Restart \
                 umbriel-mcp with `--profile full` to allow it.",
                list.trim(),
                self.profile
            ))),
            _ => Ok(()),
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

    async fn approve_and_write(
        &self,
        peer: &Peer<RoleServer>,
        change: config_edit::PreparedChange,
    ) -> Result<String, ErrorData> {
        approval::ask_then_commit(peer, &self.pending_changes, change, self.keep_backups)
            .await
            .map_err(failed)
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
        let workspace = resolved_workspace(&target)?;
        acted_and_checked(
            on_resolved_workspace("workspace-switch", &workspace),
            checks::Expectation::WorkspaceShown {
                workspace: workspace.clone(),
            },
        )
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
                who_holds_it(&holder)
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
        closed_and_checked(
            "window-close",
            target.window_id.as_deref(),
            "nothing was closed",
        )
    }

    #[tool(
        description = "Kill the process owning a window; acts on the focused window when no id is given."
    )]
    fn kill_window(
        &self,
        Parameters(target): Parameters<WindowTarget>,
    ) -> Result<String, ErrorData> {
        closed_and_checked(
            "window-kill",
            target.window_id.as_deref(),
            "nothing was killed",
        )
    }

    #[tool(
        description = "Move the focused window to a workspace (ws) by position, name, monitor and position (\"DP-1:5\") or id; a bare position means the focused monitor unless output is given. \"ws 5\" means workspace \"5\"."
    )]
    fn move_window_to_workspace(
        &self,
        Parameters(target): Parameters<WorkspaceTarget>,
    ) -> Result<String, ErrorData> {
        let workspace = resolved_workspace(&target)?;
        let window_id = chosen_or_focused_window(&Desktop::fresh(), None, "nothing would move")?;
        acted_and_checked(
            on_resolved_workspace("window-move-to-workspace", &workspace),
            checks::Expectation::WindowOnWorkspace {
                window_id,
                workspace: workspace.clone(),
            },
        )
    }

    #[tool(
        description = "Toggle fullscreen for the focused window. Pass window_id to toggle only if that window has keyboard focus, so another window is never fullscreened by mistake."
    )]
    fn toggle_fullscreen(
        &self,
        Parameters(guard): Parameters<FocusedWindowGuard>,
    ) -> Result<String, ErrorData> {
        if let Some(id) = &guard.window_id {
            require_keyboard_focus(id, "nothing was toggled")?;
        }
        checked_toggle(
            None,
            actions::CompositorAction::plain("window-toggle-fullscreen"),
            checks::WindowFlag::Fullscreen,
        )
    }

    #[tool(description = "Float or tile a window; acts on the focused window when no id is given.")]
    fn toggle_floating(
        &self,
        Parameters(target): Parameters<WindowTarget>,
    ) -> Result<String, ErrorData> {
        checked_toggle(
            target.window_id.as_deref(),
            actions::CompositorAction::on_window(
                "window-toggle-floating",
                target.window_id.as_deref(),
            ),
            checks::WindowFlag::Floating,
        )
    }

    #[tool(
        description = "Resize the focused window by moving one edge by a signed fraction (-0.9 to 0.9)."
    )]
    fn resize_window(
        &self,
        Parameters(request): Parameters<ResizeRequest>,
    ) -> Result<String, ErrorData> {
        let verb = match request.edge.as_str() {
            "left" => "window-modify-width-left",
            "right" => "window-modify-width-right",
            "up" => "window-modify-height-up",
            "down" => "window-modify-height-down",
            other => {
                return Err(ErrorData::invalid_params(
                    format!("unknown edge {other}; expected left, right, up or down"),
                    None,
                ));
            }
        };
        let desktop = Desktop::fresh();
        let window_id = chosen_or_focused_window(&desktop, None, "nothing was resized")?;
        let action = actions::CompositorAction::by_delta(verb, request.delta);
        let size = desktop
            .window(&window_id)
            .ok()
            .flatten()
            .and_then(checks::size);
        match size {
            Some(was) => acted_and_checked(
                action,
                checks::Expectation::WindowResized { window_id, was },
            ),
            None => acted_unchecked(action),
        }
    }

    #[tool(
        description = "Set the active workspace layout: scrolling, dwindle, master or stacking (older Umbriel calls stacking floating; either name works)."
    )]
    fn set_workspace_layout(
        &self,
        Parameters(request): Parameters<LayoutRequest>,
    ) -> Result<String, ErrorData> {
        let action = actions::CompositorAction::set_layout(&request.mode);
        let focused_workspace = Desktop::fresh()
            .workspaces()
            .ok()
            .and_then(|workspaces| workspaces.iter().find(|workspace| workspace.focused))
            .cloned();
        match focused_workspace {
            Some(workspace) => acted_and_checked(
                action,
                checks::Expectation::LayoutIs {
                    workspace,
                    layout: request.mode.trim().to_lowercase(),
                },
            ),
            None => acted_unchecked(action),
        }
    }

    #[tool(description = "Toggle the workspace overview.")]
    fn toggle_overview(&self) -> Result<String, ErrorData> {
        let action = actions::CompositorAction::plain("overview-toggle");
        match Desktop::fresh().overview_open() {
            Some(open) => acted_and_checked(action, checks::Expectation::OverviewOpen(!open)),
            None => acted_unchecked(action),
        }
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
        description = "Run any Umbriel action, for anything the other tools do not cover. Use list_actions for the names and argument syntax. Actions that start a program (spawn) ask the user first, like launch_app. Switching or moving to a workspace, toggling floating, fullscreen or the overview, setting a layout, and closing or killing a window are checked like the dedicated tools, and no effect is an error; any other action reports whether windows, workspaces or the overview changed."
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
        refuse_an_unresolvable_workspace(&request.action)?;
        if let Some(expectation) = raw_expectation(&request.action) {
            return sent_and_checked(expectation, || {
                ipc::perform_text(&request.action).map_err(failed)
            });
        }
        let before = Desktop::taken_now();
        ipc::perform_text(&request.action).map_err(failed)?;
        let (_, after) = checks::wait_until(checks::ACTION_WAIT, |desktop| {
            !what_changed(&before, desktop).is_empty()
        });
        let changed = what_changed(&before, &after);
        Ok(if changed.is_empty() {
            format!(
                "sent {}: nothing visible changed in windows, workspaces or the overview within \
                 1 s; umbriel-mcp cannot check every action's effect, so look if it mattered",
                request.action.trim()
            )
        } else {
            format!(
                "sent {}: {} changed",
                request.action.trim(),
                changed.join(" and ")
            )
        })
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
        guarded_input("the pointer was not moved", || {
            let (x, y) = self.screen_point(&position.place, position.x, position.y)?;
            move_pointer_to(x, y)?;
            Ok(describe_pointer_action(
                "moved the pointer",
                Some(PointedAt::at((x, y))),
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
        guarded_input("nothing was clicked", || {
            let button = request.button.unwrap_or_else(|| "left".to_string());
            let target = self.optional_screen_point(&request.place, request.x, request.y)?;
            if let Some(pointed_at) = &target {
                move_pointer_to(pointed_at.point.0, pointed_at.point.1)?;
            }
            input::click(&button, request.double.unwrap_or(false)).map_err(failed)?;
            Ok(format!(
                "{}. {}",
                describe_pointer_action(&format!("clicked {button}"), target),
                focus_report()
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
        guarded_input("nothing was scrolled", || {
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
            let target = self.optional_screen_point(&request.place, request.x, request.y)?;
            if let Some(pointed_at) = &target {
                move_pointer_to(pointed_at.point.0, pointed_at.point.1)?;
            }
            input::scroll(turn).map_err(failed)?;
            Ok(describe_pointer_action(&wheel_turn_text(turn), target))
        })
    }

    #[tool(
        description = "Press at one point, drag to another, and release. Points are screen coordinates in logical pixels, relative to a window (window_id), or pixels of a screenshot's image (capture). Reports both screen points and what is under each."
    )]
    fn mouse_drag(
        &self,
        Parameters(request): Parameters<DragRequest>,
    ) -> Result<String, ErrorData> {
        guarded_input("nothing was dragged", || {
            let button = request.button.unwrap_or_else(|| "left".to_string());
            let from = self.screen_point(&request.place, request.from_x, request.from_y)?;
            let to = self.screen_point(&request.place, request.to_x, request.to_y)?;
            input::drag(from, to, &button).map_err(|error| {
                failed(error.context(format!(
                    "could not drag from screen ({}, {}) to ({}, {})",
                    from.0, from.1, to.0, to.1
                )))
            })?;
            Ok(format!(
                "{}. {}",
                describe_drag(&button, PointedAt::at(from), PointedAt::at(to)),
                focus_report()
            ))
        })
    }

    #[tool(
        description = "Type literal text into the focused surface. Pass window_id to type only if that window has keyboard focus, so text never lands in another window. Reports where it went."
    )]
    fn type_text(&self, Parameters(request): Parameters<TypeRequest>) -> Result<String, ErrorData> {
        guarded_input("nothing was typed", || {
            if let Some(id) = &request.window_id {
                require_keyboard_focus(id, "nothing was typed")?;
            }
            input::type_text(&request.text, request.delay_ms.unwrap_or(0)).map_err(failed)?;
            Ok(format!(
                "typed {} characters. {}",
                request.text.chars().count(),
                focus_report()
            ))
        })
    }

    #[tool(
        description = "Press a key chord such as ctrl+c, alt+Tab or Return. Pass window_id to press only if that window has keyboard focus. Reports which window has focus afterwards."
    )]
    fn key_press(&self, Parameters(request): Parameters<KeyRequest>) -> Result<String, ErrorData> {
        guarded_input("nothing was pressed", || {
            if let Some(id) = &request.window_id {
                require_keyboard_focus(id, "nothing was pressed")?;
            }
            input::press_keys(&request.keys).map_err(failed)?;
            Ok(format!("pressed {}. {}", request.keys, focus_report()))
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
        let block = input_block_unless_locked("nothing was captured")?;
        let area = match self.area_to_capture(&peer, &request).await? {
            Ok(area) => area,
            Err(message) => return Ok(CallToolResult::success(vec![ContentBlock::text(message)])),
        };
        let max_width = request.max_width.unwrap_or(screen::DEFAULT_MAX_WIDTH);
        let (shot, notes) = self.watcher.capture(&area, max_width).map_err(failed)?;
        let remembered = self.remember_capture(&area, &shot);
        let saved_to = saved_where(request.save_to.as_deref(), &shot)?;
        let result = CallToolResult::success(vec![
            ContentBlock::image(
                BASE64_STANDARD.encode(shot.jpeg().map_err(failed)?),
                "image/jpeg",
            ),
            ContentBlock::text(format!(
                "{}{}",
                capture_description(&shot, &notes, &remembered),
                saved_note(saved_to.as_deref())
            )),
        ]);
        Ok(noted_result(
            &block,
            with_facts(
                result,
                capture_facts(&area, &shot, &notes, saved_to.as_deref(), &remembered),
            ),
        ))
    }

    #[tool(
        description = "Capture the screen, one output, one window or one region and return the text found in it by OCR. A window_id reads that window even on a hidden workspace, without switching to it. When the user asks for this without saying what to capture, set ask_user_what_to_capture so they choose; when you capture for yourself, leave it unset. Returns a capture handle for the mouse tools, like screenshot. The result says how image pixels map onto logical screen pixels."
    )]
    async fn screenshot_with_ocr(
        &self,
        peer: Peer<RoleServer>,
        Parameters(request): Parameters<CaptureRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let block = input_block_unless_locked("nothing was captured")?;
        let area = match self.area_to_capture(&peer, &request).await? {
            Ok(area) => area,
            Err(message) => return Ok(CallToolResult::success(vec![ContentBlock::text(message)])),
        };
        let max_width = request.max_width.unwrap_or(screen::DEFAULT_MAX_WIDTH);
        let (shot, notes) = self.watcher.capture(&area, max_width).map_err(failed)?;
        let recognised = screen::read_text(&shot.native_png).map_err(failed)?;
        let remembered = self.remember_capture(&area, &shot);
        let saved_to = saved_where(request.save_to.as_deref(), &shot)?;
        let result = CallToolResult::success(vec![
            ContentBlock::image(
                BASE64_STANDARD.encode(shot.jpeg().map_err(failed)?),
                "image/jpeg",
            ),
            ContentBlock::text(format!(
                "{}{}\n\nOCR text:\n{recognised}",
                capture_description(&shot, &notes, &remembered),
                saved_note(saved_to.as_deref())
            )),
        ]);
        let mut facts = capture_facts(&area, &shot, &notes, saved_to.as_deref(), &remembered);
        facts["text"] = serde_json::json!(recognised);
        Ok(noted_result(&block, with_facts(result, facts)))
    }

    #[tool(
        description = "Find text on screen and report absolute screen coordinates for each match. Pass window_id or region to search only there, which is faster and avoids matches elsewhere; \"no match\" comes back quickly instead of waiting. Icon-only buttons such as a close cross have no text to find. Coordinates are logical screen pixels. Matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses (Don't Save finds Don’t Save, Launch options... finds Launch options…), and a target of 8 or more letters also matches text that OCR misread slightly. A whole label ranks before the same word inside a longer one. On a miss the result lists up to five closest texts with their boxes."
    )]
    fn find_text_on_screen(
        &self,
        Parameters(request): Parameters<TextSearchRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let block = input_block_unless_locked("nothing was searched")?;
        let area = area_from(request.output, request.window_id, request.region)?;
        let (shot, _) = self
            .watcher
            .capture(&area, screen::DEFAULT_MAX_WIDTH)
            .map_err(failed)?;
        let found = screen::search_text(&shot.native_png, &request.target).map_err(failed)?;
        let text = if found.matches.is_empty() {
            miss_described(&request.target, &area, &shot, &found.closest)
        } else {
            matches_described(&shot, &found.matches)
        };
        Ok(noted_result(
            &block,
            with_facts(
                CallToolResult::success(vec![ContentBlock::text(text)]),
                serde_json::json!({
                    "area": area_facts(&area),
                    "matches": match_facts(&shot, &found.matches),
                    "closest": match_facts(&shot, &found.closest)
                }),
            ),
        ))
    }

    #[tool(
        description = "Find text on screen and left-click its first match, then report which window has focus. Pass window_id or region to search only there; the window must be on screen. Coordinates are logical screen pixels. It clicks the best match. Matching ignores case, spacing, punctuation, quotes, apostrophes and ellipses (Don't Save finds Don’t Save, Launch options... finds Launch options…), and a target of 8 or more letters also matches text that OCR misread slightly. A whole label ranks before the same word inside a longer one. On a miss the result lists up to five closest texts with their boxes."
    )]
    fn click_text(
        &self,
        Parameters(request): Parameters<TextSearchRequest>,
    ) -> Result<String, ErrorData> {
        guarded_input("nothing was clicked", || {
            let area = area_from(request.output, request.window_id, request.region)?;
            let (shot, _) = self
                .watcher
                .capture(&area, screen::DEFAULT_MAX_WIDTH)
                .map_err(failed)?;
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
            let found = screen::search_text(&shot.native_png, &request.target).map_err(failed)?;
            let best = found.matches.first().ok_or_else(|| {
                ErrorData::internal_error(
                    miss_described(&request.target, &area, &shot, &found.closest),
                    Some(serde_json::json!({
                        "area": area_facts(&area),
                        "closest": match_facts(&shot, &found.closest)
                    })),
                )
            })?;
            let (x, y) = shot.screen_point(best.center_x, best.center_y);
            if let screen::Area::Window(id) = &area {
                let desktop = Desktop::fresh();
                let placement = placement::window_placement(&desktop, id).map_err(failed)?;
                refuse_unreachable_point(&desktop, id, &placement, x, y)?;
            }
            let pointed_at = PointedAt::at((x as i32, y as i32));
            move_pointer_to(x as i32, y as i32)?;
            input::click("left", false).map_err(failed)?;
            Ok(format!(
                "{}. {}",
                describe_pointer_action(&format!("clicked {:?}", best.text), Some(pointed_at)),
                focus_report()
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
        input_block_unless_locked("nothing was watched")?;
        let area = area_from(request.output, request.window_id, request.region)?;
        let timeout = watching::bounded(
            request.timeout_ms,
            watching::DEFAULT_WAIT,
            watching::LONGEST_WAIT,
        );
        let watcher = Arc::clone(&self.watcher);
        let target = request.target.clone();
        let waited_area = area.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            watcher.wait_for_text(&waited_area, &target, timeout, screen::DEFAULT_MAX_WIDTH)
        })
        .await
        .map_err(|cause| failed(cause.into()))?
        .map_err(failed)?;
        let block = still_unlocked_after_waiting()?;
        let (text, facts) = match outcome {
            watching::TextWait::Found {
                matches,
                shot,
                notes,
                after,
            } => {
                let mut lines = vec![
                    format!(
                        "{:?} appeared after {}.",
                        request.target,
                        watching::seconds(after)
                    ),
                    matches_described(&shot, &matches),
                ];
                lines.extend(notes);
                let facts = serde_json::json!({
                    "found": true,
                    "after_ms": after.as_millis() as u64,
                    "area": area_facts(&area),
                    "matches": match_facts(&shot, &matches),
                });
                (lines.join("\n"), facts)
            }
            watching::TextWait::NotFound {
                attempts,
                last_look,
                closest,
            } => {
                let why = why_the_wait_was_quiet(&area);
                (
                    format!(
                        "{} within {} ({attempts} looks). Why: {why}.",
                        miss_described(&request.target, &area, &last_look, &closest),
                        watching::seconds(timeout)
                    ),
                    serde_json::json!({"found": false, "area": area_facts(&area), "matches": [],
                                       "closest": match_facts(&last_look, &closest), "why": why}),
                )
            }
        };
        Ok(noted_result(
            &block,
            with_facts(
                CallToolResult::success(vec![ContentBlock::text(text)]),
                facts,
            ),
        ))
    }

    #[tool(
        description = "Wait until the screen changes and then settles, for example after a click, a key press or a reload, and return the settled picture. It compares with your previous capture of the same window, monitor or region, so capture it before acting; that tells \"nothing happened\" apart from \"not updated yet\". Timeout default 10 s, at most 30 s. The settled picture comes with a capture handle for the mouse tools, like screenshot. Positions are logical screen pixels."
    )]
    async fn wait_for_change(
        &self,
        Parameters(request): Parameters<ChangeWaitRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        input_block_unless_locked("nothing was watched")?;
        let area = area_from(request.output, request.window_id, request.region)?;
        let timeout = watching::bounded(
            request.timeout_ms,
            watching::DEFAULT_WAIT,
            watching::LONGEST_WAIT,
        );
        let settle = watching::bounded(
            request.settle_ms,
            watching::DEFAULT_SETTLE,
            watching::LONGEST_SETTLE,
        );
        let watcher = Arc::clone(&self.watcher);
        let waited_area = area.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            watcher.wait_for_change(&waited_area, timeout, settle, screen::DEFAULT_MAX_WIDTH)
        })
        .await
        .map_err(|cause| failed(cause.into()))?
        .map_err(failed)?;
        let block = still_unlocked_after_waiting()?;
        let (shot, notes, summary, change) = match outcome {
            watching::ChangeWait::Settled {
                shot,
                notes,
                changed_after,
                settled_after,
            } => {
                let summary = format!(
                    "{} changed after {} and settled after {}.",
                    area.describe(),
                    watching::seconds(changed_after),
                    watching::seconds(settled_after)
                );
                let change = serde_json::json!({
                    "changed": true, "settled": true,
                    "changed_after_ms": changed_after.as_millis() as u64,
                    "settled_after_ms": settled_after.as_millis() as u64,
                });
                (shot, notes, summary, change)
            }
            watching::ChangeWait::StillChanging {
                shot,
                notes,
                changed_after,
            } => {
                let summary = format!(
                    "{} changed after {} but was still changing at the {} timeout (an \
                     animation or a loading indicator); this is the latest picture.",
                    area.describe(),
                    watching::seconds(changed_after),
                    watching::seconds(timeout)
                );
                let change = serde_json::json!({
                    "changed": true, "settled": false,
                    "changed_after_ms": changed_after.as_millis() as u64,
                });
                (shot, notes, summary, change)
            }
            watching::ChangeWait::Unchanged {
                since,
                compared_with_earlier_capture,
            } => {
                let compared_with = if compared_with_earlier_capture {
                    "your previous capture"
                } else {
                    "the first look (there was no earlier capture of it to compare with)"
                };
                let why = why_the_wait_was_quiet(&area);
                let text = format!(
                    "{} did not change within {}; it still matches {compared_with} from {}. \
                     Why: {why}.",
                    area.describe(),
                    watching::seconds(timeout),
                    screen::clock_time(since)
                );
                return Ok(noted_result(
                    &block,
                    with_facts(
                        CallToolResult::success(vec![ContentBlock::text(text)]),
                        serde_json::json!({"changed": false, "area": area_facts(&area), "why": why}),
                    ),
                ));
            }
        };
        let remembered = self.remember_capture(&area, &shot);
        let mut facts = capture_facts(&area, &shot, &notes, None, &remembered);
        facts["change"] = change;
        Ok(noted_result(
            &block,
            with_facts(
                CallToolResult::success(vec![
                    ContentBlock::image(
                        BASE64_STANDARD.encode(shot.jpeg().map_err(failed)?),
                        "image/jpeg",
                    ),
                    ContentBlock::text(format!(
                        "{summary}\n{}",
                        capture_description(&shot, &notes, &remembered)
                    )),
                ]),
                facts,
            ),
        ))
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
        self.profile
            .permit_action("set_keybind", &request.action)
            .map_err(refused)?;
        match config_edit::prepare_set_keybind(&request.chord, &request.action, request.repeat)
            .map_err(failed)?
        {
            Some(change) => {
                let starts_a_program = profile::is_spawn_action(&request.action)
                    .then_some("it binds a key to start a program");
                self.approve_and_write(&peer, change.asking_every_time_because(starts_a_program))
                    .await
            }
            None => Ok(format!(
                "{} is already bound to {}; nothing changed",
                request.chord.trim(),
                request.action.trim()
            )),
        }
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
        let change = config_edit::prepare_remove_keybind(&request.chord).map_err(failed)?;
        self.approve_and_write(&peer, change).await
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
        self.permit_setting("set_option", &request.key, Some(&request.value))?;
        match setting::prepare_set_option(&request.key, &request.value).map_err(failed)? {
            Some(change) => {
                let reason = setting_that_always_asks(&request.key, &request.value);
                self.approve_and_write(&peer, change.asking_every_time_because(reason))
                    .await
            }
            None => Ok(format!(
                "{} already has that value; nothing changed",
                request.key.trim()
            )),
        }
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
        self.permit_setting("reset_option", &request.key, None)?;
        let change = setting::prepare_reset_option(&request.key).map_err(failed)?;
        self.approve_and_write(&peer, change).await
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
        let fields = rules::fields_for(&request.list, &request.rule).map_err(failed)?;
        self.permit_rule("add_rule", &request.list, &fields)?;
        let reason = rules::needs_full_profile(request.list.trim(), &fields);
        match rules::prepare_add(request.list.trim(), fields).map_err(failed)? {
            Some(change) => {
                self.approve_and_write(&peer, change.asking_every_time_because(reason))
                    .await
            }
            None => Ok("that rule would not change the config; nothing changed".to_owned()),
        }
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
        let fields = rules::fields_for(&request.list, &request.rule).map_err(failed)?;
        self.permit_rule("replace_rule", &request.list, &fields)?;
        let reason = rules::needs_full_profile(request.list.trim(), &fields);
        match rules::prepare_replace(request.list.trim(), request.position, fields)
            .map_err(failed)?
        {
            Some(change) => {
                self.approve_and_write(&peer, change.asking_every_time_because(reason))
                    .await
            }
            None => Ok("the new rule is identical to the old one; nothing changed".to_owned()),
        }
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
        self.permit_rule("remove_rule", &request.list, &[])?;
        let change = rules::prepare_remove(&request.list, request.position).map_err(failed)?;
        self.approve_and_write(&peer, change).await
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
        let block = input_block_unless_locked("nothing was recorded")?;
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
            Chosen::Nothing(message) => return Ok(message),
        };
        let (area, description) = recording_area(output, window_id).map_err(failed)?;
        let recorder = Arc::clone(&self.recorder);
        let audio = request.audio.unwrap_or(false);
        let started_description = description.clone();
        let started =
            tokio::task::spawn_blocking(move || recorder.start(area, started_description, audio))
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
        noted(
            &block,
            Ok(format!(
                "Recording {description}{audio_note} to {}. It stops by itself after {}; call \
                 stop_recording to stop sooner.",
                started.file.display(),
                capture_target::human_duration(seconds)
            )),
        )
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
    use crate::placement::Under;
    use crate::profile::TOOL_ACCESS;
    use crate::register::SERVER_SUMMARY;
    use rmcp::ServerHandler;

    #[test]
    fn a_scroll_at_a_point_names_the_surface_under_it() {
        let report = super::describe_pointer_action(
            "scrolled down 3 notches",
            Some(super::PointedAt {
                point: (10, 20),
                under: Ok(Under::Surface("window a (kitty, \"a\")".to_owned())),
            }),
        );

        assert_eq!(
            report,
            "scrolled down 3 notches at screen (10, 20), over window a (kitty, \"a\")"
        );
    }

    #[test]
    fn a_scroll_over_overlapping_windows_says_it_cannot_tell_which_is_on_top() {
        let report = super::describe_pointer_action(
            "scrolled down 3 notches",
            Some(super::PointedAt {
                point: (10, 20),
                under: Ok(Under::Several(vec![
                    "window a".to_owned(),
                    "window b".to_owned(),
                ])),
            }),
        );

        assert!(
            report.contains("over one of window a or window b"),
            "{report}"
        );
        assert!(report.contains("which of them is on top"), "{report}");
    }

    #[test]
    fn a_scroll_whose_surroundings_could_not_be_read_says_so_instead_of_naming_nothing() {
        let report = super::describe_pointer_action(
            "scrolled down 3 notches",
            Some(super::PointedAt {
                point: (10, 20),
                under: Err("cannot reach umbriel".to_owned()),
            }),
        );

        assert!(!report.contains("no window"), "{report}");
        assert!(
            report.contains("could not ask Umbriel what is there"),
            "{report}"
        );
    }

    #[test]
    fn a_scroll_where_the_pointer_is_explains_why_no_window_is_named() {
        let report = super::describe_pointer_action("scrolled down 3 notches", None);

        assert!(
            report.starts_with("scrolled down 3 notches where the pointer is"),
            "{report}"
        );
        assert!(report.contains("pass x and y"), "{report}");
    }

    #[test]
    fn a_click_or_move_at_a_point_names_the_surface_under_it_too() {
        let editor = || Ok(Under::Surface("window a (kitty, \"a\")".to_owned()));

        assert_eq!(
            super::describe_pointer_action(
                "clicked left",
                Some(super::PointedAt {
                    point: (10, 20),
                    under: editor()
                })
            ),
            "clicked left at screen (10, 20), over window a (kitty, \"a\")"
        );
        assert!(
            super::describe_pointer_action("clicked left", None)
                .starts_with("clicked left where the pointer is")
        );
    }

    #[test]
    fn a_drag_names_the_surfaces_under_both_ends() {
        let report = super::describe_drag(
            "left",
            super::PointedAt {
                point: (10, 20),
                under: Ok(Under::Surface("window a".to_owned())),
            },
            super::PointedAt {
                point: (300, 40),
                under: Ok(Under::Nothing),
            },
        );

        assert_eq!(
            report,
            "dragged left from screen (10, 20), over window a, to screen (300, 40), over no window"
        );
    }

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
            .map(|(name, _)| (*name).to_owned())
            .collect();
        advertised.sort();
        classified.sort();

        assert_eq!(
            advertised, classified,
            "TOOL_ACCESS must list exactly the advertised tools"
        );
    }
}
