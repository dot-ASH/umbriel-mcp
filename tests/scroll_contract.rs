mod support;

use serde_json::json;
use std::collections::HashMap;
use support::{FakeUmbriel, McpProcess, error_message};

#[test]
fn an_unknown_scroll_direction_is_refused_with_the_choices() {
    let fake = FakeUmbriel::start(HashMap::new());
    let mut server = McpProcess::start(&fake.path);

    let response = server.call_tool("mouse_scroll", json!({"direction": "sideways"}));

    let message = error_message(&response);
    assert!(message.contains("up, down, left or right"), "{message}");
}

#[test]
fn a_scroll_outside_one_to_a_hundred_notches_is_refused() {
    let fake = FakeUmbriel::start(HashMap::new());
    let mut server = McpProcess::start(&fake.path);

    for amount in [0, -3, 101] {
        let response = server.call_tool(
            "mouse_scroll",
            json!({"direction": "down", "amount": amount}),
        );

        let message = error_message(&response);
        assert!(message.contains("1 to 100"), "amount {amount}: {message}");
    }
}

#[test]
fn horizontal_scrolling_gets_past_the_argument_checks() {
    let fake = FakeUmbriel::start(HashMap::new());
    let mut server = McpProcess::start(&fake.path);

    let response = server.call_tool("mouse_scroll", json!({"direction": "left", "amount": 2}));

    let message = error_message(&response);
    assert!(
        message.contains("Wayland") || message.contains("pointer"),
        "without a Wayland session the scroll must fail at the pointer, not at the arguments: {message}"
    );
    assert!(!message.contains("direction"), "{message}");
    assert!(!message.contains("1 to 100"), "{message}");
}
