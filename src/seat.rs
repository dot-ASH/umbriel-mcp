use crate::desktop::{Desktop, LayerSurface, Output, Window};
use serde_json::{Value, json};
use std::process::{Command, Stdio};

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
    Unknown(String),
}

fn window_holder(window: &Window) -> Option<KeyboardHolder> {
    (!window.id.is_empty()).then(|| KeyboardHolder::Window {
        id: window.id.clone(),
        app_id: window.app_id.clone().unwrap_or_default(),
        title: window.title.clone().unwrap_or_default(),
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
            KeyboardHolder::Unknown(reason) => {
                format!("something umbriel-mcp could not tell, because {reason}")
            }
        }
    }

    pub fn who_holds_it(&self) -> String {
        match self {
            KeyboardHolder::Nobody => "no window has it".to_owned(),
            other => format!("{} has it", other.describe()),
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
            KeyboardHolder::Window { .. }
            | KeyboardHolder::Layer { .. }
            | KeyboardHolder::Unknown(_) => None,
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
            KeyboardHolder::Unknown(reason) => json!({"kind": "unknown", "reason": reason}),
        }
    }
}

pub fn keyboard_holder(
    lock: SessionLock,
    windows: &[Window],
    layers: &[LayerSurface],
    remembered_focus: impl FnOnce() -> Option<Window>,
) -> KeyboardHolder {
    if lock == SessionLock::Locked {
        return KeyboardHolder::LockScreen;
    }
    if let Some(layer) = layers.iter().find(|layer| layer.focused && layer.mapped) {
        return KeyboardHolder::Layer {
            namespace: layer.namespace.clone().unwrap_or_default(),
            output: layer.output.clone().unwrap_or_default(),
            exclusive: layer.takes_keyboard_exclusively,
        };
    }
    let umbriel_reports_activation = windows.iter().any(|window| window.active.is_some());
    let holder = if umbriel_reports_activation {
        windows
            .iter()
            .find(|window| window.active == Some(true))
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
    keyboard_holder_on(&Desktop::fresh(), session_lock())
}

pub fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().chain(characters).collect())
        .unwrap_or_default()
}

pub fn keyboard_holder_on(desktop: &Desktop, lock: SessionLock) -> KeyboardHolder {
    if lock == SessionLock::Locked {
        return KeyboardHolder::LockScreen;
    }
    match (desktop.windows(), desktop.layers()) {
        (Ok(windows), Ok(layers)) => keyboard_holder(lock, windows, layers, || {
            desktop.focused_window().ok().flatten()
        }),
        (Err(error), _) | (_, Err(error)) => KeyboardHolder::Unknown(format!("{error:#}")),
    }
}

fn exclusive_keyboard_layers(layers: &[LayerSurface]) -> Vec<&LayerSurface> {
    layers
        .iter()
        .filter(|layer| layer.takes_keyboard_exclusively && layer.mapped)
        .collect()
}

fn exclusive_keyboard_layer_facts(layers: &[LayerSurface]) -> Vec<Value> {
    exclusive_keyboard_layers(layers)
        .into_iter()
        .map(|layer| {
            json!({
                "namespace": layer.namespace.clone().unwrap_or_default(),
                "layer": layer.level.clone().unwrap_or_default(),
                "output": layer.output.clone().unwrap_or_default(),
            })
        })
        .collect()
}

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

pub fn input_block(
    lock: SessionLock,
    overview_open: Option<bool>,
    layers: &[LayerSurface],
) -> InputBlock {
    let mut notes = Vec::new();
    if overview_open == Some(true) {
        notes.push(
            "the workspace overview is open, so the screen shows it rather than the windows, and \
             clicks and keys go to it"
                .to_owned(),
        );
    }
    for layer in exclusive_keyboard_layers(layers) {
        let on_output = layer
            .output
            .as_deref()
            .filter(|output| !output.is_empty())
            .map(|output| format!(" on {output}"))
            .unwrap_or_default();
        notes.push(format!(
            "the layer surface \"{}\"{on_output} holds the keyboard exclusively, so keys go to it",
            layer.namespace.as_deref().unwrap_or_default()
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
        entry: Option<&'a Window>,
    },
}

pub fn why_nothing_changed(block: &InputBlock, watched: Watched, outputs: &[Output]) -> String {
    if block.locked {
        return "the session is locked, so the screen shows the lock screen".to_owned();
    }
    if let Watched::Window { id, entry } = watched {
        let Some(window) = entry else {
            return format!("window {id} has closed");
        };
        let name = window.describe();
        if window.minimized {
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

pub fn why_focus_did_not_move(holder: &KeyboardHolder, pointer_was_warped: bool) -> String {
    if let Some(reason) = holder.why_nothing_else_can_take_it() {
        return format!("{}.", capitalized(reason));
    }
    if !pointer_was_warped && focus_follows_mouse_in_user_config() == Some(true) {
        return "Focus follows the mouse on this desktop, so the window under the pointer takes \
                focus back as soon as the pointer moves; call focus_window with warp_cursor: \
                true to put the pointer on the window as well."
            .to_owned();
    }
    "A menu, dialog or panel may be holding focus.".to_owned()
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
    let desktop = Desktop::fresh();
    let holder = keyboard_holder_on(&desktop, lock);
    json!({
        "session_locked": lock.as_json(),
        "keyboard_focus": holder.as_json(),
        "exclusive_keyboard_layers":
            exclusive_keyboard_layer_facts(desktop.layers().unwrap_or_default()),
        "overview_open": desktop.overview_open(),
        "focus_follows_mouse": focus_follows_mouse_in_user_config(),
        "not_reported_by_umbriel": NOT_REPORTED_BY_UMBRIEL,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        KeyboardHolder, SessionLock, exclusive_keyboard_layer_facts, focus_follows_mouse,
        keyboard_holder, parse_locked_hint,
    };
    use crate::desktop::{Desktop, LayerSurface, Window};
    use serde_json::{Value, json};

    fn typed_windows(windows: &[Value]) -> Vec<Window> {
        Desktop::from_listings(&[("windows", json!(windows))])
            .windows()
            .unwrap()
            .to_vec()
    }

    fn typed_window(window: Value) -> Window {
        typed_windows(&[window]).remove(0)
    }

    fn typed_layers(layers: &[Value]) -> Vec<LayerSurface> {
        Desktop::from_listings(&[("layers", json!(layers))])
            .layers()
            .unwrap()
            .to_vec()
    }

    fn windows() -> Vec<Window> {
        typed_windows(&[
            json!({"id": "librewolf", "app_id": "librewolf", "title": "Penpot",
                   "active": false, "focused": true}),
            json!({"id": "rose", "app_id": "blue-rose", "title": "Blue Rose",
                   "active": true, "focused": false}),
        ])
    }

    #[test]
    fn the_window_umbriel_marks_active_holds_the_keyboard_not_the_remembered_one() {
        let holder = keyboard_holder(SessionLock::Unlocked, &windows(), &[], || {
            Some(typed_window(json!({"id": "librewolf"})))
        });
        assert_eq!(holder.window_id(), Some("rose"));
    }

    #[test]
    fn when_no_window_is_active_nobody_holds_the_keyboard_even_if_one_is_remembered() {
        let inactive = vec![json!({"id": "librewolf", "active": false, "focused": true})];
        let holder = keyboard_holder(SessionLock::Unknown, &typed_windows(&inactive), &[], || {
            Some(typed_window(json!({"id": "librewolf"})))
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
        let holder = keyboard_holder(
            SessionLock::Unlocked,
            &windows(),
            &typed_layers(&[launcher]),
            || None,
        );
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
        let holder = keyboard_holder(
            SessionLock::Unlocked,
            &windows(),
            &typed_layers(&[bar]),
            || None,
        );
        assert!(holder.describe().contains("bar"));
        assert!(holder.why_nothing_else_can_take_it().is_none());
    }

    #[test]
    fn an_umbriel_without_activation_fields_falls_back_to_its_focused_window() {
        let older = vec![json!({"id": "a"}), json!({"id": "b"})];
        let holder = keyboard_holder(SessionLock::Unknown, &typed_windows(&older), &[], || {
            Some(typed_window(json!({"id": "b", "app_id": "kitty"})))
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
        let listed = exclusive_keyboard_layer_facts(&typed_layers(&layers));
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

        let block = super::input_block(
            super::SessionLock::Unlocked,
            Some(true),
            &typed_layers(&layers),
        );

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
        let window = typed_window(
            json!({"id": "a", "app_id": "kitty", "title": "shell", "minimized": true}),
        );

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
        let minimized = typed_window(
            json!({"id": "a", "app_id": "kitty", "title": "shell", "minimized": true}),
        );
        let hidden =
            typed_window(json!({"id": "a", "app_id": "kitty", "title": "shell", "visible": false}));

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

        let block = super::input_block(
            super::SessionLock::Unlocked,
            Some(false),
            &typed_layers(&layers),
        );

        assert_eq!(
            block.notes,
            ["the layer surface \"menu\" holds the keyboard exclusively, so keys go to it"]
        );
    }

    #[test]
    fn when_umbriel_s_windows_cannot_be_read_the_keyboard_holder_is_unknown_not_nobody() {
        let unreadable = Desktop::from_listings(&[("windows", json!({"not": "a list"}))]);

        let holder = super::keyboard_holder_on(&unreadable, SessionLock::Unlocked);

        assert!(
            matches!(&holder, KeyboardHolder::Unknown(reason) if reason.contains("windows")),
            "{holder:?}"
        );
        assert_eq!(holder.window_id(), None);
        assert!(
            holder.describe().contains("could not tell"),
            "{}",
            holder.describe()
        );
        assert_eq!(
            super::keyboard_holder_on(&unreadable, SessionLock::Locked),
            KeyboardHolder::LockScreen
        );
    }
}
