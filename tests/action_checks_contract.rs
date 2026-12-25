mod support;

use serde_json::{Value, json};
use std::collections::HashMap;
use support::{EventStream, FakeUmbriel, McpProcess, error_message};

fn window(workspace: &str, floating: bool) -> Value {
    json!({"id": "a", "app_id": "kitty", "title": "shell", "output": "DP-1", "workspace": workspace,
           "floating": floating, "fullscreen": false, "visible": true,
           "x": 0, "y": 0, "w": 800, "h": 600})
}

fn workspaces(shown: &str, layout: &str) -> Value {
    json!({"ok": [
        {"id": "DP-1:2", "name": "1", "index": 1, "output": "DP-1", "layout": layout,
         "active": shown == "DP-1:2", "focused": shown == "DP-1:2"},
        {"id": "DP-1:9", "name": "4", "index": 4, "output": "DP-1", "layout": layout,
         "active": shown == "DP-1:9", "focused": shown == "DP-1:9"}
    ]})
}

fn desktop() -> FakeUmbriel {
    let mut replies = HashMap::new();
    replies.insert(
        "windows".to_owned(),
        json!({"ok": [window("DP-1:2", false)]}),
    );
    replies.insert("workspaces".to_owned(), workspaces("DP-1:2", "dwindle"));
    replies.insert(
        "focused-window".to_owned(),
        json!({"ok": {"id": "a", "app_id": "kitty", "title": "shell"}}),
    );
    replies.insert("layers".to_owned(), json!({"ok": []}));
    FakeUmbriel::start(replies)
}

fn sent_actions(fake: &FakeUmbriel) -> Vec<String> {
    fake.requests()
        .into_iter()
        .filter(|request| request["cmd"] == "msg")
        .filter_map(|request| request["arg"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_move_that_takes_effect_reports_where_the_window_is_now() {
    let fake = desktop();
    fake.when_action(
        "window-move-to-workspace",
        vec![("windows", json!({"ok": [window("DP-1:9", false)]}))],
    );
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text("move_window_to_workspace", json!({"workspace": "4"}));

    assert_eq!(
        text,
        "moved: window a (kitty, \"shell\") is now on DP-1:4 (id DP-1:9)"
    );
}

#[test]
fn a_move_that_has_no_effect_is_an_error_saying_where_the_window_still_is() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let message =
        error_message(&server.call_tool("move_window_to_workspace", json!({"workspace": "4"})));

    assert!(
        message.contains("unchanged: window a (kitty, \"shell\") is still on DP-1:2 after 1 s"),
        "{message}"
    );
    assert_eq!(sent_actions(&fake), ["window-move-to-workspace:4/DP-1"]);
}

#[test]
fn a_move_is_checked_through_the_event_stream_when_it_is_live() {
    let fake = desktop();
    fake.set_event_stream(EventStream::Streaming);
    fake.when_action(
        "window-move-to-workspace",
        vec![("windows", json!({"ok": [window("DP-1:9", false)]}))],
    );
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, std::time::Duration::from_secs(3));

    let text = server.call_text("move_window_to_workspace", json!({"workspace": "4"}));

    assert!(text.starts_with("moved:"), "{text}");
}

#[test]
fn a_switch_reports_the_workspace_now_shown_or_that_it_stayed_hidden() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let message = error_message(&server.call_tool("switch_workspace", json!({"workspace": "4"})));
    assert!(
        message.contains("unchanged: DP-1:4 (id DP-1:9) is still not shown on DP-1"),
        "{message}"
    );

    fake.when_action(
        "workspace-switch",
        vec![("workspaces", workspaces("DP-1:9", "dwindle"))],
    );
    let text = server.call_text("switch_workspace", json!({"workspace": "4"}));
    assert_eq!(text, "switched: DP-1:4 (id DP-1:9) is now shown on DP-1");
}

#[test]
fn switching_to_the_workspace_already_shown_sends_nothing() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text("switch_workspace", json!({"workspace": "1"}));

    assert!(text.starts_with("nothing to do:"), "{text}");
    assert!(sent_actions(&fake).is_empty());
}

#[test]
fn a_floating_toggle_with_no_effect_is_an_error() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let message = error_message(&server.call_tool("toggle_floating", json!({})));

    assert!(
        message.contains("unchanged: window a (kitty, \"shell\") is still not floating"),
        "{message}"
    );
}

#[test]
fn a_floating_toggle_that_takes_effect_says_so() {
    let fake = desktop();
    fake.when_action(
        "window-toggle-floating",
        vec![("windows", json!({"ok": [window("DP-1:2", true)]}))],
    );
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text("toggle_floating", json!({}));

    assert_eq!(text, "toggled: window a (kitty, \"shell\") is now floating");
}

#[test]
fn a_layout_change_with_no_effect_names_the_layout_still_in_use() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let message =
        error_message(&server.call_tool("set_workspace_layout", json!({"mode": "master"})));

    assert!(
        message.contains("still uses dwindle after 1 s, not master"),
        "{message}"
    );
}

#[test]
fn moving_with_no_window_focused_is_refused_before_anything_is_sent() {
    let fake = desktop();
    fake.set_reply("focused-window", json!({"err": "no focused window"}));
    let mut server = McpProcess::start(&fake.path);

    let message =
        error_message(&server.call_tool("move_window_to_workspace", json!({"workspace": "4"})));

    assert!(message.contains("no window has focus"), "{message}");
    assert!(sent_actions(&fake).is_empty());
}

#[test]
fn a_raw_action_says_whether_anything_visible_changed() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let unchanged = server.call_text(
        "run_action",
        json!({"action": "workspace-toggle-show-desktop"}),
    );
    assert!(
        unchanged.contains("nothing visible changed in windows, workspaces or the overview"),
        "{unchanged}"
    );

    fake.when_action(
        "window-toggle-floating",
        vec![("windows", json!({"ok": [window("DP-1:2", true)]}))],
    );
    let changed = server.call_text("run_action", json!({"action": "window-toggle-floating"}));
    assert_eq!(
        changed,
        "toggled: window a (kitty, \"shell\") is now floating"
    );
}

#[test]
fn a_close_that_takes_effect_says_the_window_is_gone() {
    let fake = desktop();
    fake.when_action("window-close", vec![("windows", json!({"ok": []}))]);
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text("close_window", json!({}));

    assert_eq!(text, "closed: window a is gone");
}

#[test]
fn a_close_that_opens_a_dialog_names_the_question_and_the_dialog() {
    let fake = desktop();
    let mut asking = window("DP-1:2", false);
    asking["id"] = json!("dialog");
    asking["title"] = json!("Close this window?");
    fake.when_action(
        "window-close",
        vec![("windows", json!({"ok": [window("DP-1:2", false), asking]}))],
    );
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text("close_window", json!({}));

    assert_eq!(
        text,
        "still open: kitty is asking \"Close this window?\" (dialog window dialog)"
    );
}

#[test]
fn a_close_that_does_nothing_is_an_error_with_the_window_still_open() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let message = error_message(&server.call_tool("close_window", json!({})));

    assert_eq!(
        message,
        "unchanged: window a (kitty, \"shell\") is still open after 3 s"
    );
}

#[test]
fn a_raw_move_is_checked_like_the_dedicated_tool_in_either_syntax() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    for action in [
        "window-move-to-workspace 4 --output DP-1",
        "window-move-to-workspace:4/DP-1",
    ] {
        let message = error_message(&server.call_tool("run_action", json!({"action": action})));
        assert!(
            message.contains("unchanged: window a (kitty, \"shell\") is still on DP-1:2 after 1 s"),
            "{action}: {message}"
        );
    }

    fake.when_action(
        "window-move-to-workspace",
        vec![("windows", json!({"ok": [window("DP-1:9", false)]}))],
    );
    let text = server.call_text(
        "run_action",
        json!({"action": "window-move-to-workspace 4"}),
    );
    assert_eq!(
        text,
        "moved: window a (kitty, \"shell\") is now on DP-1:4 (id DP-1:9)"
    );
}

#[test]
fn a_raw_switch_to_the_shown_workspace_is_still_sent() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text("run_action", json!({"action": "workspace-switch 1"}));

    assert_eq!(text, "switched: DP-1:1 (id DP-1:2) is now shown on DP-1");
    assert_eq!(sent_actions(&fake), ["workspace-switch:1"]);
}

#[test]
fn an_action_is_checked_against_umbriel_itself_when_the_event_stream_has_gone_quiet() {
    let fake = desktop();
    fake.set_event_stream(EventStream::Streaming);
    fake.when_action_without_events(
        "window-move-to-workspace",
        vec![("windows", json!({"ok": [window("DP-1:9", false)]}))],
    );
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, std::time::Duration::from_secs(3));

    let text = server.call_text("move_window_to_workspace", json!({"workspace": "4"}));

    assert!(text.starts_with("moved:"), "{text}");
}

#[test]
fn a_raw_action_does_not_count_a_changed_window_title_as_an_effect() {
    let fake = desktop();
    let mut retitled = window("DP-1:2", false);
    retitled["title"] = json!("shell: 12:01");
    fake.when_action(
        "workspace-toggle-show-desktop",
        vec![("windows", json!({"ok": [retitled]}))],
    );
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text(
        "run_action",
        json!({"action": "workspace-toggle-show-desktop"}),
    );

    assert!(text.contains("nothing visible changed"), "{text}");
}

#[test]
fn a_raw_action_naming_a_workspace_that_does_not_exist_is_refused_before_sending() {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);

    let message = error_message(
        &server.call_tool("run_action", json!({"action": "workspace-switch nowhere"})),
    );

    assert!(
        message.contains("no workspace matches \"nowhere\""),
        "{message}"
    );
    assert!(sent_actions(&fake).is_empty());
}

#[test]
fn a_raw_action_whose_effect_lands_at_once_is_reported_as_a_change() {
    let fake = desktop();
    fake.when_action(
        "workspace-toggle-show-desktop",
        vec![("windows", json!({"ok": [window("DP-1:2", true)]}))],
    );
    let mut server = McpProcess::start(&fake.path);

    let text = server.call_text(
        "run_action",
        json!({"action": "workspace-toggle-show-desktop"}),
    );

    assert_eq!(text, "sent workspace-toggle-show-desktop: windows changed");
}
