use crate::desktop::{Desktop, Window};
use crate::workspaces::Workspace;
use std::time::Duration;

pub const ACTION_WAIT: Duration = Duration::from_secs(1);
pub const CLOSING_WAIT: Duration = Duration::from_secs(3);

const RECHECK_EVERY: Duration = Duration::from_millis(50);

pub fn wait_until(longest: Duration, settled: impl Fn(&Desktop) -> bool) -> (bool, Desktop) {
    let deadline = std::time::Instant::now() + longest;
    loop {
        let desktop = Desktop::fresh();
        if settled(&desktop) {
            return (true, desktop);
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return (false, desktop);
        }
        crate::live_state::pause_until_changed(left.min(RECHECK_EVERY));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowFlag {
    Floating,
    Fullscreen,
}

impl WindowFlag {
    pub fn of(self, window: &Window) -> bool {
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
pub enum Expectation {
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

pub fn size(window: &Window) -> Option<(i64, i64)> {
    window.area.map(|area| (area.width, area.height))
}

pub fn window_ids(desktop: &Desktop) -> Vec<String> {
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

impl Expectation {
    pub fn wait(&self) -> Duration {
        match self {
            Expectation::WindowGone { .. } => CLOSING_WAIT,
            _ => ACTION_WAIT,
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
            Expectation::WindowGone { window_id, .. } => format!(
                "unchanged: {} is still open after {after}",
                window_name(desktop, window_id)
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

#[cfg(test)]
mod tests {
    use super::{Expectation, WindowFlag};
    use crate::desktop::Desktop;
    use crate::workspaces::Workspace;
    use serde_json::{Value, json};
    use std::time::Duration;

    fn workspace(id: &str, index: u64, active: bool, layout: &str) -> (Workspace, Value) {
        let parsed = Workspace {
            id: id.to_owned(),
            name: index.to_string(),
            index,
            output: "DP-1".to_owned(),
            layout: layout.to_owned(),
            active,
            focused: active,
        };
        (
            parsed,
            json!({"id": id, "layout": layout, "active": active}),
        )
    }

    fn window(workspace: &str, floating: bool, w: i64) -> Value {
        json!({"id": "a", "app_id": "kitty", "title": "shell", "workspace": workspace,
               "floating": floating, "fullscreen": false, "x": 0, "y": 0, "w": w, "h": 600})
    }

    fn listed_workspace(workspace: &Workspace) -> Value {
        json!({"id": workspace.id, "name": workspace.name, "index": workspace.index,
               "output": workspace.output, "layout": workspace.layout,
               "active": workspace.active, "focused": workspace.focused})
    }

    fn desktop_with_overview(
        windows: Vec<Value>,
        workspaces: Vec<Workspace>,
        overview_open: bool,
    ) -> Desktop {
        let workspaces: Vec<Value> = workspaces.iter().map(listed_workspace).collect();
        Desktop::from_listings(&[
            ("windows", json!(windows)),
            ("workspaces", json!(workspaces)),
            ("overview", json!({"open": overview_open})),
        ])
    }

    fn desktop_with(windows: Vec<Value>, workspaces: Vec<Workspace>) -> Desktop {
        desktop_with_overview(windows, workspaces, false)
    }

    #[test]
    fn a_switch_is_done_when_the_workspace_is_shown_on_its_output() {
        let (target, _) = workspace("DP-1:9", 4, false, "dwindle");
        let expectation = Expectation::WorkspaceShown {
            workspace: target.clone(),
        };
        let before = desktop_with(vec![], vec![target.clone()]);
        let mut shown = target.clone();
        shown.active = true;
        let after = desktop_with(vec![], vec![shown]);

        assert!(!expectation.met(&before));
        assert!(expectation.met(&after));
        assert_eq!(
            expectation.success(&after),
            "switched: DP-1:4 (id DP-1:9) is now shown on DP-1"
        );
        assert_eq!(
            expectation.no_effect(&before),
            "unchanged: DP-1:4 (id DP-1:9) is still not shown on DP-1 after 1 s"
        );
    }

    #[test]
    fn a_move_is_done_when_the_window_is_on_the_target_workspace() {
        let (target, _) = workspace("DP-1:9", 4, false, "dwindle");
        let expectation = Expectation::WindowOnWorkspace {
            window_id: "a".to_owned(),
            workspace: target,
        };

        let stayed = desktop_with(vec![window("DP-1:2", false, 800)], vec![]);
        let moved = desktop_with(vec![window("DP-1:9", false, 800)], vec![]);

        assert!(!expectation.met(&stayed));
        assert!(expectation.met(&moved));
        assert_eq!(
            expectation.success(&moved),
            "moved: window a (kitty, \"shell\") is now on DP-1:4 (id DP-1:9)"
        );
        assert_eq!(
            expectation.no_effect(&stayed),
            "unchanged: window a (kitty, \"shell\") is still on DP-1:2 after 1 s, not on DP-1:4 (id DP-1:9)"
        );
    }

    #[test]
    fn a_toggle_is_done_when_the_flag_flips() {
        let expectation = Expectation::WindowFlagFlipped {
            window_id: "a".to_owned(),
            flag: WindowFlag::Floating,
            was: false,
        };

        assert!(!expectation.met(&desktop_with(vec![window("DP-1:2", false, 800)], vec![])));
        assert!(expectation.met(&desktop_with(vec![window("DP-1:2", true, 800)], vec![])));
        assert_eq!(
            expectation.success(&desktop_with(vec![window("DP-1:2", true, 800)], vec![])),
            "toggled: window a (kitty, \"shell\") is now floating"
        );
        assert_eq!(
            expectation.no_effect(&desktop_with(vec![window("DP-1:2", false, 800)], vec![])),
            "unchanged: window a (kitty, \"shell\") is still not floating after 1 s"
        );
    }

    #[test]
    fn a_resize_is_done_when_the_size_changes() {
        let expectation = Expectation::WindowResized {
            window_id: "a".to_owned(),
            was: (800, 600),
        };

        assert!(!expectation.met(&desktop_with(vec![window("DP-1:2", false, 800)], vec![])));
        assert_eq!(
            expectation.success(&desktop_with(vec![window("DP-1:2", false, 900)], vec![])),
            "resized: window a (kitty, \"shell\") is now 900x600 (was 800x600)"
        );
        assert!(
            expectation
                .no_effect(&desktop_with(vec![window("DP-1:2", false, 800)], vec![]))
                .starts_with("unchanged: window a (kitty, \"shell\") is still 800x600 after 1 s")
        );
    }

    #[test]
    fn a_layout_is_set_when_the_workspace_reports_it_and_floating_means_stacking() {
        let with_layout =
            |layout: &str| desktop_with(vec![], vec![workspace("DP-1:2", 1, true, layout).0]);
        let expectation = Expectation::LayoutIs {
            workspace: workspace("DP-1:2", 1, true, "dwindle").0,
            layout: "floating".to_owned(),
        };

        assert!(!expectation.met(&with_layout("dwindle")));
        assert!(expectation.met(&with_layout("stacking")));
        assert!(expectation.met(&with_layout("floating")));
        assert_eq!(
            expectation.success(&with_layout("stacking")),
            "layout: DP-1:1 (id DP-1:2) now uses stacking"
        );
        assert_eq!(
            expectation.no_effect(&with_layout("dwindle")),
            "unchanged: DP-1:1 (id DP-1:2) still uses dwindle after 1 s, not stacking"
        );
    }

    #[test]
    fn a_state_that_already_holds_needs_nothing_sent_but_a_toggle_always_does() {
        let (shown, _) = workspace("DP-1:2", 1, true, "dwindle");
        let switch = Expectation::WorkspaceShown {
            workspace: shown.clone(),
        };
        let toggle = Expectation::OverviewOpen(false);
        let now = desktop_with(vec![], vec![shown]);

        assert_eq!(
            switch.already(&now).as_deref(),
            Some("nothing to do: DP-1:1 (id DP-1:2) is already shown on DP-1")
        );
        assert_eq!(toggle.already(&now), None);
    }

    #[test]
    fn closing_a_window_waits_longer_and_is_done_when_it_is_gone() {
        let expectation = Expectation::WindowGone {
            window_id: "a".to_owned(),
            windows_before: vec!["a".to_owned()],
        };

        assert_eq!(expectation.wait(), Duration::from_secs(3));
        assert!(!expectation.met(&desktop_with(vec![window("DP-1:2", false, 800)], vec![])));
        assert!(expectation.met(&desktop_with(vec![], vec![])));
    }

    #[test]
    fn the_overview_is_toggled_when_it_is_open_or_shut_as_asked() {
        let expectation = Expectation::OverviewOpen(true);
        let open = desktop_with_overview(vec![], vec![], true);

        assert!(!expectation.met(&desktop_with(vec![], vec![])));
        assert!(expectation.met(&open));
        assert_eq!(expectation.success(&open), "the overview is now open");
        assert_eq!(
            expectation.no_effect(&desktop_with(vec![], vec![])),
            "unchanged: the overview is still shut after 1 s"
        );
    }

    #[test]
    fn a_close_that_opens_a_dialog_says_the_app_is_asking() {
        let expectation = Expectation::WindowGone {
            window_id: "a".to_owned(),
            windows_before: vec!["a".to_owned(), "b".to_owned()],
        };
        let mut editor = window("DP-1:2", false, 800);
        editor["pid"] = json!(40);
        let other_kitty = json!({"id": "b", "app_id": "kitty", "title": "logs", "pid": 41});
        let dialog =
            json!({"id": "c", "app_id": "kitty", "title": "Close this window?", "pid": 40});

        assert_eq!(
            expectation
                .answered_instead(&desktop_with(
                    vec![editor.clone(), other_kitty.clone(), dialog],
                    vec![]
                ))
                .as_deref(),
            Some("still open: kitty is asking \"Close this window?\" (dialog window c)")
        );
        assert_eq!(
            expectation.answered_instead(&desktop_with(
                vec![editor.clone(), other_kitty.clone()],
                vec![]
            )),
            None
        );
        assert_eq!(
            expectation.no_effect(&desktop_with(vec![editor, other_kitty], vec![])),
            "unchanged: window a (kitty, \"shell\") is still open after 3 s"
        );
    }
}
