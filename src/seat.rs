use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionLock {
    Locked,
    Unlocked,
    Unknown,
}

impl SessionLock {
    fn as_json(self) -> Value {
        match self {
            SessionLock::Locked => json!(true),
            SessionLock::Unlocked => json!(false),
            SessionLock::Unknown => Value::Null,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyboardHolder {
    Window {
        id: String,
        app_id: String,
        title: String,
    },
    Layer {
        namespace: String,
        output: String,
        exclusive: bool,
    },
    LockScreen,
    Nobody,
}

fn text_field(entry: &Value, key: &str) -> String {
    entry
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn is_true(entry: &Value, key: &str) -> bool {
    entry.get(key).and_then(Value::as_bool) == Some(true)
}

fn window_holder(window: &Value) -> Option<KeyboardHolder> {
    let id = window.get("id")?.as_str()?.to_owned();
    Some(KeyboardHolder::Window {
        id,
        app_id: text_field(window, "app_id"),
        title: text_field(window, "title"),
    })
}

impl KeyboardHolder {
    pub fn window_id(&self) -> Option<&str> {
        match self {
            KeyboardHolder::Window { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            KeyboardHolder::Window { id, app_id, title } => {
                format!("window {id} ({app_id}: {title:?})")
            }
            KeyboardHolder::Layer {
                namespace, output, ..
            } => {
                format!("the layer surface \"{namespace}\" on {output}")
            }
            KeyboardHolder::LockScreen => "the lock screen".to_owned(),
            KeyboardHolder::Nobody => "nothing".to_owned(),
        }
    }

    pub fn why_nothing_else_can_take_it(&self) -> Option<&'static str> {
        match self {
            KeyboardHolder::LockScreen => Some(
                "the session is locked, so no window can take focus or receive input until the \
                 user unlocks it",
            ),
            KeyboardHolder::Layer {
                exclusive: true, ..
            } => Some(
                "a layer surface such as a launcher, menu or panel holds the keyboard \
                 exclusively; it has to close first",
            ),
            KeyboardHolder::Nobody => Some(
                "no window or layer surface holds the keyboard, which usually means the screen \
                 is locked",
            ),
            KeyboardHolder::Window { .. } | KeyboardHolder::Layer { .. } => None,
        }
    }

    fn as_json(&self) -> Value {
        match self {
            KeyboardHolder::Window { id, app_id, title } => {
                json!({"kind": "window", "id": id, "app_id": app_id, "title": title})
            }
            KeyboardHolder::Layer {
                namespace,
                output,
                exclusive,
            } => {
                json!({"kind": "layer", "namespace": namespace, "output": output,
                       "exclusive": exclusive})
            }
            KeyboardHolder::LockScreen => json!({"kind": "lock_screen"}),
            KeyboardHolder::Nobody => json!({"kind": "none"}),
        }
    }
}

pub fn keyboard_holder(
    lock: SessionLock,
    windows: &[Value],
    layers: &[Value],
    remembered_focus: impl FnOnce() -> Option<Value>,
) -> KeyboardHolder {
    if lock == SessionLock::Locked {
        return KeyboardHolder::LockScreen;
    }
    let focused_layer = layers
        .iter()
        .find(|layer| is_true(layer, "focused") && layer.get("mapped") != Some(&json!(false)));
    if let Some(layer) = focused_layer {
        return KeyboardHolder::Layer {
            namespace: text_field(layer, "namespace"),
            output: text_field(layer, "output"),
            exclusive: takes_keyboard_exclusively(layer),
        };
    }
    let umbriel_reports_activation = windows.iter().any(|window| window.get("active").is_some());
    let holder = if umbriel_reports_activation {
        windows
            .iter()
            .find(|window| is_true(window, "active"))
            .and_then(window_holder)
    } else {
        remembered_focus().as_ref().and_then(window_holder)
    };
    holder.unwrap_or(KeyboardHolder::Nobody)
}

fn parse_locked_hint(busctl_output: &str) -> SessionLock {
    match busctl_output.trim() {
        "b true" => SessionLock::Locked,
        "b false" => SessionLock::Unlocked,
        _ => SessionLock::Unknown,
    }
}

pub fn session_lock() -> SessionLock {
    let output = Command::new("busctl")
        .args([
            "--timeout=2",
            "get-property",
            "org.freedesktop.login1",
            "/org/freedesktop/login1/session/auto",
            "org.freedesktop.login1.Session",
            "LockedHint",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            parse_locked_hint(&String::from_utf8_lossy(&output.stdout))
        }
        _ => SessionLock::Unknown,
    }
}

pub fn keyboard_holder_now() -> KeyboardHolder {
    keyboard_holder_given(session_lock())
}

fn keyboard_holder_given(lock: SessionLock) -> KeyboardHolder {
    let windows = crate::ipc::windows().unwrap_or_default();
    let layers = crate::ipc::listed("layers");
    keyboard_holder(lock, &windows, &layers, || {
        crate::ipc::focused_window().ok()
    })
}

fn takes_keyboard_exclusively(layer: &Value) -> bool {
    layer.get("keyboard_interactivity").and_then(Value::as_str) == Some("exclusive")
}

fn exclusive_keyboard_layers(layers: &[Value]) -> Vec<Value> {
    layers
        .iter()
        .filter(|layer| {
            takes_keyboard_exclusively(layer) && layer.get("mapped") != Some(&json!(false))
        })
        .map(|layer| {
            json!({
                "namespace": text_field(layer, "namespace"),
                "layer": text_field(layer, "layer"),
                "output": text_field(layer, "output"),
            })
        })
        .collect()
}

const OVERVIEW_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputBlock {
    pub locked: bool,
    pub notes: Vec<String>,
}

impl InputBlock {
    pub fn refusal(&self, nothing_done: &str) -> Option<String> {
        self.locked.then(|| {
            format!(
                "the session is locked, so the screen shows the lock screen and input would go \
                 to it; {nothing_done}. Ask the user to unlock it."
            )
        })
    }
}

pub fn input_block(lock: SessionLock, overview_open: Option<bool>, layers: &[Value]) -> InputBlock {
    let mut notes = Vec::new();
    if overview_open == Some(true) {
        notes.push(
            "the workspace overview is open, so the screen shows it rather than the windows, and \
             clicks and keys go to it"
                .to_owned(),
        );
    }
    for layer in exclusive_keyboard_layers(layers) {
        let output = text_field(&layer, "output");
        let on_output = if output.is_empty() {
            String::new()
        } else {
            format!(" on {output}")
        };
        notes.push(format!(
            "the layer surface \"{}\"{on_output} holds the keyboard exclusively, so keys go to it",
            text_field(&layer, "namespace")
        ));
    }
    InputBlock {
        locked: lock == SessionLock::Locked,
        notes,
    }
}

pub enum Watched<'a> {
    Area,
    Window {
        id: &'a str,
        entry: Option<&'a Value>,
    },
}

pub fn why_nothing_changed(block: &InputBlock, watched: Watched, outputs: &[Value]) -> String {
    if block.locked {
        return "the session is locked, so the screen shows the lock screen".to_owned();
    }
    if let Watched::Window { id, entry } = watched {
        let Some(window) = entry else {
            return format!("window {id} has closed");
        };
        let name = crate::placement::describe_window(window);
        if window.get("minimized").and_then(Value::as_bool) == Some(true) {
            return format!("{name} is minimized, so it is not drawn");
        }
        if crate::placement::on_screen(window, outputs) == crate::placement::OnScreen::Hidden {
            return format!(
                "{name} is not shown (its workspace is hidden or it is a hidden tab), so it may \
                 not redraw"
            );
        }
    }
    if !block.notes.is_empty() {
        return block.notes.join("; ");
    }
    "nothing is in the way: the session is unlocked and nothing covers the screen, so the \
     content itself did not change"
        .to_owned()
}

pub fn input_block_now() -> InputBlock {
    input_block(
        session_lock(),
        overview_open(),
        &crate::ipc::listed("layers"),
    )
}

pub fn overview_is_open() -> bool {
    overview_open() == Some(true)
}

pub fn overview_open() -> Option<bool> {
    crate::live_state::cached_overview_open().or_else(overview_open_asked_once)
}

fn overview_open_asked_once() -> Option<bool> {
    let path = crate::ipc::socket_path().ok()?;
    let stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(OVERVIEW_REPLY_TIMEOUT)).ok()?;
    let mut outgoing = stream.try_clone().ok()?;
    writeln!(
        outgoing,
        "{}",
        json!({"cmd": "subscribe", "events": ["overview"]})
    )
    .ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    let event: Value = serde_json::from_str(&line).ok()?;
    if event.get("event").and_then(Value::as_str) != Some("overview") {
        return None;
    }
    event.get("data")?.get("open")?.as_bool()
}

fn focus_follows_mouse(config_text: &str) -> Option<bool> {
    let config: toml_edit::DocumentMut = config_text.parse().ok()?;
    let follows_mouse = config
        .get("input")
        .and_then(|input| input.get("focus"))
        .and_then(|focus| focus.get("follows_mouse"))
        .and_then(toml_edit::Item::as_bool);
    Some(follows_mouse.unwrap_or(false))
}

pub fn focus_follows_mouse_in_user_config() -> Option<bool> {
    let (_, config_text) = crate::config_edit::load_user_config().ok()?;
    focus_follows_mouse(&config_text)
}

pub const NOT_REPORTED_BY_UMBRIEL: &[&str] = &[
    "pointer and popup grabs, including a mouse button held down",
    "pointer lock or confinement",
    "keyboard shortcut inhibitors",
    "input capture sessions, which discard virtual pointer input",
    "drag and drop in progress",
    "which surface is under the pointer",
];

pub fn input_state() -> Value {
    let lock = session_lock();
    let layers = crate::ipc::listed("layers");
    let holder = keyboard_holder_given(lock);
    json!({
        "session_locked": lock.as_json(),
        "keyboard_focus": holder.as_json(),
        "exclusive_keyboard_layers": exclusive_keyboard_layers(&layers),
        "overview_open": overview_open(),
        "focus_follows_mouse": focus_follows_mouse_in_user_config(),
        "not_reported_by_umbriel": NOT_REPORTED_BY_UMBRIEL,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        KeyboardHolder, SessionLock, exclusive_keyboard_layers, focus_follows_mouse,
        keyboard_holder, parse_locked_hint,
    };
    use serde_json::json;

    fn windows() -> Vec<serde_json::Value> {
        vec![
            json!({"id": "librewolf", "app_id": "librewolf", "title": "Penpot",
                   "active": false, "focused": true}),
            json!({"id": "rose", "app_id": "blue-rose", "title": "Blue Rose",
                   "active": true, "focused": false}),
        ]
    }

    #[test]
    fn the_window_umbriel_marks_active_holds_the_keyboard_not_the_remembered_one() {
        let holder = keyboard_holder(SessionLock::Unlocked, &windows(), &[], || {
            Some(json!({"id": "librewolf"}))
        });
        assert_eq!(holder.window_id(), Some("rose"));
    }

    #[test]
    fn when_no_window_is_active_nobody_holds_the_keyboard_even_if_one_is_remembered() {
        let inactive = vec![json!({"id": "librewolf", "active": false, "focused": true})];
        let holder = keyboard_holder(SessionLock::Unknown, &inactive, &[], || {
            Some(json!({"id": "librewolf"}))
        });
        assert_eq!(holder, KeyboardHolder::Nobody);
        assert!(holder.why_nothing_else_can_take_it().is_some());
    }

    #[test]
    fn a_locked_session_gives_the_keyboard_to_the_lock_screen() {
        let holder = keyboard_holder(SessionLock::Locked, &windows(), &[], || None);
        assert_eq!(holder, KeyboardHolder::LockScreen);
        assert!(holder.describe().contains("lock screen"));
    }

    #[test]
    fn a_focused_layer_surface_holds_the_keyboard_before_any_window() {
        let launcher = json!({"namespace": "launcher", "output": "DP-1", "mapped": true,
                              "focused": true, "keyboard_interactivity": "exclusive"});
        let holder = keyboard_holder(SessionLock::Unlocked, &windows(), &[launcher], || None);
        assert_eq!(
            holder,
            KeyboardHolder::Layer {
                namespace: "launcher".to_owned(),
                output: "DP-1".to_owned(),
                exclusive: true
            }
        );
        assert!(holder.why_nothing_else_can_take_it().is_some());
    }

    #[test]
    fn a_layer_that_took_the_keyboard_on_demand_does_not_block_focusing_a_window() {
        let bar = json!({"namespace": "bar", "output": "DP-1", "mapped": true,
                         "focused": true, "keyboard_interactivity": "on_demand"});
        let holder = keyboard_holder(SessionLock::Unlocked, &windows(), &[bar], || None);
        assert!(holder.describe().contains("bar"));
        assert!(holder.why_nothing_else_can_take_it().is_none());
    }

    #[test]
    fn an_umbriel_without_activation_fields_falls_back_to_its_focused_window() {
        let older = vec![json!({"id": "a"}), json!({"id": "b"})];
        let holder = keyboard_holder(SessionLock::Unknown, &older, &[], || {
            Some(json!({"id": "b", "app_id": "kitty"}))
        });
        assert_eq!(holder.window_id(), Some("b"));
    }

    #[test]
    fn logind_lock_hints_are_read_from_busctl_output() {
        assert_eq!(parse_locked_hint("b true\n"), SessionLock::Locked);
        assert_eq!(parse_locked_hint("b false\n"), SessionLock::Unlocked);
        assert_eq!(parse_locked_hint(""), SessionLock::Unknown);
    }

    #[test]
    fn focus_follows_mouse_is_read_from_the_config_and_defaults_to_off() {
        assert_eq!(
            focus_follows_mouse("[input.focus]\nfollows_mouse = true\n"),
            Some(true)
        );
        assert_eq!(focus_follows_mouse("[layout]\ngap = 4\n"), Some(false));
        assert_eq!(focus_follows_mouse("not = [valid"), None);
    }

    #[test]
    fn only_mapped_exclusive_layers_are_listed_as_holding_the_keyboard_exclusively() {
        let layers = vec![
            json!({"namespace": "bar", "layer": "top", "output": "DP-1",
                   "keyboard_interactivity": "none", "mapped": true}),
            json!({"namespace": "session-menu", "layer": "overlay", "output": "DP-1",
                   "keyboard_interactivity": "exclusive", "mapped": true}),
            json!({"namespace": "closed-menu", "layer": "overlay", "output": "DP-1",
                   "keyboard_interactivity": "exclusive", "mapped": false}),
        ];
        let listed = exclusive_keyboard_layers(&layers);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["namespace"], "session-menu");
    }

    #[test]
    fn a_locked_session_blocks_and_explains_where_input_would_go() {
        let block = super::input_block(super::SessionLock::Locked, Some(false), &[]);

        assert!(block.locked);
        assert_eq!(
            block.refusal("nothing was typed").as_deref(),
            Some(
                "the session is locked, so the screen shows the lock screen and input would go \
                 to it; nothing was typed. Ask the user to unlock it."
            )
        );
    }

    #[test]
    fn an_open_overview_and_an_exclusive_layer_are_noted_but_not_refused() {
        let layers = [
            serde_json::json!({"namespace": "launcher", "output": "DP-1", "layer": "overlay",
                                         "keyboard_interactivity": "exclusive", "mapped": true}),
        ];

        let block = super::input_block(super::SessionLock::Unlocked, Some(true), &layers);

        assert!(!block.locked);
        assert_eq!(block.refusal("nothing was typed"), None);
        assert_eq!(
            block.notes,
            [
                "the workspace overview is open, so the screen shows it rather than the windows, and clicks and keys go to it",
                "the layer surface \"launcher\" on DP-1 holds the keyboard exclusively, so keys go to it"
            ]
        );
    }

    #[test]
    fn an_unlocked_desktop_with_nothing_in_the_way_is_clear() {
        assert_eq!(
            super::input_block(super::SessionLock::Unlocked, Some(false), &[]),
            super::InputBlock::default()
        );
    }

    #[test]
    fn a_quiet_wait_blames_the_lock_first() {
        let block = super::input_block(super::SessionLock::Locked, Some(false), &[]);
        let window = json!({"id": "a", "app_id": "kitty", "title": "shell", "minimized": true});

        assert_eq!(
            super::why_nothing_changed(
                &block,
                super::Watched::Window {
                    id: "a",
                    entry: Some(&window)
                },
                &[]
            ),
            "the session is locked, so the screen shows the lock screen"
        );
    }

    #[test]
    fn a_quiet_wait_on_a_window_says_if_it_is_minimized_hidden_or_gone() {
        let clear = super::InputBlock::default();
        let minimized = json!({"id": "a", "app_id": "kitty", "title": "shell", "minimized": true});
        let hidden = json!({"id": "a", "app_id": "kitty", "title": "shell", "visible": false});

        assert_eq!(
            super::why_nothing_changed(
                &clear,
                super::Watched::Window {
                    id: "a",
                    entry: Some(&minimized)
                },
                &[]
            ),
            "window a (kitty, \"shell\") is minimized, so it is not drawn"
        );
        assert_eq!(
            super::why_nothing_changed(
                &clear,
                super::Watched::Window {
                    id: "a",
                    entry: Some(&hidden)
                },
                &[]
            ),
            "window a (kitty, \"shell\") is not shown (its workspace is hidden or it is a hidden tab), so it may not redraw"
        );
        assert_eq!(
            super::why_nothing_changed(
                &clear,
                super::Watched::Window {
                    id: "a",
                    entry: None
                },
                &[]
            ),
            "window a has closed"
        );
    }

    #[test]
    fn a_quiet_wait_with_nothing_in_the_way_says_the_content_did_not_change() {
        let overview = super::input_block(super::SessionLock::Unlocked, Some(true), &[]);

        assert_eq!(
            super::why_nothing_changed(&super::InputBlock::default(), super::Watched::Area, &[]),
            "nothing is in the way: the session is unlocked and nothing covers the screen, so the content itself did not change"
        );
        assert!(
            super::why_nothing_changed(&overview, super::Watched::Area, &[])
                .starts_with("the workspace overview is open")
        );
    }

    #[test]
    fn a_layer_without_an_output_is_named_without_one() {
        let layers = [serde_json::json!({"namespace": "menu", "layer": "overlay",
                                         "keyboard_interactivity": "exclusive", "mapped": true})];

        let block = super::input_block(super::SessionLock::Unlocked, Some(false), &layers);

        assert_eq!(
            block.notes,
            ["the layer surface \"menu\" holds the keyboard exclusively, so keys go to it"]
        );
    }
}
