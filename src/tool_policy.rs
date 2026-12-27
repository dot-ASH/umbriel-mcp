#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Observe,
    Control,
    Execute,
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
