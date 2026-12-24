use crate::workspaces::Workspace;
use serde_json::Value;
use std::time::Duration;

pub const ACTION_WAIT: Duration = Duration::from_secs(1);
pub const CLOSING_WAIT: Duration = Duration::from_secs(3);

const RECHECK_EVERY: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub windows: Vec<Value>,
    pub workspaces: Vec<Workspace>,
    pub overview_open: Option<bool>,
}

impl Seen {
    pub fn asked() -> Seen {
        Seen::read_with(crate::ipc::query)
    }

    fn followed() -> Seen {
        Seen::read_with(crate::ipc::listing)
    }

    fn read_with(source: impl Fn(&str) -> anyhow::Result<Value>) -> Seen {
        let listed = |command: &str| {
            source(command)
                .ok()
                .and_then(|listing| listing.as_array().cloned())
                .unwrap_or_default()
        };
        Seen {
            windows: listed("windows"),
            workspaces: crate::workspaces::from_listing(&listed("workspaces")),
            overview_open: crate::seat::overview_open(),
        }
    }

    pub fn window(&self, window_id: &str) -> Option<&Value> {
        self.windows
            .iter()
            .find(|window| window.get("id").and_then(Value::as_str) == Some(window_id))
    }

    pub fn window_ids(&self) -> Vec<String> {
        self.windows
            .iter()
            .filter_map(|window| window.get("id").and_then(Value::as_str))
            .map(str::to_owned)
            .collect()
    }

    pub fn flag(&self, window_id: &str, flag: &str) -> Option<bool> {
        self.window(window_id)?.get(flag)?.as_bool()
    }

    pub fn size(&self, window_id: &str) -> Option<(i64, i64)> {
        let window = self.window(window_id)?;
        Some((window.get("w")?.as_i64()?, window.get("h")?.as_i64()?))
    }

    fn workspace(&self, id: &str) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }

    pub fn focused_workspace(&self) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.focused)
    }
}

pub fn wait_until(longest: Duration, settled: impl Fn(&Seen) -> bool) -> (bool, Seen) {
    let deadline = std::time::Instant::now() + longest;
    loop {
        let seen = Seen::followed();
        if settled(&seen) {
            return (true, seen);
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return (false, seen);
        }
        crate::live_state::pause_until_changed(left.min(RECHECK_EVERY));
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
        flag: &'static str,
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

fn window_name(seen: &Seen, window_id: &str) -> String {
    seen.window(window_id)
        .map(crate::placement::describe_window)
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

    pub fn met(&self, seen: &Seen) -> bool {
        match self {
            Expectation::WorkspaceShown { workspace: target } => seen
                .workspace(&target.id)
                .is_some_and(|workspace| workspace.active),
            Expectation::WindowOnWorkspace {
                window_id,
                workspace: target,
            } => {
                seen.window(window_id)
                    .and_then(|window| window.get("workspace"))
                    .and_then(Value::as_str)
                    == Some(target.id.as_str())
            }
            Expectation::WindowFlagFlipped {
                window_id,
                flag: name,
                was,
            } => seen.flag(window_id, name).is_some_and(|now| now != *was),
            Expectation::WindowResized { window_id, was } => {
                seen.size(window_id).is_some_and(|now| now != *was)
            }
            Expectation::LayoutIs {
                workspace: target,
                layout,
            } => seen.workspace(&target.id).is_some_and(|workspace| {
                canonical_layout(&workspace.layout) == canonical_layout(layout)
            }),
            Expectation::OverviewOpen(wanted) => seen.overview_open == Some(*wanted),
            Expectation::WindowGone { window_id, .. } => seen.window(window_id).is_none(),
        }
    }

    pub fn success(&self, seen: &Seen) -> String {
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
                window_name(seen, window_id),
                workspace.describe()
            ),
            Expectation::WindowFlagFlipped {
                window_id,
                flag,
                was,
            } => format!(
                "toggled: {} is now {}",
                window_name(seen, window_id),
                flag_word(flag, !was)
            ),
            Expectation::WindowResized { window_id, was } => {
                let (width, height) = seen.size(window_id).unwrap_or(*was);
                format!(
                    "resized: {} is now {width}x{height} (was {}x{})",
                    window_name(seen, window_id),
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

    pub fn already(&self, seen: &Seen) -> Option<String> {
        if !self.met(seen) {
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
                window_name(seen, window_id),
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

    pub fn answered_instead(&self, seen: &Seen) -> Option<String> {
        let Expectation::WindowGone {
            window_id,
            windows_before,
        } = self
        else {
            return None;
        };
        let dialog = dialog_it_opened(seen, window_id, windows_before)?;
        Some(format!(
            "still open: {} is asking \"{}\" (dialog window {})",
            text(dialog, "app_id").unwrap_or("the app"),
            text(dialog, "title").unwrap_or_default(),
            text(dialog, "id").unwrap_or_default()
        ))
    }

    pub fn no_effect(&self, seen: &Seen) -> String {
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
            } => match seen
                .window(window_id)
                .and_then(|window| window.get("workspace"))
                .and_then(Value::as_str)
            {
                Some(now_on) => format!(
                    "unchanged: {} is still on {now_on} after {after}, not on {}",
                    window_name(seen, window_id),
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
                window_name(seen, window_id),
                flag_word(flag, *was)
            ),
            Expectation::WindowResized { window_id, was } => format!(
                "unchanged: {} is still {}x{} after {after}; it may be at its smallest or largest \
                 size, or its layout may not let that edge move",
                window_name(seen, window_id),
                was.0,
                was.1
            ),
            Expectation::LayoutIs { workspace, layout } => format!(
                "unchanged: {} still uses {} after {after}, not {}",
                workspace.describe(),
                seen.workspace(&workspace.id)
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
                window_name(seen, window_id)
            ),
        }
    }
}

fn text<'a>(entry: &'a Value, key: &str) -> Option<&'a str> {
    entry.get(key).and_then(Value::as_str)
}

fn dialog_it_opened<'a>(
    seen: &'a Seen,
    window_id: &str,
    windows_before: &[String],
) -> Option<&'a Value> {
    let closing = seen.window(window_id)?;
    let same_owner = |other: &Value| match (closing.get("pid"), other.get("pid")) {
        (Some(pid), Some(other_pid)) => pid == other_pid,
        _ => text(closing, "app_id").is_some() && text(closing, "app_id") == text(other, "app_id"),
    };
    seen.windows.iter().find(|other| {
        text(other, "id").is_some_and(|id| !windows_before.iter().any(|before| before == id))
            && same_owner(other)
    })
}

fn flag_word(flag: &str, set: bool) -> String {
    if set {
        flag.to_owned()
    } else {
        format!("not {flag}")
    }
}

#[cfg(test)]
mod tests {
    use super::{Expectation, Seen};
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
               "floating": floating, "fullscreen": false, "w": w, "h": 600})
    }

    fn seen(windows: Vec<Value>, workspaces: Vec<Workspace>) -> Seen {
        Seen {
            windows,
            workspaces,
            overview_open: Some(false),
        }
    }

    #[test]
    fn a_switch_is_done_when_the_workspace_is_shown_on_its_monitor() {
        let (target, _) = workspace("DP-1:9", 4, false, "dwindle");
        let expectation = Expectation::WorkspaceShown {
            workspace: target.clone(),
        };
        let before = seen(vec![], vec![target.clone()]);
        let mut shown = target.clone();
        shown.active = true;
        let after = seen(vec![], vec![shown]);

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

        let stayed = seen(vec![window("DP-1:2", false, 800)], vec![]);
        let moved = seen(vec![window("DP-1:9", false, 800)], vec![]);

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
            flag: "floating",
            was: false,
        };

        assert!(!expectation.met(&seen(vec![window("DP-1:2", false, 800)], vec![])));
        assert!(expectation.met(&seen(vec![window("DP-1:2", true, 800)], vec![])));
        assert_eq!(
            expectation.success(&seen(vec![window("DP-1:2", true, 800)], vec![])),
            "toggled: window a (kitty, \"shell\") is now floating"
        );
        assert_eq!(
            expectation.no_effect(&seen(vec![window("DP-1:2", false, 800)], vec![])),
            "unchanged: window a (kitty, \"shell\") is still not floating after 1 s"
        );
    }

    #[test]
    fn a_resize_is_done_when_the_size_changes() {
        let expectation = Expectation::WindowResized {
            window_id: "a".to_owned(),
            was: (800, 600),
        };

        assert!(!expectation.met(&seen(vec![window("DP-1:2", false, 800)], vec![])));
        assert_eq!(
            expectation.success(&seen(vec![window("DP-1:2", false, 900)], vec![])),
            "resized: window a (kitty, \"shell\") is now 900x600 (was 800x600)"
        );
        assert!(
            expectation
                .no_effect(&seen(vec![window("DP-1:2", false, 800)], vec![]))
                .starts_with("unchanged: window a (kitty, \"shell\") is still 800x600 after 1 s")
        );
    }

    #[test]
    fn a_layout_is_set_when_the_workspace_reports_it_and_floating_means_stacking() {
        let with_layout = |layout: &str| seen(vec![], vec![workspace("DP-1:2", 1, true, layout).0]);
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
        let now = seen(vec![], vec![shown]);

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
        assert!(!expectation.met(&seen(vec![window("DP-1:2", false, 800)], vec![])));
        assert!(expectation.met(&seen(vec![], vec![])));
    }

    #[test]
    fn the_overview_is_toggled_when_it_is_open_or_shut_as_asked() {
        let expectation = Expectation::OverviewOpen(true);
        let mut open = seen(vec![], vec![]);
        open.overview_open = Some(true);

        assert!(!expectation.met(&seen(vec![], vec![])));
        assert!(expectation.met(&open));
        assert_eq!(expectation.success(&open), "the overview is now open");
        assert_eq!(
            expectation.no_effect(&seen(vec![], vec![])),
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
                .answered_instead(&seen(
                    vec![editor.clone(), other_kitty.clone(), dialog],
                    vec![]
                ))
                .as_deref(),
            Some("still open: kitty is asking \"Close this window?\" (dialog window c)")
        );
        assert_eq!(
            expectation.answered_instead(&seen(vec![editor.clone(), other_kitty.clone()], vec![])),
            None
        );
        assert_eq!(
            expectation.no_effect(&seen(vec![editor, other_kitty], vec![])),
            "unchanged: window a (kitty, \"shell\") is still open after 3 s"
        );
    }
}
