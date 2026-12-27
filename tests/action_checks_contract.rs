mod support;

use serde_json::{Value, json};
use std::collections::HashMap;
use support::{EventStream, FakeUmbriel, McpProcess, error_message, is_tool_error, text_content};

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

fn answer_and_action_name(tool: &str, arguments: Value) -> (String, Vec<String>) {
    let fake = desktop();
    let mut server = McpProcess::start(&fake.path);
    let response = server.call_tool(tool, arguments);
    let answer = if is_tool_error(&response) {
        error_message(&response)
    } else {
        text_content(&response)
    };
    let names = sent_actions(&fake)
        .iter()
        .map(|action| {
            action
                .split([':', ' '])
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    (answer, names)
}

#[test]
fn a_dedicated_tool_and_run_action_check_the_same_action_and_give_the_same_answer() {
    let pairs = [
        (
            "switch_workspace",
            json!({"workspace": "4"}),
            "workspace-switch 4",
        ),
        (
            "move_window_to_workspace",
            json!({"workspace": "4"}),
            "window-move-to-workspace 4",
        ),
        ("focus_window", json!({"window_id": "a"}), "window-focus a"),
        (
            "focus_window",
            json!({"window_id": "a", "warp_cursor": true}),
            "window-focus-warp a",
        ),
        ("toggle_floating", json!({}), "window-toggle-floating"),
        ("toggle_fullscreen", json!({}), "window-toggle-fullscreen"),
        (
            "resize_window",
            json!({"edge": "right", "delta": 0.1}),
            "window-modify-width-right 0.1",
        ),
        (
            "set_workspace_layout",
            json!({"mode": "master"}),
            "workspace-set-layout master",
        ),
        ("close_window", json!({}), "window-close"),
        ("kill_window", json!({}), "window-kill"),
    ];

    std::thread::scope(|scope| {
        for (tool, arguments, action) in pairs {
            scope.spawn(move || {
                let dedicated = answer_and_action_name(tool, arguments);
                let raw = answer_and_action_name("run_action", json!({"action": action}));
                assert_eq!(dedicated, raw, "{tool} and run_action {action}");
                assert_eq!(dedicated.1.len(), 1, "{tool} sent {:?}", dedicated.1);
            });
        }
    });
}

#[test]
fn toggle_overview_and_run_action_send_the_same_action() {
    let (_, dedicated) = answer_and_action_name("toggle_overview", json!({}));
    let (_, raw) = answer_and_action_name("run_action", json!({"action": "overview-toggle"}));

    assert_eq!(dedicated, ["overview-toggle"]);
    assert_eq!(raw, dedicated);
}
