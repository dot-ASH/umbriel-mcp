mod support;

use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use support::{FakeUmbriel, Focus, McpProcess, error_message, is_tool_error};

fn window(id: &str, x: i64) -> Value {
    json!({"id": id, "app_id": "kitty", "title": "shell", "output": "DP-1", "workspace": "DP-1:1",
           "floating": false, "fullscreen": false, "visible": true,
           "x": x, "y": 0, "w": 400, "h": 300})
}

fn two_windows(focus: Focus) -> FakeUmbriel {
    let replies = [
        ("windows", json!([window("a", 0), window("b", 400)])),
        (
            "workspaces",
            json!([{"id": "DP-1:1", "name": "1", "index": 1, "output": "DP-1",
                    "layout": "dwindle", "active": true, "focused": true}]),
        ),
        (
            "outputs",
            json!([{"name": "DP-1", "enabled": true, "x": 0, "y": 0, "width": 800,
                    "height": 600, "scale": 1.0, "focused": true}]),
        ),
        ("focused-window", json!({"id": "b"})),
        ("layers", json!([])),
    ];
    let replies: HashMap<String, Value> = replies
        .into_iter()
        .map(|(command, reply)| (command.to_owned(), json!({"ok": reply})))
        .collect();
    FakeUmbriel::start_with_focus(replies, focus)
}

fn commands_since(fake: &FakeUmbriel, already_seen: usize) -> Vec<String> {
    fake.requests()[already_seen..]
        .iter()
        .filter_map(|request| request["cmd"].as_str())
        .filter(|command| *command != "subscribe")
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_click_and_typing_sent_together_read_the_desktop_as_if_sent_one_after_the_other() {
    let fake = two_windows(Focus::Immediate);
    let mut server = McpProcess::start(&fake.path);
    let click = ("mouse_click", json!({"window_id": "a", "x": 10, "y": 10}));
    let typing = ("type_text", json!({"window_id": "a", "text": "hello"}));
    server.call_tool(click.0, click.1.clone());
    server.call_tool(typing.0, typing.1.clone());
    let one_after_the_other = commands_since(&fake, 0);

    for _ in 0..20 {
        let already_seen = fake.requests().len();
        server.send_tool_calls_together(&[click.clone(), typing.clone()]);
        assert_eq!(commands_since(&fake, already_seen), one_after_the_other);
    }
}

#[test]
fn typing_sent_together_with_a_focus_waits_until_the_window_has_focus() {
    let fake = two_windows(Focus::After(Duration::from_millis(400)));
    let mut server = McpProcess::start(&fake.path);

    let answers = server.send_tool_calls_together(&[
        ("focus_window", json!({"window_id": "a"})),
        ("type_text", json!({"window_id": "a", "text": "hello"})),
    ]);

    assert!(!is_tool_error(&answers[0]), "{}", answers[0]);
    let without_a_display = error_message(&answers[1]);
    assert!(
        !without_a_display.contains("does not have keyboard focus"),
        "{without_a_display}"
    );
}

fn extra_time_two_closes_take_over_one(windows: [&str; 2]) -> Duration {
    let fake = two_windows(Focus::Immediate);
    let mut server = McpProcess::start(&fake.path);
    let started_one = Instant::now();
    server.call_tool("close_window", json!({"window_id": "a"}));
    let one_close = started_one.elapsed();
    assert!(one_close > Duration::from_millis(500), "{one_close:?}");

    let started_both = Instant::now();
    server.send_tool_calls_together(
        &windows.map(|window_id| ("close_window", json!({"window_id": window_id}))),
    );
    started_both.elapsed().saturating_sub(one_close)
}

#[test]
fn calls_to_two_windows_overlap_and_calls_to_one_window_do_not() {
    let different = extra_time_two_closes_take_over_one(["a", "b"]);
    let same = extra_time_two_closes_take_over_one(["a", "a"]);

    assert!(different < Duration::from_millis(500), "{different:?}");
    assert!(same > Duration::from_millis(500), "{same:?}");
}

#[test]
fn a_call_cancelled_while_it_waits_its_turn_does_nothing() {
    let fake = two_windows(Focus::Immediate);
    let mut server = McpProcess::start(&fake.path);
    server.send_tool_call("close_window", json!({"window_id": "a"}));
    let killing = server.send_tool_call("kill_window", json!({"window_id": "a"}));
    server.notify("notifications/cancelled", json!({"requestId": killing}));

    server.call_tool("close_window", json!({"window_id": "a"}));

    let sent: Vec<Value> = fake
        .requests()
        .into_iter()
        .filter(|request| request["cmd"] == "msg")
        .collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent.iter()
            .all(|action| action["arg"].as_str().unwrap().starts_with("window-close")),
        "{sent:?}"
    );
}
