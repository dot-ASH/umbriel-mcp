use crate::actions::CompositorAction;
use crate::desktop::{Desktop, Window};
use crate::seat::{self, KeyboardHolder, SessionLock};
use crate::workspaces::Workspace;
use std::time::Duration;

const STARTS_OF_OTHER_RESIZING_ACTIONS: [&str; 4] = [
    "window-set-",
    "window-cycle-",
    "window-modify-",
    "window-toggle-maximize",
];
const ACTION_WAIT: Duration = Duration::from_secs(1);
const CLOSING_WAIT: Duration = Duration::from_secs(3);
const FOCUS_WAIT: Duration = Duration::from_secs(2);

const RECHECK_EVERY: Duration = Duration::from_millis(50);
const OPENING_WAIT: Duration = Duration::from_secs(5);
const RECOGNITION_WAIT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowFlag {
    Floating,
    Fullscreen,
}

impl WindowFlag {
    fn of(self, window: &Window) -> bool {
        match self {
            WindowFlag::Floating => window.floating,
            WindowFlag::Fullscreen => window.fullscreen,
        }
    }

    fn word(self, set: bool) -> String {
        let name = match self {
            WindowFlag::Floating => "floating",
            WindowFlag::Fullscreen => "fullscreen",
        };
        if set {
            name.to_owned()
        } else {
            format!("not {name}")
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Expectation {
    WorkspaceShown {
        workspace: Workspace,
    },
    WindowOnWorkspace {
        window_id: String,
        workspace: Workspace,
    },
    WindowFlagFlipped {
        window_id: String,
        flag: WindowFlag,
        was: bool,
    },
    WindowResized {
        window_id: String,
        was: (i64, i64),
    },
    LayoutIs {
        workspace: Workspace,
        layout: String,
    },
    OverviewOpen(bool),
    WindowGone {
        window_id: String,
        windows_before: Vec<String>,
        app_may_ask_first: bool,
    },
}

fn canonical_layout(layout: &str) -> &str {
    match layout {
        "floating" => "stacking",
        other => other,
    }
}

fn window<'a>(desktop: &'a Desktop, window_id: &str) -> Option<&'a Window> {
    desktop.window(window_id).ok().flatten()
}

fn workspace<'a>(desktop: &'a Desktop, id: &str) -> Option<&'a Workspace> {
    desktop
        .workspaces()
        .ok()?
        .iter()
        .find(|workspace| workspace.id == id)
}

fn size(window: &Window) -> Option<(i64, i64)> {
    window.area.map(|area| (area.width, area.height))
}

fn window_ids(desktop: &Desktop) -> Vec<String> {
    desktop
        .windows()
        .unwrap_or_default()
        .iter()
        .filter(|window| !window.id.is_empty())
        .map(|window| window.id.clone())
        .collect()
}

fn window_name(desktop: &Desktop, window_id: &str) -> String {
    window(desktop, window_id)
        .map(Window::describe)
        .unwrap_or_else(|| format!("window {window_id}"))
}

fn waited(wait: Duration) -> String {
    format!("{} s", wait.as_secs())
}

enum WindowFoundBy<'a> {
    PointersOutput(&'a str),
    IdInThePlannedAction,
    ActionAsWritten,
}

impl Expectation {
    pub fn wait(&self) -> Duration {
        match self {
            Expectation::WindowGone { .. } => CLOSING_WAIT,
            _ => ACTION_WAIT,
        }
    }

    fn window_found_by(&self) -> WindowFoundBy<'_> {
        match self {
            Expectation::WindowFlagFlipped {
                window_id,
                flag: WindowFlag::Fullscreen,
                ..
            }
            | Expectation::WindowResized { window_id, .. } => {
                WindowFoundBy::PointersOutput(window_id)
            }
            Expectation::WindowFlagFlipped {
                flag: WindowFlag::Floating,
                ..
            } => WindowFoundBy::IdInThePlannedAction,
            _ => WindowFoundBy::ActionAsWritten,
        }
    }

    pub fn met(&self, desktop: &Desktop) -> bool {
        match self {
            Expectation::WorkspaceShown { workspace: target } => {
                workspace(desktop, &target.id).is_some_and(|workspace| workspace.active)
            }
            Expectation::WindowOnWorkspace {
                window_id,
                workspace: target,
            } => window(desktop, window_id)
                .is_some_and(|window| window.workspace.as_deref() == Some(target.id.as_str())),
            Expectation::WindowFlagFlipped {
                window_id,
                flag,
                was,
            } => window(desktop, window_id).is_some_and(|window| flag.of(window) != *was),
            Expectation::WindowResized { window_id, was } => window(desktop, window_id)
                .and_then(size)
                .is_some_and(|now| now != *was),
            Expectation::LayoutIs {
                workspace: target,
                layout,
            } => workspace(desktop, &target.id).is_some_and(|workspace| {
                canonical_layout(&workspace.layout) == canonical_layout(layout)
            }),
            Expectation::OverviewOpen(wanted) => desktop.overview_open() == Some(*wanted),
            Expectation::WindowGone { window_id, .. } => window(desktop, window_id).is_none(),
        }
    }

    pub fn success(&self, desktop: &Desktop) -> String {
        match self {
            Expectation::WorkspaceShown { workspace } => format!(
                "switched: {} is now shown on {}",
                workspace.describe(),
                workspace.output
            ),
            Expectation::WindowOnWorkspace {
                window_id,
                workspace,
            } => format!(
                "moved: {} is now on {}",
                window_name(desktop, window_id),
                workspace.describe()
            ),
            Expectation::WindowFlagFlipped {
                window_id,
                flag,
                was,
            } => format!(
                "toggled: {} is now {}",
                window_name(desktop, window_id),
                flag.word(!was)
            ),
            Expectation::WindowResized { window_id, was } => {
                let (width, height) = window(desktop, window_id).and_then(size).unwrap_or(*was);
                format!(
                    "resized: {} is now {width}x{height} (was {}x{})",
                    window_name(desktop, window_id),
                    was.0,
                    was.1
                )
            }
            Expectation::LayoutIs { workspace, layout } => format!(
                "layout: {} now uses {}",
                workspace.describe(),
                canonical_layout(layout)
            ),
            Expectation::OverviewOpen(open) => {
                format!(
                    "the overview is now {}",
                    if *open { "open" } else { "shut" }
                )
            }
            Expectation::WindowGone { window_id, .. } => {
                format!("closed: window {window_id} is gone")
            }
        }
    }

    pub fn already(&self, desktop: &Desktop) -> Option<String> {
        if !self.met(desktop) {
            return None;
        }
        match self {
            Expectation::WorkspaceShown { workspace } => Some(format!(
                "nothing to do: {} is already shown on {}",
                workspace.describe(),
                workspace.output
            )),
            Expectation::WindowOnWorkspace {
                window_id,
                workspace,
            } => Some(format!(
                "nothing to do: {} is already on {}",
                window_name(desktop, window_id),
                workspace.describe()
            )),
            Expectation::LayoutIs { workspace, layout } => Some(format!(
                "nothing to do: {} already uses {}",
                workspace.describe(),
                canonical_layout(layout)
            )),
            _ => None,
        }
    }

    pub fn answered_instead(&self, desktop: &Desktop) -> Option<String> {
        let Expectation::WindowGone {
            window_id,
            windows_before,
            ..
        } = self
        else {
            return None;
        };
        let dialog = dialog_it_opened(desktop, window_id, windows_before)?;
        Some(format!(
            "still open: {} is asking \"{}\" (dialog window {})",
            dialog.app_id.as_deref().unwrap_or("the app"),
            dialog.title.as_deref().unwrap_or_default(),
            dialog.id
        ))
    }

    pub fn no_effect(&self, desktop: &Desktop) -> String {
        let after = waited(self.wait());
        match self {
            Expectation::WorkspaceShown { workspace } => format!(
                "unchanged: {} is still not shown on {} after {after}",
                workspace.describe(),
                workspace.output
            ),
            Expectation::WindowOnWorkspace {
                window_id,
                workspace,
            } => match window(desktop, window_id).and_then(|window| window.workspace.as_deref()) {
                Some(now_on) => format!(
                    "unchanged: {} is still on {now_on} after {after}, not on {}",
                    window_name(desktop, window_id),
                    workspace.describe()
                ),
                None => format!("window {window_id} is gone, so it was not moved"),
            },
            Expectation::WindowFlagFlipped {
                window_id,
                flag,
                was,
            } => format!(
                "unchanged: {} is still {} after {after}",
                window_name(desktop, window_id),
                flag.word(*was)
            ),
            Expectation::WindowResized { window_id, was } => format!(
                "unchanged: {} is still {}x{} after {after}; it may be at its smallest or largest \
                 size, or its layout may not let that edge move",
                window_name(desktop, window_id),
                was.0,
                was.1
            ),
            Expectation::LayoutIs { workspace, layout } => format!(
                "unchanged: {} still uses {} after {after}, not {}",
                workspace.describe(),
                self::workspace(desktop, &workspace.id)
                    .map(|now| now.layout.as_str())
                    .unwrap_or("an unknown layout"),
                canonical_layout(layout)
            ),
            Expectation::OverviewOpen(open) => format!(
                "unchanged: the overview is still {} after {after}",
                if *open { "shut" } else { "open" }
            ),
            Expectation::WindowGone {
                window_id,
                app_may_ask_first,
                ..
            } => format!(
                "unchanged: {} is still open after {after}{}",
                window_name(desktop, window_id),
                if *app_may_ask_first {
                    "; it may be asking something inside its window, such as whether to save, so \
                     take a screenshot of it"
                } else {
                    ""
                }
            ),
        }
    }
}

fn dialog_it_opened<'a>(
    desktop: &'a Desktop,
    window_id: &str,
    windows_before: &[String],
) -> Option<&'a Window> {
    let closing = window(desktop, window_id)?;
    let same_owner = |other: &Window| match (closing.pid, other.pid) {
        (Some(pid), Some(other_pid)) => pid == other_pid,
        _ => closing.app_id.is_some() && closing.app_id == other.app_id,
    };
    desktop.windows().ok()?.iter().find(|other| {
        !other.id.is_empty()
            && !windows_before.iter().any(|before| before == &other.id)
            && same_owner(other)
    })
}

pub trait Umbriel {
    fn desktop(&self) -> Desktop;
    fn session_lock(&self) -> SessionLock;
    fn focus_follows_mouse(&self) -> bool;
    fn send(&self, sending: Sending) -> anyhow::Result<()>;
    fn now(&self) -> std::time::Instant;
    fn pause_until_changed(&self, longest: Duration);
}

pub enum Sending<'a> {
    Typed(&'a crate::actions::CompositorAction),
    AsWritten(&'a str),
}

pub struct LiveUmbriel;

impl Umbriel for LiveUmbriel {
    fn desktop(&self) -> Desktop {
        Desktop::fresh()
    }

    fn session_lock(&self) -> SessionLock {
        seat::session_lock()
    }

    fn focus_follows_mouse(&self) -> bool {
        seat::focus_follows_mouse_in_user_config() == Some(true)
    }

    fn send(&self, sending: Sending) -> anyhow::Result<()> {
        match sending {
            Sending::Typed(action) => crate::ipc::perform(action),
            Sending::AsWritten(text) => crate::ipc::perform_text(text),
        }
    }

    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }

    fn pause_until_changed(&self, longest: Duration) {
        crate::live_state::pause_until_changed(longest)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    Left,
    Right,
    Up,
    Down,
}

impl ResizeEdge {
    pub fn named(name: &str) -> Result<ResizeEdge, String> {
        match name {
            "left" => Ok(ResizeEdge::Left),
            "right" => Ok(ResizeEdge::Right),
            "up" => Ok(ResizeEdge::Up),
            "down" => Ok(ResizeEdge::Down),
            other => Err(format!(
                "unknown edge {other}; expected left, right, up or down"
            )),
        }
    }

    fn action_name(self) -> &'static str {
        match self {
            ResizeEdge::Left => "window-modify-width-left",
            ResizeEdge::Right => "window-modify-width-right",
            ResizeEdge::Up => "window-modify-height-up",
            ResizeEdge::Down => "window-modify-height-down",
        }
    }

    fn from_action_name(name: &str) -> Option<ResizeEdge> {
        match name {
            "window-modify-width-left" => Some(ResizeEdge::Left),
            "window-modify-width-right" => Some(ResizeEdge::Right),
            "window-modify-height-up" => Some(ResizeEdge::Up),
            "window-modify-height-down" => Some(ResizeEdge::Down),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Focus {
        window_id: String,
        warp_pointer: bool,
    },
    SwitchWorkspace {
        workspace: String,
        output: Option<String>,
    },
    MoveWindow {
        workspace: String,
        output: Option<String>,
        silently: bool,
    },
    MoveColumn {
        workspace: String,
        output: Option<String>,
    },
    ToggleFloating {
        window_id: Option<String>,
    },
    ToggleFullscreen {
        window_id: Option<String>,
    },
    Resize {
        edge: ResizeEdge,
        delta: f64,
    },
    SetLayout {
        mode: String,
    },
    ToggleOverview,
    Close {
        window_id: Option<String>,
    },
    Kill {
        window_id: Option<String>,
    },
}

fn resize_from(words: &[String]) -> Option<Request> {
    let [name, delta] = words else {
        return None;
    };
    Some(Request::Resize {
        edge: ResizeEdge::from_action_name(name)?,
        delta: delta.parse().ok()?,
    })
}

impl Request {
    pub fn from_text(action: &str) -> Option<Request> {
        let words = crate::actions::words_for_command_line(action).ok()?;
        if let Some(resize) = resize_from(&words) {
            return Some(resize);
        }
        let read = crate::actions::ActionWords::read(&words)?;
        let workspace = || read.argument.clone();
        let chosen_window = read.window.clone().or_else(|| read.argument.clone());
        let moves_the_focused_window = read.window.is_none();
        Some(match read.name.as_str() {
            "window-focus" | "window-focus-warp" => Request::Focus {
                window_id: chosen_window?,
                warp_pointer: read.name.ends_with("-warp"),
            },
            "workspace-switch" => Request::SwitchWorkspace {
                workspace: workspace()?,
                output: read.output.clone(),
            },
            "window-move-to-workspace" | "window-move-to-workspace-silent"
                if moves_the_focused_window =>
            {
                Request::MoveWindow {
                    workspace: workspace()?,
                    output: read.output.clone(),
                    silently: read.name.ends_with("-silent"),
                }
            }
            "column-move-to-workspace" if moves_the_focused_window => Request::MoveColumn {
                workspace: workspace()?,
                output: read.output.clone(),
            },
            "window-toggle-floating" => Request::ToggleFloating {
                window_id: chosen_window,
            },
            "window-toggle-fullscreen" => Request::ToggleFullscreen {
                window_id: chosen_window,
            },
            "workspace-set-layout" => Request::SetLayout { mode: workspace()? },
            "overview-toggle" => Request::ToggleOverview,
            "window-close" => Request::Close {
                window_id: chosen_window,
            },
            "window-kill" => Request::Kill {
                window_id: chosen_window,
            },
            _ => return None,
        })
    }

    fn action_name(&self) -> &'static str {
        match self {
            Request::Focus {
                warp_pointer: false,
                ..
            } => "window-focus",
            Request::Focus {
                warp_pointer: true, ..
            } => "window-focus-warp",
            Request::SwitchWorkspace { .. } => "workspace-switch",
            Request::MoveWindow {
                silently: false, ..
            } => "window-move-to-workspace",
            Request::MoveWindow { silently: true, .. } => "window-move-to-workspace-silent",
            Request::MoveColumn { .. } => "column-move-to-workspace",
            Request::ToggleFloating { .. } => "window-toggle-floating",
            Request::ToggleFullscreen { .. } => "window-toggle-fullscreen",
            Request::Resize { edge, .. } => edge.action_name(),
            Request::SetLayout { .. } => "workspace-set-layout",
            Request::ToggleOverview => "overview-toggle",
            Request::Close { .. } => "window-close",
            Request::Kill { .. } => "window-kill",
        }
    }

    fn nothing_done(&self) -> &'static str {
        match self {
            Request::MoveWindow { .. } | Request::MoveColumn { .. } => "nothing would move",
            Request::ToggleFloating { .. } | Request::ToggleFullscreen { .. } => {
                "nothing was toggled"
            }
            Request::Resize { .. } => "nothing was resized",
            Request::Close { .. } => "nothing was closed",
            Request::Kill { .. } => "nothing was killed",
            Request::Focus { .. }
            | Request::SwitchWorkspace { .. }
            | Request::SetLayout { .. }
            | Request::ToggleOverview => "nothing was sent",
        }
    }
}

enum Plan {
    Checked {
        action: CompositorAction,
        expectation: Expectation,
    },
    Focusing {
        action: CompositorAction,
        focus: WantedFocus,
    },
    Unverifiable {
        action: CompositorAction,
    },
}

struct WantedFocus {
    window_id: String,
    warp_pointer: bool,
}

enum Unplanned {
    NoFocusedWindow,
    FocusUnreadable(String),
    WorkspacesUnreadable(String),
    NoSuchWorkspace(String),
}

fn on_workspace(action_name: &str, workspace: &Workspace) -> CompositorAction {
    CompositorAction::on_workspace(
        action_name,
        &workspace.index.to_string(),
        Some(&workspace.output),
    )
}

fn resolved(
    desktop: &Desktop,
    workspace: &str,
    output: &Option<String>,
) -> Result<Workspace, Unplanned> {
    let known = desktop
        .workspaces()
        .map_err(|error| Unplanned::WorkspacesUnreadable(format!("{error:#}")))?;
    crate::workspaces::the_one(workspace, output.as_deref(), known)
        .cloned()
        .map_err(Unplanned::NoSuchWorkspace)
}

fn target_window(desktop: &Desktop, chosen: &Option<String>) -> Result<String, Unplanned> {
    if let Some(window_id) = chosen {
        return Ok(window_id.clone());
    }
    match desktop.focused_window() {
        Ok(Some(window)) => Ok(window.id),
        Ok(None) => Err(Unplanned::NoFocusedWindow),
        Err(error) => Err(Unplanned::FocusUnreadable(format!("{error:#}"))),
    }
}

fn flipped(
    desktop: &Desktop,
    action: CompositorAction,
    window_id: String,
    flag: WindowFlag,
) -> Plan {
    let was = window(desktop, &window_id).is_some_and(|window| flag.of(window));
    Plan::Checked {
        action,
        expectation: Expectation::WindowFlagFlipped {
            window_id,
            flag,
            was,
        },
    }
}

fn moved_to(
    desktop: &Desktop,
    request: &Request,
    workspace: &str,
    output: &Option<String>,
) -> Result<Plan, Unplanned> {
    let workspace = resolved(desktop, workspace, output)?;
    Ok(Plan::Checked {
        action: on_workspace(request.action_name(), &workspace),
        expectation: Expectation::WindowOnWorkspace {
            window_id: target_window(desktop, &None)?,
            workspace,
        },
    })
}

fn plan(request: &Request, desktop: &Desktop) -> Result<Plan, Unplanned> {
    match request {
        Request::Focus {
            window_id,
            warp_pointer,
        } => {
            let window_id = window_id.trim();
            Ok(Plan::Focusing {
                action: CompositorAction::on_window(request.action_name(), Some(window_id)),
                focus: WantedFocus {
                    window_id: window_id.to_owned(),
                    warp_pointer: *warp_pointer,
                },
            })
        }
        Request::SwitchWorkspace { workspace, output } => {
            let workspace = resolved(desktop, workspace, output)?;
            Ok(Plan::Checked {
                action: on_workspace(request.action_name(), &workspace),
                expectation: Expectation::WorkspaceShown { workspace },
            })
        }
        Request::MoveWindow {
            workspace, output, ..
        }
        | Request::MoveColumn { workspace, output } => {
            moved_to(desktop, request, workspace, output)
        }
        Request::ToggleFloating { window_id } => {
            let window_id = target_window(desktop, window_id)?;
            Ok(flipped(
                desktop,
                CompositorAction::on_window(request.action_name(), Some(&window_id)),
                window_id,
                WindowFlag::Floating,
            ))
        }
        Request::ToggleFullscreen { window_id } => Ok(flipped(
            desktop,
            CompositorAction::on_window(request.action_name(), window_id.as_deref()),
            target_window(desktop, window_id)?,
            WindowFlag::Fullscreen,
        )),
        Request::Resize { delta, .. } => {
            let window_id = target_window(desktop, &None)?;
            let action = CompositorAction::by_delta(request.action_name(), *delta);
            Ok(match window(desktop, &window_id).and_then(size) {
                Some(was) => Plan::Checked {
                    action,
                    expectation: Expectation::WindowResized { window_id, was },
                },
                None => Plan::Unverifiable { action },
            })
        }
        Request::SetLayout { mode } => {
            let action = CompositorAction::set_layout(mode);
            let focused = desktop
                .workspaces()
                .ok()
                .and_then(|workspaces| workspaces.iter().find(|workspace| workspace.focused));
            Ok(match focused {
                Some(workspace) => Plan::Checked {
                    action,
                    expectation: Expectation::LayoutIs {
                        workspace: workspace.clone(),
                        layout: mode.trim().to_lowercase(),
                    },
                },
                None => Plan::Unverifiable { action },
            })
        }
        Request::ToggleOverview => {
            let action = CompositorAction::plain(request.action_name());
            Ok(match desktop.overview_open() {
                Some(open) => Plan::Checked {
                    action,
                    expectation: Expectation::OverviewOpen(!open),
                },
                None => Plan::Unverifiable { action },
            })
        }
        Request::Close { window_id } | Request::Kill { window_id } => Ok(Plan::Checked {
            action: CompositorAction::on_window(request.action_name(), window_id.as_deref()),
            expectation: Expectation::WindowGone {
                window_id: target_window(desktop, window_id)?,
                windows_before: window_ids(desktop),
                app_may_ask_first: matches!(request, Request::Close { .. }),
            },
        }),
    }
}

fn send_or_explain(umbriel: &impl Umbriel, sending: Sending) -> Result<(), String> {
    umbriel.send(sending).map_err(|error| format!("{error:#}"))
}

fn desktop_once_settled(
    umbriel: &impl Umbriel,
    longest: Duration,
    settled: impl Fn(&Desktop) -> bool,
) -> Desktop {
    let deadline = umbriel.now() + longest;
    loop {
        let desktop = umbriel.desktop();
        if settled(&desktop) {
            return desktop;
        }
        let left = deadline.saturating_duration_since(umbriel.now());
        if left.is_zero() {
            return desktop;
        }
        umbriel.pause_until_changed(left.min(RECHECK_EVERY));
    }
}

#[derive(Debug, PartialEq)]
pub enum Opened {
    Recognised(Window),
    Unrecognised(Vec<Window>),
    Nothing { waited_seconds: u64 },
    NotChecked,
}

fn windows_not_among(desktop: &Desktop, known_ids: &[String]) -> Vec<Window> {
    desktop
        .windows()
        .unwrap_or_default()
        .iter()
        .filter(|window| !window.id.is_empty() && !known_ids.contains(&window.id))
        .cloned()
        .collect()
}

fn window_of_an_app_named(windows: &[Window], names: &[String]) -> Option<Window> {
    windows
        .iter()
        .find(|window| {
            window
                .app_id
                .as_ref()
                .is_some_and(|app_id| names.iter().any(|name| name.eq_ignore_ascii_case(app_id)))
        })
        .cloned()
}

pub fn window_opened_by(
    umbriel: &impl Umbriel,
    sending: Sending,
    names_it_may_use: &[String],
) -> Result<Opened, String> {
    let ids_before: Option<Vec<String>> = umbriel
        .desktop()
        .windows()
        .ok()
        .map(|windows| windows.iter().map(|window| window.id.clone()).collect());
    send_or_explain(umbriel, sending)?;
    let Some(ids_before) = ids_before else {
        return Ok(Opened::NotChecked);
    };
    let new_windows = |desktop: &Desktop| windows_not_among(desktop, &ids_before);
    desktop_once_settled(umbriel, OPENING_WAIT, |desktop| {
        !new_windows(desktop).is_empty()
    });
    let desktop = desktop_once_settled(umbriel, RECOGNITION_WAIT, |desktop| {
        let windows = new_windows(desktop);
        windows.is_empty() || window_of_an_app_named(&windows, names_it_may_use).is_some()
    });
    let windows = new_windows(&desktop);
    Ok(match window_of_an_app_named(&windows, names_it_may_use) {
        Some(window) => Opened::Recognised(window),
        None if windows.is_empty() => Opened::Nothing {
            waited_seconds: OPENING_WAIT.as_secs(),
        },
        None => Opened::Unrecognised(windows),
    })
}

fn checked_answer(umbriel: &impl Umbriel, expectation: &Expectation) -> Result<String, String> {
    let desktop = desktop_once_settled(umbriel, expectation.wait(), |desktop| {
        expectation.met(desktop) || expectation.answered_instead(desktop).is_some()
    });
    if expectation.met(&desktop) {
        Ok(expectation.success(&desktop))
    } else if let Some(answer) = expectation.answered_instead(&desktop) {
        Ok(answer)
    } else {
        Err(expectation.no_effect(&desktop))
    }
}

fn output_under_the_pointer(desktop: &Desktop) -> Option<&str> {
    desktop
        .outputs()
        .ok()?
        .iter()
        .find(|output| output.focused)
        .map(|output| output.name.as_str())
}

fn bring_the_pointer_to_the_window(
    umbriel: &impl Umbriel,
    before: &Desktop,
    window_id: &str,
) -> Result<Option<String>, String> {
    let window_output = window(before, window_id).and_then(|window| window.output.as_deref());
    let (Some(window_output), Some(pointer_output)) =
        (window_output, output_under_the_pointer(before))
    else {
        return Ok(None);
    };
    if window_output == pointer_output {
        return Ok(None);
    }
    let warp = CompositorAction::on_window("window-focus-warp", Some(window_id));
    send_or_explain(umbriel, Sending::Typed(&warp))?;
    let arrived = |desktop: &Desktop| output_under_the_pointer(desktop) == Some(window_output);
    if !arrived(&desktop_once_settled(umbriel, ACTION_WAIT, arrived)) {
        return Err(format!(
            "unchanged: Umbriel would act on {pointer_output}, where the pointer is, and the \
             pointer could not be moved to {} on {window_output}",
            window_name(before, window_id)
        ));
    }
    Ok(Some(format!(
        " (the pointer was moved from {pointer_output} onto the window first, because Umbriel \
         acts on the monitor under the pointer)"
    )))
}

fn checked_on_the_windows_output(
    umbriel: &impl Umbriel,
    before: &Desktop,
    expectation: &Expectation,
    sending: Sending,
) -> Result<String, String> {
    let pointer_note = match expectation.window_found_by() {
        WindowFoundBy::PointersOutput(window_id) => {
            bring_the_pointer_to_the_window(umbriel, before, window_id)?.unwrap_or_default()
        }
        _ => String::new(),
    };
    send_or_explain(umbriel, sending)
        .and_then(|()| checked_answer(umbriel, expectation))
        .map(|answer| format!("{answer}{pointer_note}"))
        .map_err(|refusal| format!("{refusal}{pointer_note}"))
}

fn focus_answer(
    umbriel: &impl Umbriel,
    before: &Desktop,
    wanted: &WantedFocus,
    sending: Sending,
) -> Result<String, String> {
    let window_id = &wanted.window_id;
    let holder_before = seat::keyboard_holder_on(before, umbriel.session_lock());
    if let Some(reason) = holder_before.why_nothing_else_can_take_it()
        && holder_before != KeyboardHolder::Nobody
    {
        return Err(format!(
            "did not focus window {window_id}: {reason} ({}).",
            holder_before.who_holds_it()
        ));
    }
    send_or_explain(umbriel, sending)?;
    let is_the_holder = |desktop: &Desktop, lock: SessionLock| {
        seat::keyboard_holder_on(desktop, lock).window_id() == Some(window_id.as_str())
    };
    let desktop = desktop_once_settled(umbriel, FOCUS_WAIT, |desktop| {
        is_the_holder(desktop, SessionLock::Unlocked)
    });
    let lock = umbriel.session_lock();
    if is_the_holder(&desktop, lock) {
        return Ok(format!("ok: {window_id} now has keyboard focus"));
    }
    let holder = seat::keyboard_holder_on(&desktop, lock);
    Err(format!(
        "window {window_id} did not receive keyboard focus within {} seconds ({}). {} Typing now \
         would not reach {window_id}.",
        FOCUS_WAIT.as_secs(),
        holder.who_holds_it(),
        seat::why_focus_did_not_move(
            &holder,
            !wanted.warp_pointer && umbriel.focus_follows_mouse()
        )
    ))
}

fn focus_before_acting(
    umbriel: &impl Umbriel,
    desktop: &Desktop,
    window_id: &str,
) -> Result<Desktop, String> {
    let focus = WantedFocus {
        window_id: window_id.to_owned(),
        warp_pointer: true,
    };
    let action = CompositorAction::on_window("window-focus-warp", Some(window_id));
    focus_answer(umbriel, desktop, &focus, Sending::Typed(&action))?;
    let desktop = umbriel.desktop();
    match desktop.focused_window() {
        Ok(Some(focused)) if focused.id == window_id => Ok(desktop),
        Ok(Some(focused)) => Err(format!(
            "window {window_id} was focused, but {} took the focus straight afterwards",
            focused.describe()
        )),
        Ok(None) => Err(format!(
            "window {window_id} was focused, but lost the focus straight afterwards"
        )),
        Err(error) => Err(format!("{error:#}")),
    }
}

pub fn perform_on(
    umbriel: &impl Umbriel,
    chosen_window: Option<&str>,
    request: Request,
) -> Result<String, String> {
    let desktop = umbriel.desktop();
    let Some(window_id) = chosen_window.map(str::trim) else {
        return perform_from(umbriel, desktop, request);
    };
    let is_missing = desktop
        .windows()
        .is_ok_and(|windows| windows.iter().all(|window| window.id != window_id));
    if window_id.is_empty() || is_missing {
        return Err(format!(
            "no window with id {window_id:?}, so {}; list_windows shows the ids",
            request.nothing_done()
        ));
    }
    if seat::keyboard_holder_on(&desktop, umbriel.session_lock()).window_id() == Some(window_id) {
        return perform_from(umbriel, desktop, request);
    }
    let desktop = focus_before_acting(umbriel, &desktop, window_id).map_err(|reason| {
        format!(
            "{}, so {}",
            reason.trim_end_matches('.'),
            request.nothing_done()
        )
    })?;
    let focus_note = " (the window was focused first, because it did not have keyboard focus)";
    perform_from(umbriel, desktop, request)
        .map(|answer| format!("{answer}{focus_note}"))
        .map_err(|refusal| format!("{refusal}{focus_note}"))
}

pub fn perform(umbriel: &impl Umbriel, request: Request) -> Result<String, String> {
    perform_on(umbriel, None, request)
}

fn perform_from(
    umbriel: &impl Umbriel,
    desktop: Desktop,
    request: Request,
) -> Result<String, String> {
    match plan(&request, &desktop) {
        Err(Unplanned::NoFocusedWindow) => Err(format!(
            "no window has focus, so {}",
            request.nothing_done()
        )),
        Err(
            Unplanned::FocusUnreadable(reason)
            | Unplanned::WorkspacesUnreadable(reason)
            | Unplanned::NoSuchWorkspace(reason),
        ) => Err(reason),
        Ok(Plan::Focusing { action, focus }) => {
            focus_answer(umbriel, &desktop, &focus, Sending::Typed(&action))
        }
        Ok(Plan::Unverifiable { action }) => {
            send_or_explain(umbriel, Sending::Typed(&action))?;
            Ok(format!(
                "sent {}: its effect was not checked because Umbriel did not report the state it \
                 would change",
                action.summary()
            ))
        }
        Ok(Plan::Checked {
            action,
            expectation,
        }) => {
            if let Some(nothing_to_do) = expectation.already(&desktop) {
                return Ok(nothing_to_do);
            }
            checked_on_the_windows_output(umbriel, &desktop, &expectation, Sending::Typed(&action))
        }
    }
}

pub fn perform_raw(umbriel: &impl Umbriel, action: &str) -> Result<String, String> {
    let desktop = umbriel.desktop();
    let planned = Request::from_text(action).map(|request| plan(&request, &desktop));
    match planned {
        Some(Err(Unplanned::NoSuchWorkspace(reason))) => Err(format!("{reason}; nothing was sent")),
        Some(Err(Unplanned::WorkspacesUnreadable(reason))) => Err(reason),
        Some(Ok(Plan::Focusing { focus, .. })) => {
            focus_answer(umbriel, &desktop, &focus, Sending::AsWritten(action))
        }
        Some(Ok(Plan::Checked {
            action: planned_action,
            expectation,
        })) => {
            let sending = match expectation.window_found_by() {
                WindowFoundBy::IdInThePlannedAction => Sending::Typed(&planned_action),
                _ => Sending::AsWritten(action),
            };
            checked_on_the_windows_output(umbriel, &desktop, &expectation, sending)
        }
        Some(Ok(Plan::Unverifiable { .. }))
        | Some(Err(Unplanned::NoFocusedWindow | Unplanned::FocusUnreadable(_)))
        | None => what_changed_on_the_windows_output(umbriel, desktop, action),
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

fn resizes_the_window_on_the_pointers_output(action: &str) -> bool {
    crate::actions::words_for_command_line(action)
        .ok()
        .and_then(|words| words.first().cloned())
        .is_some_and(|name| {
            STARTS_OF_OTHER_RESIZING_ACTIONS
                .iter()
                .any(|start| name.starts_with(start))
        })
}

fn what_changed_on_the_windows_output(
    umbriel: &impl Umbriel,
    before: Desktop,
    action: &str,
) -> Result<String, String> {
    let focused = resizes_the_window_on_the_pointers_output(action)
        .then(|| before.focused_window().ok().flatten())
        .flatten();
    let pointer_note = match focused {
        Some(window) => bring_the_pointer_to_the_window(umbriel, &before, &window.id)?,
        None => None,
    };
    match pointer_note {
        Some(note) => what_changed_after(umbriel, umbriel.desktop(), action)
            .map(|answer| format!("{answer}{note}"))
            .map_err(|refusal| format!("{refusal}{note}")),
        None => what_changed_after(umbriel, before, action),
    }
}

fn what_changed_after(
    umbriel: &impl Umbriel,
    before: Desktop,
    action: &str,
) -> Result<String, String> {
    before.cache_every_listing();
    send_or_explain(umbriel, Sending::AsWritten(action))?;
    let after = desktop_once_settled(umbriel, ACTION_WAIT, |desktop| {
        !what_changed(&before, desktop).is_empty()
    });
    let changed = what_changed(&before, &after);
    Ok(if changed.is_empty() {
        format!(
            "sent {}: nothing visible changed in windows, workspaces or the overview within 1 s; \
             umbriel-mcp cannot check every action's effect, so look if it mattered",
            action.trim()
        )
    } else {
        format!("sent {}: {} changed", action.trim(), changed.join(" and "))
    })
}

#[cfg(test)]
mod tests {
    mod through_the_interface {
        use super::super::{
            Opened, Request, ResizeEdge, Sending, Umbriel, perform, perform_on, perform_raw,
            window_opened_by,
        };
        use crate::desktop::Desktop;
        use crate::seat::SessionLock;
        use serde_json::{Value, json};
        use std::cell::{Cell, RefCell};
        use std::collections::VecDeque;
        use std::time::{Duration, Instant};

        type Listings = Vec<(&'static str, Value)>;

        struct ScriptedUmbriel {
            upcoming: RefCell<VecDeque<Listings>>,
            current: RefCell<Listings>,
            sent: RefCell<Vec<String>>,
            started: Instant,
            elapsed: Cell<Duration>,
            locks: RefCell<VecDeque<SessionLock>>,
            focus_follows_mouse: bool,
        }

        impl ScriptedUmbriel {
            fn replaying(desktops: Vec<Listings>) -> ScriptedUmbriel {
                ScriptedUmbriel {
                    upcoming: RefCell::new(desktops.into()),
                    current: RefCell::new(Vec::new()),
                    sent: RefCell::new(Vec::new()),
                    started: Instant::now(),
                    elapsed: Cell::new(Duration::ZERO),
                    locks: RefCell::default(),
                    focus_follows_mouse: false,
                }
            }

            fn with_locks(self, locks: &[SessionLock]) -> ScriptedUmbriel {
                ScriptedUmbriel {
                    locks: RefCell::new(locks.iter().copied().collect()),
                    ..self
                }
            }

            fn sent(&self) -> Vec<String> {
                self.sent.borrow().clone()
            }
        }

        impl Umbriel for ScriptedUmbriel {
            fn desktop(&self) -> Desktop {
                if let Some(next) = self.upcoming.borrow_mut().pop_front() {
                    *self.current.borrow_mut() = next;
                }
                Desktop::from_listings(&self.current.borrow())
            }

            fn session_lock(&self) -> SessionLock {
                self.locks
                    .borrow_mut()
                    .pop_front()
                    .unwrap_or(SessionLock::Unlocked)
            }

            fn focus_follows_mouse(&self) -> bool {
                self.focus_follows_mouse
            }

            fn send(&self, sending: Sending) -> anyhow::Result<()> {
                self.sent.borrow_mut().push(match sending {
                    Sending::Typed(action) => action.summary(),
                    Sending::AsWritten(text) => text.to_owned(),
                });
                Ok(())
            }

            fn now(&self) -> Instant {
                self.started + self.elapsed.get()
            }

            fn pause_until_changed(&self, longest: Duration) {
                self.elapsed.set(self.elapsed.get() + longest);
            }
        }

        fn window(workspace: &str, floating: bool, width: i64) -> Value {
            json!({"id": "a", "app_id": "kitty", "title": "shell", "pid": 40, "output": "DP-1",
                   "workspace": workspace, "floating": floating, "fullscreen": false,
                   "visible": true, "x": 0, "y": 0, "w": width, "h": 600})
        }

        fn desktop_with(windows: Vec<Value>, shown: &str, layout: &str) -> Listings {
            vec![
                ("windows", json!(windows)),
                (
                    "workspaces",
                    json!([
                        {"id": "DP-1:2", "name": "1", "index": 1, "output": "DP-1",
                         "layout": layout, "active": shown == "DP-1:2", "focused": shown == "DP-1:2"},
                        {"id": "DP-1:9", "name": "4", "index": 4, "output": "DP-1",
                         "layout": layout, "active": shown == "DP-1:9", "focused": shown == "DP-1:9"}
                    ]),
                ),
                (
                    "focused-window",
                    json!({"id": "a", "app_id": "kitty", "title": "shell"}),
                ),
                ("overview", json!({"open": false})),
            ]
        }

        fn start() -> Listings {
            desktop_with(vec![window("DP-1:2", false, 800)], "DP-1:2", "dwindle")
        }

        fn move_to_four() -> Request {
            Request::MoveWindow {
                workspace: "4".to_owned(),
                output: None,
                silently: false,
            }
        }

        fn focused_on(id: &str) -> Listings {
            vec![
                (
                    "windows",
                    json!([
                        {"id": "a", "app_id": "kitty", "title": "shell"},
                        {"id": "b", "app_id": "zen", "title": "Zen"}
                    ]),
                ),
                ("layers", json!([])),
                ("focused-window", json!({"id": id, "active": true})),
            ]
        }

        fn focus_b(warp_pointer: bool) -> Request {
            Request::Focus {
                window_id: " b ".to_owned(),
                warp_pointer,
            }
        }

        fn windows_open(apps: &[(&str, &str)]) -> Listings {
            let windows: Vec<Value> = apps
                .iter()
                .map(|(id, app_id)| json!({"id": id, "app_id": app_id, "title": "x"}))
                .collect();
            vec![("windows", json!(windows))]
        }

        fn ids_after_starting_firefox(umbriel: &ScriptedUmbriel) -> String {
            let sending = Sending::AsWritten("spawn firefox");
            match window_opened_by(umbriel, sending, &["Firefox".to_owned()]).unwrap() {
                Opened::Recognised(window) => format!("its window {}", window.id),
                Opened::Unrecognised(windows) => {
                    let ids: Vec<&str> = windows.iter().map(|window| window.id.as_str()).collect();
                    format!("perhaps {}", ids.join(" "))
                }
                Opened::Nothing { waited_seconds } => format!("nothing in {waited_seconds}"),
                Opened::NotChecked => "not checked".to_owned(),
            }
        }

        #[test]
        fn a_program_is_answered_with_the_window_it_opened() {
            let before = windows_open(&[("a", "firefox")]);
            let unrelated = windows_open(&[("a", "firefox"), ("b", "mpv")]);
            let both = windows_open(&[("a", "firefox"), ("b", "mpv"), ("c", "firefox")]);

            for (desktops, expected) in [
                (
                    vec![before.clone(), before.clone(), both.clone()],
                    "its window c",
                ),
                (
                    vec![before.clone(), unrelated.clone(), both],
                    "its window c",
                ),
                (vec![before.clone(), unrelated], "perhaps b"),
                (vec![before], "nothing in 5"),
            ] {
                let umbriel = ScriptedUmbriel::replaying(desktops);
                assert_eq!(ids_after_starting_firefox(&umbriel), expected);
                assert_eq!(umbriel.sent(), ["spawn firefox"]);
            }
        }

        #[test]
        fn focus_that_arrives_late_is_confirmed_the_same_way_from_both_entry_points() {
            let late = || {
                ScriptedUmbriel::replaying(vec![
                    focused_on("a"),
                    focused_on("a"),
                    focused_on("a"),
                    focused_on("b"),
                ])
            };
            let (dedicated, raw) = (late(), late());
            let confirmed = Ok("ok: b now has keyboard focus".to_owned());

            assert_eq!(perform(&dedicated, focus_b(true)), confirmed);
            assert_eq!(perform_raw(&raw, "window-focus-warp b"), confirmed);
            assert_eq!(dedicated.sent(), ["window-focus-warp b"]);
            assert_eq!(raw.sent(), ["window-focus-warp b"]);
        }

        #[test]
        fn focus_that_never_arrives_is_an_error_naming_who_has_it() {
            for attempt in [
                |umbriel: &ScriptedUmbriel| perform(umbriel, focus_b(false)),
                |umbriel: &ScriptedUmbriel| perform_raw(umbriel, "window-focus b"),
            ] {
                let umbriel = ScriptedUmbriel::replaying(vec![focused_on("a")]);

                let refusal = attempt(&umbriel).unwrap_err();

                assert!(
                    refusal.starts_with(
                        "window b did not receive keyboard focus within 2 seconds (window a"
                    ),
                    "{refusal}"
                );
                assert!(refusal.contains("menu, dialog or panel"), "{refusal}");
                assert!(umbriel.elapsed.get() >= Duration::from_secs(2));
            }
        }

        #[test]
        fn only_an_unwarped_focus_is_blamed_on_focus_following_the_mouse() {
            let refusal = |warp_pointer| {
                let umbriel = ScriptedUmbriel {
                    focus_follows_mouse: true,
                    ..ScriptedUmbriel::replaying(vec![focused_on("a")])
                };
                perform(&umbriel, focus_b(warp_pointer)).unwrap_err()
            };

            assert!(refusal(false).contains("warp_cursor: true"));
            assert!(!refusal(true).contains("warp_cursor: true"));
        }

        #[test]
        fn focus_is_not_sent_while_the_session_is_locked() {
            let umbriel = ScriptedUmbriel::replaying(vec![focused_on("a")])
                .with_locks(&[SessionLock::Locked]);

            let refusal = perform(&umbriel, focus_b(false)).unwrap_err();

            assert!(
                refusal.starts_with("did not focus window b: the session is locked"),
                "{refusal}"
            );
            assert!(umbriel.sent().is_empty());
        }

        #[test]
        fn focus_on_a_session_that_locks_meanwhile_is_not_reported_as_done() {
            let umbriel = ScriptedUmbriel::replaying(vec![focused_on("a"), focused_on("b")])
                .with_locks(&[SessionLock::Unlocked, SessionLock::Locked]);

            let refusal = perform(&umbriel, focus_b(false)).unwrap_err();

            assert!(refusal.contains("the lock screen has it"), "{refusal}");
        }

        #[test]
        fn a_move_that_takes_effect_names_where_the_window_is_now() {
            let umbriel = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:9", false, 800)], "DP-1:2", "dwindle"),
            ]);

            assert_eq!(
                perform(&umbriel, move_to_four()),
                Ok("moved: window a (kitty, \"shell\") is now on DP-1:4 (id DP-1:9)".to_owned())
            );
            assert_eq!(umbriel.sent().len(), 1);
        }

        #[test]
        fn a_move_with_no_effect_waits_its_second_on_the_clock_and_names_where_the_window_is() {
            let umbriel = ScriptedUmbriel::replaying(vec![start()]);
            let wall_clock = Instant::now();

            let refusal = perform(&umbriel, move_to_four()).unwrap_err();

            assert!(
                refusal.starts_with(
                    "unchanged: window a (kitty, \"shell\") is still on DP-1:2 after 1 s"
                ),
                "{refusal}"
            );
            assert!(umbriel.elapsed.get() >= Duration::from_secs(1));
            assert!(wall_clock.elapsed() < Duration::from_millis(500));
        }

        #[test]
        fn a_switch_names_the_workspace_shown_and_skips_one_already_shown() {
            let shown = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:2", false, 800)], "DP-1:9", "dwindle"),
            ]);
            let already = ScriptedUmbriel::replaying(vec![start()]);
            let switch = |workspace: &str| Request::SwitchWorkspace {
                workspace: workspace.to_owned(),
                output: None,
            };

            assert_eq!(
                perform(&shown, switch("4")),
                Ok("switched: DP-1:4 (id DP-1:9) is now shown on DP-1".to_owned())
            );
            assert_eq!(
                perform(&already, switch("1")),
                Ok("nothing to do: DP-1:1 (id DP-1:2) is already shown on DP-1".to_owned())
            );
            assert!(already.sent().is_empty());
        }

        #[test]
        fn a_toggle_says_what_the_window_is_now_or_that_it_is_unchanged() {
            let toggled = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:2", true, 800)], "DP-1:2", "dwindle"),
            ]);
            let unchanged = ScriptedUmbriel::replaying(vec![start()]);
            let floating = || Request::ToggleFloating { window_id: None };

            assert_eq!(
                perform(&toggled, floating()),
                Ok("toggled: window a (kitty, \"shell\") is now floating".to_owned())
            );
            assert!(
                perform(&unchanged, floating())
                    .unwrap_err()
                    .contains("unchanged: window a (kitty, \"shell\") is still not floating")
            );
        }

        fn with_the_pointer_on(pointer_output: &str, mut listings: Listings) -> Listings {
            listings.push((
                "outputs",
                json!([
                    {"name": "DP-1", "enabled": true, "focused": pointer_output == "DP-1"},
                    {"name": "HDMI-A-1", "enabled": true, "focused": pointer_output == "HDMI-A-1"}
                ]),
            ));
            listings
        }

        fn fullscreen() -> Listings {
            let mut covering = window("DP-1:2", false, 800);
            covering["fullscreen"] = json!(true);
            desktop_with(vec![covering], "DP-1:2", "dwindle")
        }

        #[test]
        fn fullscreen_and_resize_bring_the_pointer_to_the_windows_output_first() {
            let wider = desktop_with(vec![window("DP-1:2", false, 900)], "DP-1:2", "dwindle");
            for (text, changed, answer) in [
                (
                    "window-toggle-fullscreen",
                    fullscreen(),
                    "toggled: window a (kitty, \"shell\") is now fullscreen",
                ),
                (
                    "window-modify-width-right 0.1",
                    wider,
                    "resized: window a (kitty, \"shell\") is now 900x600 (was 800x600)",
                ),
            ] {
                let elsewhere = || {
                    ScriptedUmbriel::replaying(vec![
                        with_the_pointer_on("HDMI-A-1", start()),
                        with_the_pointer_on("DP-1", start()),
                        with_the_pointer_on("DP-1", changed.clone()),
                    ])
                };
                let already_there = ScriptedUmbriel::replaying(vec![
                    with_the_pointer_on("DP-1", start()),
                    with_the_pointer_on("DP-1", changed.clone()),
                ]);
                let from_the_tool = elsewhere();
                let from_run_action = elsewhere();
                let moved_answer = format!(
                    "{answer} (the pointer was moved from HDMI-A-1 onto the window first, because \
                     Umbriel acts on the monitor under the pointer)"
                );

                assert_eq!(
                    perform(&from_the_tool, Request::from_text(text).unwrap()),
                    Ok(moved_answer.clone())
                );
                assert_eq!(perform_raw(&from_run_action, text), Ok(moved_answer));
                assert_eq!(perform_raw(&already_there, text), Ok(answer.to_owned()));
                assert_eq!(from_the_tool.sent().len(), 2);
                assert!(from_the_tool.sent()[0].starts_with("window-focus-warp"));
                assert_eq!(from_run_action.sent()[1], text);
                assert_eq!(already_there.sent(), [text]);
            }
        }

        fn with_focus_on(id: &str, mut listings: Listings) -> Listings {
            for (command, reply) in &mut listings {
                if *command == "focused-window" {
                    *reply = json!({"id": id, "active": true});
                }
            }
            listings.push(("layers", json!([])));
            listings
        }

        fn widen() -> Request {
            Request::from_text("window-modify-width-right 0.1").unwrap()
        }

        #[test]
        fn a_named_window_without_focus_is_focused_before_the_action() {
            let elsewhere = with_the_pointer_on("HDMI-A-1", with_focus_on("b", start()));
            let focused = with_the_pointer_on("DP-1", with_focus_on("a", start()));
            let wider = desktop_with(vec![window("DP-1:2", false, 900)], "DP-1:2", "dwindle");
            let wider = with_the_pointer_on("DP-1", with_focus_on("a", wider));
            let umbriel = ScriptedUmbriel::replaying(vec![
                elsewhere,
                focused.clone(),
                focused.clone(),
                wider.clone(),
            ]);
            let already_focused = ScriptedUmbriel::replaying(vec![focused, wider]);
            let resized = "resized: window a (kitty, \"shell\") is now 900x600 (was 800x600)";

            assert_eq!(
                perform_on(&umbriel, Some("a"), widen()),
                Ok(format!(
                    "{resized} (the window was focused first, because it did not have keyboard \
                     focus)"
                ))
            );
            assert_eq!(
                umbriel.sent(),
                ["window-focus-warp a", "window-modify-width-right 0.1"]
            );
            assert_eq!(
                perform_on(&already_focused, Some("a"), widen()),
                Ok(resized.to_owned())
            );
            assert_eq!(already_focused.sent(), ["window-modify-width-right 0.1"]);
        }

        #[test]
        fn another_window_that_takes_the_focus_back_is_not_acted_on() {
            let umbriel = ScriptedUmbriel::replaying(vec![
                with_focus_on("b", start()),
                with_focus_on("a", start()),
                with_focus_on("b", start()),
            ]);

            let refusal = perform_on(&umbriel, Some("a"), widen()).unwrap_err();

            assert!(
                refusal.contains("took the focus straight afterwards, so nothing was resized"),
                "{refusal}"
            );
            assert_eq!(umbriel.sent(), ["window-focus-warp a"]);
        }

        #[test]
        fn a_blank_or_unknown_window_is_refused_before_anything_is_sent() {
            for window_id in [" ", "gone"] {
                let umbriel = ScriptedUmbriel::replaying(vec![with_focus_on("a", start())]);

                let refusal = perform_on(&umbriel, Some(window_id), widen()).unwrap_err();

                assert!(refusal.starts_with("no window with id"), "{refusal}");
                assert!(umbriel.sent().is_empty());
            }
        }

        #[test]
        fn nothing_is_done_when_the_named_window_cannot_be_focused() {
            let umbriel = ScriptedUmbriel::replaying(vec![with_the_pointer_on(
                "HDMI-A-1",
                with_focus_on("b", start()),
            )]);

            let refusal = perform_on(&umbriel, Some("a"), widen()).unwrap_err();

            assert!(
                refusal.contains("did not receive keyboard focus")
                    && refusal.ends_with(", so nothing was resized"),
                "{refusal}"
            );
            assert_eq!(umbriel.sent(), ["window-focus-warp a"]);
        }

        #[test]
        fn nothing_is_toggled_when_the_pointer_stays_on_the_other_output() {
            let umbriel =
                ScriptedUmbriel::replaying(vec![with_the_pointer_on("HDMI-A-1", start())]);

            let refusal =
                perform(&umbriel, Request::ToggleFullscreen { window_id: None }).unwrap_err();

            assert!(refusal.contains("could not be moved"), "{refusal}");
            assert_eq!(umbriel.sent().len(), 1);
        }

        #[test]
        fn every_resizing_action_brings_the_pointer_to_the_windows_output_first() {
            let wider = desktop_with(vec![window("DP-1:2", false, 900)], "DP-1:2", "dwindle");
            for text in [
                "window-set-primary-extent 0.7",
                "window-cycle-secondary-extent",
                "window-modify-primary-extent:0.1",
                "window-toggle-maximize",
            ] {
                let umbriel = ScriptedUmbriel::replaying(vec![
                    with_the_pointer_on("HDMI-A-1", start()),
                    with_the_pointer_on("DP-1", start()),
                    with_the_pointer_on("DP-1", start()),
                    with_the_pointer_on("DP-1", wider.clone()),
                ]);

                let answer = perform_raw(&umbriel, text).unwrap();

                assert!(
                    answer.starts_with(&format!(
                        "sent {text}: windows changed (the pointer was moved from HDMI-A-1"
                    )),
                    "{answer}"
                );
                assert!(umbriel.sent()[0].starts_with("window-focus-warp"));
                assert_eq!(umbriel.sent()[1..], [text]);
            }
        }

        #[test]
        fn a_floating_toggle_names_the_focused_window_so_the_pointer_can_stay() {
            let floating = || {
                ScriptedUmbriel::replaying(vec![
                    with_the_pointer_on("HDMI-A-1", start()),
                    with_the_pointer_on(
                        "HDMI-A-1",
                        desktop_with(vec![window("DP-1:2", true, 800)], "DP-1:2", "dwindle"),
                    ),
                ])
            };
            let from_the_tool = floating();
            let from_run_action = floating();

            perform(&from_the_tool, Request::ToggleFloating { window_id: None }).unwrap();
            perform_raw(&from_run_action, "window-toggle-floating").unwrap();

            assert_eq!(from_the_tool.sent().len(), 1);
            assert!(
                from_the_tool.sent()[0].ends_with(" a"),
                "{:?}",
                from_the_tool.sent()
            );
            assert_eq!(from_run_action.sent(), from_the_tool.sent());
        }

        #[test]
        fn a_layout_change_with_no_effect_names_the_layout_still_in_use() {
            let umbriel = ScriptedUmbriel::replaying(vec![start()]);

            let refusal = perform(
                &umbriel,
                Request::SetLayout {
                    mode: "master".to_owned(),
                },
            )
            .unwrap_err();

            assert!(
                refusal.contains("still uses dwindle after 1 s, not master"),
                "{refusal}"
            );
        }

        #[test]
        fn a_tool_is_refused_before_sending_without_a_focused_window_or_a_known_workspace() {
            let mut unfocused = start();
            unfocused[2].1 = Value::Null;
            let without_focus = ScriptedUmbriel::replaying(vec![unfocused]);
            let elsewhere = ScriptedUmbriel::replaying(vec![start()]);

            let no_focus = perform(&without_focus, move_to_four()).unwrap_err();
            let unknown = perform(
                &elsewhere,
                Request::SwitchWorkspace {
                    workspace: "nowhere".to_owned(),
                    output: None,
                },
            )
            .unwrap_err();

            assert!(
                no_focus.contains("no window has focus, so nothing would move"),
                "{no_focus}"
            );
            assert!(
                unknown.starts_with("no workspace matches \"nowhere\""),
                "{unknown}"
            );
            assert!(!unknown.contains("nothing was sent"), "{unknown}");
            assert!(without_focus.sent().is_empty() && elsewhere.sent().is_empty());
        }

        #[test]
        fn a_tool_whose_state_umbriel_does_not_report_is_sent_unchecked() {
            let mut overview_unknown = start();
            overview_unknown.pop();
            let umbriel = ScriptedUmbriel::replaying(vec![overview_unknown]);

            assert_eq!(
                perform(&umbriel, Request::ToggleOverview),
                Ok(
                    "sent overview-toggle: its effect was not checked because Umbriel did not \
                    report the state it would change"
                        .to_owned()
                )
            );
        }

        #[test]
        fn a_close_says_the_window_is_gone_or_names_the_dialog_it_opened_or_waits_three_seconds() {
            let mut dialog = window("DP-1:2", false, 300);
            dialog["id"] = json!("dialog");
            dialog["title"] = json!("Close this window?");
            let gone = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![], "DP-1:2", "dwindle"),
            ]);
            let asking = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(
                    vec![window("DP-1:2", false, 800), dialog],
                    "DP-1:2",
                    "dwindle",
                ),
            ]);
            let stuck = ScriptedUmbriel::replaying(vec![start()]);
            let close = || Request::Close { window_id: None };

            assert_eq!(
                perform(&gone, close()),
                Ok("closed: window a is gone".to_owned())
            );
            assert_eq!(
                perform(&asking, close()),
                Ok(
                    "still open: kitty is asking \"Close this window?\" (dialog window dialog)"
                        .to_owned()
                )
            );
            assert_eq!(
                perform(&stuck, close()),
                Err(
                    "unchanged: window a (kitty, \"shell\") is still open after 3 s; it may be \
                     asking something inside its window, such as whether to save, so take a \
                     screenshot of it"
                        .to_owned()
                )
            );
            assert_eq!(
                perform(
                    &ScriptedUmbriel::replaying(vec![start()]),
                    Request::Kill { window_id: None }
                ),
                Err("unchanged: window a (kitty, \"shell\") is still open after 3 s".to_owned())
            );
            assert!(stuck.elapsed.get() >= Duration::from_secs(3));
        }

        #[test]
        fn a_raw_action_it_cannot_check_reports_what_changed_ignoring_titles() {
            let mut retitled = window("DP-1:2", false, 800);
            retitled["title"] = json!("shell: 12:01");
            let only_retitled = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![retitled], "DP-1:2", "dwindle"),
            ]);
            let changed_at_once = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:2", true, 800)], "DP-1:2", "dwindle"),
            ]);

            assert!(
                perform_raw(&only_retitled, "workspace-toggle-show-desktop")
                    .unwrap()
                    .contains("nothing visible changed in windows, workspaces or the overview")
            );
            assert_eq!(
                perform_raw(&changed_at_once, "workspace-toggle-show-desktop"),
                Ok("sent workspace-toggle-show-desktop: windows changed".to_owned())
            );
        }

        #[test]
        fn a_raw_action_is_checked_like_the_tool_and_sent_exactly_as_written() {
            for written in [
                "window-move-to-workspace 4 --output DP-1",
                "window-move-to-workspace:4/DP-1",
            ] {
                let umbriel = ScriptedUmbriel::replaying(vec![start()]);
                let refusal = perform_raw(&umbriel, written).unwrap_err();
                assert!(
                    refusal.starts_with("unchanged: window a"),
                    "{written}: {refusal}"
                );
                assert_eq!(umbriel.sent(), [written]);
            }
        }

        #[test]
        fn a_raw_switch_to_the_shown_workspace_is_still_sent() {
            let umbriel = ScriptedUmbriel::replaying(vec![start()]);

            assert_eq!(
                perform_raw(&umbriel, "workspace-switch 1"),
                Ok("switched: DP-1:1 (id DP-1:2) is now shown on DP-1".to_owned())
            );
            assert_eq!(umbriel.sent(), ["workspace-switch 1"]);
        }

        #[test]
        fn a_raw_action_naming_an_unknown_workspace_is_refused_before_sending() {
            let umbriel = ScriptedUmbriel::replaying(vec![start()]);

            let refusal = perform_raw(&umbriel, "workspace-switch nowhere").unwrap_err();

            assert!(
                refusal.starts_with("no workspace matches \"nowhere\""),
                "{refusal}"
            );
            assert!(refusal.ends_with("; nothing was sent"), "{refusal}");
            assert!(umbriel.sent().is_empty());
        }

        #[test]
        fn a_raw_action_with_no_window_to_check_is_sent_and_reported_by_what_changed() {
            let mut unfocused = start();
            unfocused[2].1 = Value::Null;
            let umbriel = ScriptedUmbriel::replaying(vec![unfocused]);

            let report = perform_raw(&umbriel, "window-toggle-floating").unwrap();

            assert!(
                report.starts_with("sent window-toggle-floating: nothing visible changed"),
                "{report}"
            );
        }

        #[test]
        fn silent_and_column_moves_and_resizes_through_run_action_are_now_checked() {
            let moved = || desktop_with(vec![window("DP-1:9", false, 800)], "DP-1:2", "dwindle");
            let silent = ScriptedUmbriel::replaying(vec![start(), moved()]);
            let column = ScriptedUmbriel::replaying(vec![start(), moved()]);
            let resized = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:2", false, 900)], "DP-1:2", "dwindle"),
            ]);
            let moved_text = "moved: window a (kitty, \"shell\") is now on DP-1:4 (id DP-1:9)";

            assert_eq!(
                perform_raw(&silent, "window-move-to-workspace-silent 4"),
                Ok(moved_text.to_owned())
            );
            assert_eq!(
                perform_raw(&column, "column-move-to-workspace:4"),
                Ok(moved_text.to_owned())
            );
            assert_eq!(
                perform_raw(&resized, "window-modify-width-right 0.1"),
                Ok("resized: window a (kitty, \"shell\") is now 900x600 (was 800x600)".to_owned())
            );
        }

        fn listed_for_both_entry_points(request: &Request) -> &'static str {
            match request {
                Request::Focus {
                    warp_pointer: false,
                    ..
                } => "window-focus b",
                Request::Focus {
                    warp_pointer: true, ..
                } => "window-focus-warp b",
                Request::SwitchWorkspace { .. } => "workspace-switch 4 --output DP-1",
                Request::MoveWindow {
                    silently: false, ..
                } => "window-move-to-workspace 4",
                Request::MoveWindow { silently: true, .. } => "window-move-to-workspace-silent 4",
                Request::MoveColumn { .. } => "column-move-to-workspace 4",
                Request::ToggleFloating { .. } => "window-toggle-floating",
                Request::ToggleFullscreen { .. } => "window-toggle-fullscreen",
                Request::Resize { .. } => "window-modify-height-up -0.2",
                Request::SetLayout { .. } => "workspace-set-layout master",
                Request::ToggleOverview => "overview-toggle",
                Request::Close { .. } => "window-close",
                Request::Kill { .. } => "window-kill",
            }
        }

        #[test]
        fn every_request_a_tool_builds_is_also_what_run_action_reads_from_its_text() {
            let built_by_tools = [
                Request::Focus {
                    window_id: "b".to_owned(),
                    warp_pointer: false,
                },
                Request::Focus {
                    window_id: "b".to_owned(),
                    warp_pointer: true,
                },
                Request::SwitchWorkspace {
                    workspace: "4".to_owned(),
                    output: Some("DP-1".to_owned()),
                },
                Request::MoveWindow {
                    workspace: "4".to_owned(),
                    output: None,
                    silently: false,
                },
                Request::MoveWindow {
                    workspace: "4".to_owned(),
                    output: None,
                    silently: true,
                },
                Request::MoveColumn {
                    workspace: "4".to_owned(),
                    output: None,
                },
                Request::ToggleFloating { window_id: None },
                Request::ToggleFullscreen { window_id: None },
                Request::Resize {
                    edge: ResizeEdge::Up,
                    delta: -0.2,
                },
                Request::SetLayout {
                    mode: "master".to_owned(),
                },
                Request::ToggleOverview,
                Request::Close { window_id: None },
                Request::Kill { window_id: None },
            ];

            for request in built_by_tools {
                let text = listed_for_both_entry_points(&request);
                assert_eq!(Request::from_text(text), Some(request), "{text}");
            }
            assert_eq!(Request::from_text("workspace-toggle-show-desktop"), None);
        }

        #[test]
        fn a_resize_names_the_new_size_or_says_the_window_kept_its_size() {
            let resized = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:2", false, 900)], "DP-1:2", "dwindle"),
            ]);
            let kept = ScriptedUmbriel::replaying(vec![start()]);
            let widen = || Request::Resize {
                edge: ResizeEdge::Right,
                delta: 0.1,
            };

            assert_eq!(
                perform(&resized, widen()),
                Ok("resized: window a (kitty, \"shell\") is now 900x600 (was 800x600)".to_owned())
            );
            assert!(
                perform(&kept, widen()).unwrap_err().starts_with(
                    "unchanged: window a (kitty, \"shell\") is still 800x600 after 1 s"
                )
            );
        }

        #[test]
        fn an_overview_toggle_is_checked_when_umbriel_reports_the_overview() {
            let mut opened = start();
            opened[3].1 = json!({"open": true});
            let toggled = ScriptedUmbriel::replaying(vec![start(), opened]);
            let stuck = ScriptedUmbriel::replaying(vec![start()]);

            assert_eq!(
                perform(&toggled, Request::ToggleOverview),
                Ok("the overview is now open".to_owned())
            );
            assert_eq!(
                perform(&stuck, Request::ToggleOverview),
                Err("unchanged: the overview is still shut after 1 s".to_owned())
            );
        }

        #[test]
        fn asking_for_the_floating_layout_is_met_by_stacking() {
            let umbriel = ScriptedUmbriel::replaying(vec![
                start(),
                desktop_with(vec![window("DP-1:2", false, 800)], "DP-1:2", "stacking"),
            ]);

            assert_eq!(
                perform(
                    &umbriel,
                    Request::SetLayout {
                        mode: "floating".to_owned()
                    }
                ),
                Ok("layout: DP-1:1 (id DP-1:2) now uses stacking".to_owned())
            );
        }

        #[test]
        fn a_switch_that_leaves_the_workspace_hidden_says_so() {
            let umbriel = ScriptedUmbriel::replaying(vec![start()]);

            assert_eq!(
                perform(
                    &umbriel,
                    Request::SwitchWorkspace {
                        workspace: "4".to_owned(),
                        output: None
                    }
                ),
                Err(
                    "unchanged: DP-1:4 (id DP-1:9) is still not shown on DP-1 after 1 s".to_owned()
                )
            );
        }

        #[test]
        fn run_action_reads_a_negative_resize_but_leaves_other_unusual_forms_to_the_diff() {
            assert_eq!(
                Request::from_text("window-modify-width-left -0.25"),
                Some(Request::Resize {
                    edge: ResizeEdge::Left,
                    delta: -0.25
                })
            );
            for unusual in [
                "workspace-switch -1",
                "window-move-to-workspace 4 --window b",
                "window-modify-width-left 0.1 --window b",
            ] {
                assert_eq!(Request::from_text(unusual), None, "{unusual}");
            }
        }
    }
}
