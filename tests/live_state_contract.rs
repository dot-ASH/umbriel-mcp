mod support;

use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use support::{EventStream, FakeUmbriel, McpProcess, text_content};

const STREAM_SETTLES: Duration = Duration::from_secs(3);

fn window(id: &str, workspace: &str, x: i64) -> Value {
    json!({
        "id": id,
        "app_id": "kitty",
        "title": id,
        "workspace": workspace,
        "output": "DP-1",
        "x": x,
        "y": 0,
        "w": 800,
        "h": 600,
        "visible": true
    })
}

fn workspace(id: &str, focused: bool) -> Value {
    json!({"id": id, "name": id.rsplit(':').next().unwrap(), "output": "DP-1", "focused": focused})
}

fn compositor_with(windows: Value, workspaces: Value) -> FakeUmbriel {
    let mut replies = HashMap::new();
    replies.insert("windows".to_owned(), json!({ "ok": windows }));
    replies.insert("workspaces".to_owned(), json!({ "ok": workspaces }));
    replies.insert(
        "outputs".to_owned(),
        json!({"ok": [{"name": "DP-1", "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0}]}),
    );
    replies.insert("layers".to_owned(), json!({ "ok": [] }));
    FakeUmbriel::start(replies)
}

fn listed(server: &mut McpProcess, tool: &str) -> Value {
    let response = server.call_tool(tool, json!({}));
    assert!(
        !support::is_tool_error(&response),
        "{tool} failed: {response}"
    );
    serde_json::from_str(&text_content(&response)).expect("listing JSON")
}

fn window_ids(server: &mut McpProcess) -> Vec<String> {
    listed(server, "list_windows")
        .as_array()
        .expect("window list")
        .iter()
        .filter_map(|window| window["id"].as_str().map(str::to_owned))
        .collect()
}

fn eventually<T: std::fmt::Debug>(
    mut observe: impl FnMut() -> T,
    wanted: impl Fn(&T) -> bool,
) -> T {
    let deadline = Instant::now() + STREAM_SETTLES;
    loop {
        let seen = observe();
        if wanted(&seen) || Instant::now() >= deadline {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn listings_follow_windows_moving_opening_and_closing_on_the_event_stream() {
    let fake = compositor_with(json!([window("a", "DP-1:1", 0)]), json!([]));
    fake.set_event_stream(EventStream::Streaming);
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, STREAM_SETTLES);
    fake.set_reply("windows", json!({"ok": [window("stale", "DP-1:9", 0)]}));

    fake.publish("windows", json!([window("a", "DP-1:2", 400)]));
    let moved = eventually(
        || listed(&mut server, "list_windows"),
        |windows| windows[0]["workspace"] == "DP-1:2",
    );
    assert_eq!(moved[0]["id"], "a", "{moved}");
    assert_eq!(moved[0]["workspace"], "DP-1:2", "{moved}");

    fake.publish(
        "windows",
        json!([window("a", "DP-1:2", 400), window("b", "DP-1:2", 900)]),
    );
    let opened = eventually(|| window_ids(&mut server), |ids| ids.len() == 2);
    assert_eq!(opened, ["a", "b"]);

    fake.publish("windows", json!([window("b", "DP-1:2", 900)]));
    let closed = eventually(|| window_ids(&mut server), |ids| ids.len() == 1);
    assert_eq!(closed, ["b"]);
}

#[test]
fn workspace_listings_follow_a_switch_on_the_event_stream() {
    let fake = compositor_with(
        json!([]),
        json!([workspace("DP-1:1", true), workspace("DP-1:2", false)]),
    );
    fake.set_event_stream(EventStream::Streaming);
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, STREAM_SETTLES);

    fake.publish(
        "workspaces",
        json!([workspace("DP-1:1", false), workspace("DP-1:2", true)]),
    );

    let switched = eventually(
        || listed(&mut server, "list_workspaces"),
        |workspaces| workspaces[1]["focused"] == true,
    );
    assert_eq!(switched[0]["focused"], false, "{switched}");
    assert_eq!(switched[1]["focused"], true, "{switched}");
}

#[test]
fn a_lost_stream_is_reconnected_and_listings_keep_answering_meanwhile() {
    let fake = compositor_with(json!([window("a", "DP-1:1", 0)]), json!([]));
    fake.set_event_stream(EventStream::Streaming);
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, STREAM_SETTLES);

    fake.drop_subscribers();
    assert_eq!(window_ids(&mut server), ["a"]);
    fake.wait_for_subscribe_requests(2, STREAM_SETTLES);

    fake.publish("windows", json!([window("c", "DP-1:1", 0)]));
    let after_reconnect = eventually(|| window_ids(&mut server), |ids| ids == &["c"]);
    assert_eq!(after_reconnect, ["c"]);
}

#[test]
fn an_umbriel_without_an_event_stream_is_asked_directly_and_never_retried() {
    let fake = compositor_with(json!([window("a", "DP-1:1", 0)]), json!([]));
    fake.set_event_stream(EventStream::Refused);
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, STREAM_SETTLES);

    assert_eq!(window_ids(&mut server), ["a"]);
    fake.set_reply("windows", json!({"ok": [window("b", "DP-1:1", 0)]}));
    assert_eq!(window_ids(&mut server), ["b"]);

    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(fake.subscribe_requests(), 1);
}

#[test]
fn while_a_dropped_stream_comes_back_without_events_listings_ask_umbriel_directly() {
    let fake = compositor_with(json!([window("a", "DP-1:1", 0)]), json!([]));
    fake.set_event_stream(EventStream::Streaming);
    let mut server = McpProcess::start(&fake.path);
    fake.wait_for_subscribe_requests(1, STREAM_SETTLES);
    fake.set_event_stream(EventStream::Absent);

    fake.drop_subscribers();
    fake.wait_for_subscribe_requests(2, STREAM_SETTLES);
    fake.set_reply("windows", json!({"ok": [window("b", "DP-1:1", 0)]}));

    assert_eq!(window_ids(&mut server), ["b"]);
}
