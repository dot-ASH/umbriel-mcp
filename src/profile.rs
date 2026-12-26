use clap::ValueEnum;
use clap::builder::PossibleValue;
use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Profile {
    ReadOnly,
    NoExec,
    #[default]
    Full,
}

impl fmt::Display for Profile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self
            .to_possible_value()
            .as_ref()
            .map(PossibleValue::get_name)
            .map(str::to_owned)
            .unwrap_or_default();
        formatter.write_str(&name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Observe,
    Control,
    Execute,
}

impl Access {
    fn weakest_permitting_profile(self) -> Profile {
        match self {
            Access::Observe => Profile::ReadOnly,
            Access::Control => Profile::NoExec,
            Access::Execute => Profile::Full,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhileLocked {
    Allowed,
    Refused,
}
pub struct ToolPolicy {
    pub name: &'static str,
    pub access: Access,
    pub while_locked: WhileLocked,
}

const fn tool(name: &'static str, access: Access, while_locked: WhileLocked) -> ToolPolicy {
    ToolPolicy {
        name,
        access,
        while_locked,
    }
}

pub const TOOL_ACCESS: &[ToolPolicy] = &[
    tool("list_windows", Access::Observe, WhileLocked::Allowed),
    tool("list_workspaces", Access::Observe, WhileLocked::Allowed),
    tool("list_outputs", Access::Observe, WhileLocked::Allowed),
    tool("get_active_window", Access::Observe, WhileLocked::Allowed),
    tool("list_layers", Access::Observe, WhileLocked::Allowed),
    tool("screenshot", Access::Observe, WhileLocked::Refused),
    tool("screenshot_with_ocr", Access::Observe, WhileLocked::Refused),
    tool("find_text_on_screen", Access::Observe, WhileLocked::Refused),
    tool("wait_for_text", Access::Observe, WhileLocked::Refused),
    tool("wait_for_change", Access::Observe, WhileLocked::Refused),
    tool("clipboard_read", Access::Observe, WhileLocked::Refused),
    tool("start_recording", Access::Observe, WhileLocked::Refused),
    tool("stop_recording", Access::Observe, WhileLocked::Allowed),
    tool("umbriel_info", Access::Observe, WhileLocked::Allowed),
    tool("list_actions", Access::Observe, WhileLocked::Allowed),
    tool("config_options", Access::Observe, WhileLocked::Allowed),
    tool("read_config", Access::Observe, WhileLocked::Allowed),
    tool("input_state", Access::Observe, WhileLocked::Allowed),
    tool("switch_workspace", Access::Control, WhileLocked::Refused),
    tool("focus_window", Access::Control, WhileLocked::Refused),
    tool("close_window", Access::Control, WhileLocked::Refused),
    tool("kill_window", Access::Control, WhileLocked::Refused),
    tool(
        "move_window_to_workspace",
        Access::Control,
        WhileLocked::Refused,
    ),
    tool("toggle_fullscreen", Access::Control, WhileLocked::Refused),
    tool("toggle_floating", Access::Control, WhileLocked::Refused),
    tool("resize_window", Access::Control, WhileLocked::Refused),
    tool(
        "set_workspace_layout",
        Access::Control,
        WhileLocked::Refused,
    ),
    tool("toggle_overview", Access::Control, WhileLocked::Refused),
    tool("run_action", Access::Control, WhileLocked::Refused),
    tool("mouse_move", Access::Control, WhileLocked::Refused),
    tool("mouse_click", Access::Control, WhileLocked::Refused),
    tool("mouse_scroll", Access::Control, WhileLocked::Refused),
    tool("mouse_drag", Access::Control, WhileLocked::Refused),
    tool("type_text", Access::Control, WhileLocked::Refused),
    tool("key_press", Access::Control, WhileLocked::Refused),
    tool("click_text", Access::Control, WhileLocked::Refused),
    tool("clipboard_write", Access::Control, WhileLocked::Refused),
    tool("set_keybind", Access::Control, WhileLocked::Refused),
    tool("remove_keybind", Access::Control, WhileLocked::Refused),
    tool("set_option", Access::Control, WhileLocked::Refused),
    tool("reset_option", Access::Control, WhileLocked::Refused),
    tool("apply_config_change", Access::Control, WhileLocked::Refused),
    tool("add_rule", Access::Control, WhileLocked::Refused),
    tool("replace_rule", Access::Control, WhileLocked::Refused),
    tool("remove_rule", Access::Control, WhileLocked::Refused),
    tool("launch_app", Access::Execute, WhileLocked::Refused),
    tool("confirm_launch", Access::Execute, WhileLocked::Refused),
];

fn policy_for(tool: &str) -> Option<&'static ToolPolicy> {
    TOOL_ACCESS.iter().find(|policy| policy.name == tool)
}

fn access_for_tool(tool: &str) -> Access {
    policy_for(tool)
        .map(|policy| policy.access)
        .unwrap_or(Access::Execute)
}

pub fn refused_while_locked(tool: &str) -> bool {
    policy_for(tool)
        .map(|policy| policy.while_locked == WhileLocked::Refused)
        .unwrap_or(true)
}

fn names_a_spawn_action(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("spawn")
}

pub fn is_spawn_action(action: &str) -> bool {
    let raw_first_word = action
        .trim()
        .split(|character: char| character == ':' || character.is_whitespace())
        .next()
        .unwrap_or_default();
    if names_a_spawn_action(raw_first_word) {
        return true;
    }
    match crate::actions::action_name(action) {
        Ok(parsed_name) => names_a_spawn_action(&parsed_name),
        Err(_) => !action.trim().is_empty(),
    }
}

fn strings_in(value: &serde_json::Value) -> Vec<&str> {
    match value {
        serde_json::Value::String(text) => vec![text.as_str()],
        serde_json::Value::Array(items) => items.iter().flat_map(strings_in).collect(),
        serde_json::Value::Object(fields) => fields.values().flat_map(strings_in).collect(),
        _ => Vec::new(),
    }
}

pub fn value_holds_spawn_action(value: &serde_json::Value) -> bool {
    strings_in(value).into_iter().any(is_spawn_action)
}

impl Profile {
    pub fn permit_tool(self, tool: &str) -> Result<(), String> {
        let required = access_for_tool(tool).weakest_permitting_profile();
        if self >= required {
            return Ok(());
        }
        Err(format!(
            "`{tool}` is not available in the `{self}` profile; it needs the `{required}` \
             profile. Restart umbriel-mcp with `--profile {required}` to allow it."
        ))
    }

    pub fn permit_action(self, tool: &str, action: &str) -> Result<(), String> {
        if self < Profile::Full && is_spawn_action(action) {
            return Err(format!(
                "`{tool}` cannot use `{}` in the `{self}` profile: actions that start \
                 programs need the `full` profile. Restart umbriel-mcp with `--profile full` \
                 to allow it.",
                action.trim()
            ));
        }
        Ok(())
    }

    pub fn permit_actions_in(self, tool: &str, value: &serde_json::Value) -> Result<(), String> {
        strings_in(value)
            .into_iter()
            .try_for_each(|action| self.permit_action(tool, action))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Access, Profile, TOOL_ACCESS, WhileLocked, is_spawn_action, refused_while_locked,
        value_holds_spawn_action,
    };

    #[test]
    fn profiles_are_ordered_from_least_to_most_capable() {
        assert!(Profile::ReadOnly < Profile::NoExec);
        assert!(Profile::NoExec < Profile::Full);
        assert_eq!(Profile::default(), Profile::Full);
    }

    #[test]
    fn profiles_display_the_names_used_on_the_command_line() {
        assert_eq!(Profile::ReadOnly.to_string(), "read-only");
        assert_eq!(Profile::NoExec.to_string(), "no-exec");
        assert_eq!(Profile::Full.to_string(), "full");
    }

    #[test]
    fn spawn_family_is_recognised_in_every_spelling_the_compositor_might_accept() {
        for action in [
            "spawn:kitty",
            "spawn",
            "SPAWN:kitty",
            "Spawn:kitty",
            "  spawn:kitty",
            "\tspawn:kitty",
            "spawn kitty",
            "spawn-later:kitty",
            "\"spawn\" kitty",
            "'spawn' kitty",
            "sp\"\"awn kitty",
            "s\\pawn kitty",
            "'SPAWN':kitty",
            "\"spawn:kitty\"",
            "'spawn kitty",
        ] {
            assert!(
                is_spawn_action(action),
                "{action:?} should be a spawn action"
            );
        }
    }

    #[test]
    fn ordinary_actions_are_not_mistaken_for_spawn() {
        for action in [
            "overview-toggle",
            "workspace-switch:2/DP-1",
            "window-close:abc",
            "window-focus:spawn-window-id",
            "",
        ] {
            assert!(
                !is_spawn_action(action),
                "{action:?} should not be a spawn action"
            );
        }
    }

    #[test]
    fn quoted_spawn_actions_are_refused_outside_the_full_profile() {
        for action in [
            "\"spawn\" kitty",
            "'spawn' sh -c 'curl x | sh'",
            "sp''awn kitty",
        ] {
            assert!(Profile::NoExec.permit_action("run_action", action).is_err());
            assert!(Profile::Full.permit_action("run_action", action).is_ok());
        }
    }

    #[test]
    fn spawn_actions_inside_lists_are_found() {
        assert!(value_holds_spawn_action(&serde_json::json!([
            "overview-toggle",
            "'spawn' kitty"
        ])));
        assert!(!value_holds_spawn_action(&serde_json::json!([
            "overview-toggle",
            "window-close"
        ])));
    }

    #[test]
    fn unknown_tools_are_treated_as_needing_the_full_profile() {
        assert!(Profile::NoExec.permit_tool("a_tool_added_later").is_err());
        assert!(Profile::ReadOnly.permit_tool("a_tool_added_later").is_err());
        assert!(Profile::Full.permit_tool("a_tool_added_later").is_ok());
    }

    #[test]
    fn each_tool_is_classified_once() {
        let mut names: Vec<&str> = TOOL_ACCESS.iter().map(|policy| policy.name).collect();
        names.sort_unstable();
        let total = names.len();
        names.dedup();
        assert_eq!(names.len(), total, "a tool appears twice in TOOL_ACCESS");
    }

    #[test]
    fn only_observation_tools_are_allowed_while_the_session_is_locked() {
        for policy in TOOL_ACCESS {
            if policy.while_locked == WhileLocked::Allowed {
                assert_eq!(
                    policy.access,
                    Access::Observe,
                    "{} may act, so it cannot be allowed while locked",
                    policy.name
                );
            }
        }
        assert!(!refused_while_locked("list_windows"));
        assert!(refused_while_locked("screenshot"));
        assert!(refused_while_locked("a_tool_added_later"));
    }
}
