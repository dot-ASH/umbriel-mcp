use crate::desktop::Desktop;
use crate::screen::Area;
use crate::seat::{self, InputBlock, KeyboardHolder, SessionLock};
use rmcp::ErrorData;
use rmcp::model::{CallToolResult, ContentBlock};
use std::future::Future;

pub struct Reading {
    lock: SessionLock,
    desktop: Desktop,
    block: InputBlock,
}

impl Reading {
    pub fn new(lock: SessionLock, desktop: Desktop) -> Reading {
        let block = seat::input_block(
            lock,
            desktop.overview_open(),
            desktop.layers().unwrap_or_default(),
        );
        Reading {
            lock,
            desktop,
            block,
        }
    }

    pub fn now() -> Reading {
        Reading::new(seat::session_lock(), Desktop::fresh())
    }

    pub fn require_keyboard_focus(
        &self,
        window_id: &str,
        nothing_done: &str,
    ) -> Result<(), String> {
        let holder = self.keyboard_holder();
        if holder.window_id() == Some(window_id) {
            return Ok(());
        }
        Err(format!(
            "window {window_id} does not have keyboard focus ({}), so {nothing_done}. {}",
            holder.who_holds_it(),
            self.focus_advice(&holder)
        ))
    }

    fn require_keyboard_holder(&self, nothing_done: &str) -> Result<(), String> {
        let holder = self.keyboard_holder();
        if !matches!(holder, KeyboardHolder::Nobody) {
            return Ok(());
        }
        Err(format!(
            "no window or layer surface holds the keyboard, so {nothing_done}. {} \
             To act on one window, pass window_id when a window has focus, or call \
             focus_window first; input_state says what holds the keyboard now.",
            self.focus_advice(&holder)
        ))
    }

    fn focus_advice(&self, holder: &KeyboardHolder) -> String {
        match holder.why_nothing_else_can_take_it() {
            Some(reason) => format!("{}.", seat::capitalized(reason)),
            None => "Call focus_window first. If focus moved without you, the user may be using \
                     the desktop: ask them before taking over."
                .to_owned(),
        }
    }

    pub fn why_nothing_changed(&self, area: &Area) -> String {
        let watched = match area {
            Area::Window(id) => seat::Watched::Window {
                id,
                entry: self.desktop.window(id).ok().flatten(),
            },
            _ => seat::Watched::Area,
        };
        seat::why_nothing_changed(
            &self.block,
            watched,
            self.desktop.outputs().unwrap_or_default(),
        )
    }

    fn keyboard_holder(&self) -> KeyboardHolder {
        seat::keyboard_holder_on(&self.desktop, self.lock)
    }

    fn focus_report(&self) -> String {
        match self.keyboard_holder() {
            KeyboardHolder::Nobody => {
                "No window has keyboard focus now; the screen may be locked.".to_owned()
            }
            holder => format!("Keyboard focus is now on {}.", holder.describe()),
        }
    }
}

pub struct InputEntry<'a> {
    reading: &'a Reading,
    nothing_done: &'a str,
}

impl InputEntry<'_> {
    pub fn desktop(&self) -> &Desktop {
        &self.reading.desktop
    }

    pub fn require_keyboard_target(&self, window_id: Option<&str>) -> Result<(), String> {
        match window_id {
            Some(window_id) => self
                .reading
                .require_keyboard_focus(window_id, self.nothing_done),
            None => self.reading.require_keyboard_holder(self.nothing_done),
        }
    }
}

pub trait Noted {
    fn noted(self, block: &InputBlock) -> Self;
}

fn in_the_way(block: &InputBlock) -> Option<String> {
    (!block.notes.is_empty()).then(|| format!("In the way: {}.", block.notes.join("; ")))
}

impl Noted for String {
    fn noted(self, block: &InputBlock) -> String {
        match in_the_way(block) {
            Some(note) => format!("{self} {note}"),
            None => self,
        }
    }
}

impl Noted for CallToolResult {
    fn noted(mut self, block: &InputBlock) -> CallToolResult {
        let Some(note) = in_the_way(block) else {
            return self;
        };
        self.content.push(ContentBlock::text(note));
        if let Some(serde_json::Value::Object(facts)) = self.structured_content.as_mut() {
            facts.insert("blocked_by".to_owned(), serde_json::json!(block.notes));
        }
        self
    }
}

impl Noted for ErrorData {
    fn noted(self, block: &InputBlock) -> ErrorData {
        ErrorData {
            message: self.message.into_owned().noted(block).into(),
            ..self
        }
    }
}

pub enum Captured<T> {
    Taken(T),
    NothingTaken(T),
}

pub trait TakeReadings {
    fn on_arrival(&self) -> Reading;
    fn now(&self) -> Reading;
}

impl<Readings: TakeReadings> TakeReadings for &Readings {
    fn on_arrival(&self) -> Reading {
        (**self).on_arrival()
    }

    fn now(&self) -> Reading {
        (**self).now()
    }
}

pub struct LiveReadings;

impl TakeReadings for LiveReadings {
    fn on_arrival(&self) -> Reading {
        Reading::new(SessionLock::Unlocked, Desktop::fresh())
    }

    fn now(&self) -> Reading {
        Reading::now()
    }
}

pub struct Gate<Readings: TakeReadings> {
    readings: Readings,
}

impl Gate<LiveReadings> {
    pub fn live() -> Gate<LiveReadings> {
        Gate::taking(LiveReadings)
    }
}

fn noted_outcome<T: Noted, Refusal: Noted>(
    outcome: Result<T, Refusal>,
    block: &InputBlock,
) -> Result<T, Refusal> {
    outcome
        .map(|answer| answer.noted(block))
        .map_err(|refusal| refusal.noted(block))
}

fn noted_capture<T: Noted>(captured: Captured<T>, block: &InputBlock) -> T {
    match captured {
        Captured::Taken(result) => result.noted(block),
        Captured::NothingTaken(result) => result,
    }
}

impl<Readings: TakeReadings> Gate<Readings> {
    pub fn taking(readings: Readings) -> Gate<Readings> {
        Gate { readings }
    }

    pub fn noting_refusals<T, Refusal: Noted>(
        &self,
        attempt: impl FnOnce() -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        attempt().map_err(|refusal| refusal.noted(&self.readings.on_arrival().block))
    }

    pub fn input(
        &self,
        nothing_done: &str,
        act: impl FnOnce(&InputEntry) -> Result<String, String>,
    ) -> Result<String, String> {
        let reading = self.readings.on_arrival();
        let outcome = act(&InputEntry {
            reading: &reading,
            nothing_done,
        });
        noted_outcome(outcome, &reading.block)
    }

    fn act_and_report_focus(
        &self,
        reading: &Reading,
        nothing_done: &str,
        act: impl FnOnce(&InputEntry) -> Result<String, String>,
    ) -> Result<String, String> {
        let outcome = act(&InputEntry {
            reading,
            nothing_done,
        })
        .map(|done| format!("{done}. {}", self.readings.now().focus_report()));
        noted_outcome(outcome, &reading.block)
    }

    pub fn input_reporting_focus(
        &self,
        nothing_done: &str,
        act: impl FnOnce(&InputEntry) -> Result<String, String>,
    ) -> Result<String, String> {
        self.act_and_report_focus(&self.readings.on_arrival(), nothing_done, act)
    }

    pub fn input_on_text_already_found(
        &self,
        nothing_done: &str,
        act: impl FnOnce(&InputEntry) -> Result<String, String>,
    ) -> Result<String, String> {
        let reading = self.readings.now();
        if reading.block.locked {
            return Err(format!(
                "the session locked while the screen was being read, so {nothing_done}; ask the \
                 user to unlock it, then try again"
            ));
        }
        self.act_and_report_focus(&reading, nothing_done, act)
    }

    pub fn capture_now<T: Noted>(
        &self,
        capture: impl FnOnce() -> Result<Captured<T>, ErrorData>,
    ) -> Result<T, ErrorData> {
        let block = self.readings.on_arrival().block;
        Ok(noted_capture(capture()?, &block))
    }

    pub async fn capture<T: Noted>(
        &self,
        capture: impl Future<Output = Result<Captured<T>, ErrorData>>,
    ) -> Result<T, ErrorData> {
        let block = self.readings.on_arrival().block;
        Ok(noted_capture(capture.await?, &block))
    }

    pub async fn wait<Outcome, T: Noted>(
        &self,
        waiting: impl Future<Output = Result<Outcome, ErrorData>>,
        report: impl FnOnce(Outcome, &Reading) -> Result<T, ErrorData>,
    ) -> Result<T, ErrorData> {
        let outcome = waiting.await?;
        let reading_after_wait = self.readings.now();
        if reading_after_wait.block.locked {
            return Err(ErrorData::invalid_request(
                "the session locked during the wait, so the screen shows the lock screen and \
                 what was seen is not the desktop; ask the user to unlock it, then wait again",
                None,
            ));
        }
        Ok(report(outcome, &reading_after_wait)?.noted(&reading_after_wait.block))
    }
}

#[cfg(test)]
mod tests {
    use super::{Captured, Gate, Reading, TakeReadings};
    use crate::desktop::Desktop;
    use crate::screen::Area;
    use crate::seat::SessionLock;
    use rmcp::model::{CallToolResult, ContentBlock};
    use serde_json::{Value, json};
    use std::cell::Cell;

    fn desktop(layers: Value, overview_open: bool, active_window: &str) -> Desktop {
        Desktop::from_listings(&[
            (
                "windows",
                json!([
                    {"id": "editor", "app_id": "zed", "title": "main.rs",
                     "active": active_window == "editor"},
                    {"id": "chat", "app_id": "teams", "title": "Team", "minimized": true,
                     "active": active_window == "chat"}
                ]),
            ),
            ("layers", layers),
            ("overview", json!({"open": overview_open})),
        ])
    }

    fn launcher() -> Value {
        json!([{"namespace": "launcher", "output": "DP-1", "layer": "overlay",
                "keyboard_interactivity": "exclusive", "mapped": true}])
    }

    fn focused_launcher() -> Value {
        json!([{"namespace": "launcher", "output": "DP-1", "layer": "overlay",
                "keyboard_interactivity": "exclusive", "mapped": true, "focused": true}])
    }

    fn clear() -> Reading {
        Reading::new(SessionLock::Unlocked, desktop(json!([]), false, "editor"))
    }

    fn locked() -> Reading {
        Reading::new(SessionLock::Locked, desktop(json!([]), false, "editor"))
    }

    fn with_the_overview_open() -> Reading {
        Reading::new(SessionLock::Unlocked, desktop(json!([]), true, "editor"))
    }

    struct Scripted {
        taken: Cell<usize>,
        readings: Vec<fn() -> Reading>,
    }

    impl TakeReadings for Scripted {
        fn on_arrival(&self) -> Reading {
            let turn = self.taken.replace(self.taken.get() + 1);
            self.readings[turn.min(self.readings.len() - 1)]()
        }

        fn now(&self) -> Reading {
            self.on_arrival()
        }
    }

    fn gate_reading(reading: fn() -> Reading) -> Gate<Scripted> {
        gate_reading_in_turn(vec![reading])
    }

    fn gate_reading_in_turn(readings: Vec<fn() -> Reading>) -> Gate<Scripted> {
        Gate::taking(Scripted {
            taken: Cell::new(0),
            readings,
        })
    }

    const OVERVIEW_NOTE: &str = "In the way: the workspace overview is open, so the screen shows \
                                 it rather than the windows, and clicks and keys go to it.";

    #[test]
    fn input_results_and_input_errors_name_what_is_in_the_way() {
        let gate = gate_reading(with_the_overview_open);

        let done = gate.input("nothing was moved", |_| Ok("moved".to_owned()));
        let refused = gate.input("nothing was moved", |_| Err("no such window".to_owned()));

        assert_eq!(done, Ok(format!("moved {OVERVIEW_NOTE}")));
        assert_eq!(
            refused.unwrap_err(),
            format!("no such window {OVERVIEW_NOTE}")
        );
    }

    #[test]
    fn a_structured_capture_carries_the_notes_and_an_untaken_one_stays_as_it_was() {
        let gate = gate_reading(|| {
            Reading::new(SessionLock::Unlocked, desktop(launcher(), false, "editor"))
        });
        let structured = || {
            let mut result = CallToolResult::success(vec![ContentBlock::text("image")]);
            result.structured_content = Some(json!({}));
            result
        };

        let taken = gate
            .capture_now(|| Ok(Captured::Taken(structured())))
            .unwrap();
        let untaken = gate.capture_now(|| Ok(Captured::NothingTaken("pick a window".to_owned())));

        assert_eq!(taken.content.len(), 2);
        assert_eq!(
            taken.structured_content.unwrap()["blocked_by"],
            json!([
                "the layer surface \"launcher\" on DP-1 holds the keyboard exclusively, so \
                    keys go to it"
            ])
        );
        assert_eq!(untaken, Ok("pick a window".to_owned()));
    }

    #[test]
    fn a_named_window_must_hold_the_keyboard_and_typing_without_one_needs_a_holder() {
        let gate = gate_reading(clear);
        let typing_into = |window_id: Option<&str>| {
            gate.input("nothing was typed", |entry| {
                entry.require_keyboard_target(window_id)?;
                Ok("typed".to_owned())
            })
        };

        assert_eq!(typing_into(Some("editor")), Ok("typed".to_owned()));
        assert_eq!(typing_into(None), Ok("typed".to_owned()));
        let refusal = typing_into(Some("chat")).unwrap_err();
        assert!(
            refusal.starts_with(
                "window chat does not have keyboard focus (window editor (zed: \"main.rs\") has \
                 it), so nothing was typed. Call focus_window first."
            ),
            "{refusal}"
        );
    }

    #[test]
    fn typing_without_a_window_is_refused_when_nothing_holds_the_keyboard() {
        fn nobody() -> Reading {
            Reading::new(SessionLock::Unlocked, desktop(json!([]), false, ""))
        }
        let gate = gate_reading(nobody);

        let refusal = gate
            .input("nothing was typed", |entry| {
                entry.require_keyboard_target(None)?;
                Ok("typed".to_owned())
            })
            .unwrap_err();

        assert!(refusal.contains("nothing was typed"), "{refusal}");
        assert!(
            refusal.contains("usually means the screen is locked"),
            "{refusal}"
        );
        assert!(refusal.contains("pass window_id"), "{refusal}");
    }

    #[test]
    fn typing_without_a_window_goes_to_the_layer_holding_the_keyboard() {
        let gate = gate_reading(|| {
            Reading::new(
                SessionLock::Unlocked,
                desktop(focused_launcher(), false, "editor"),
            )
        });

        let typed = gate.input("nothing was typed", |entry| {
            entry.require_keyboard_target(None)?;
            Ok("typed".to_owned())
        });

        assert!(
            typed.as_deref().is_ok_and(|text| text.starts_with("typed")),
            "{typed:?}"
        );
    }

    #[test]
    fn the_focus_report_describes_the_desktop_read_after_the_input() {
        fn focus_on_chat_and_overview_open() -> Reading {
            Reading::new(SessionLock::Unlocked, desktop(json!([]), true, "chat"))
        }
        let gate = gate_reading_in_turn(vec![clear, focus_on_chat_and_overview_open]);

        let done = gate.input_reporting_focus("nothing was pressed", |_| Ok("pressed".to_owned()));

        assert_eq!(
            done,
            Ok("pressed. Keyboard focus is now on window chat (teams: \"Team\").".to_owned())
        );
    }

    #[tokio::test]
    async fn a_session_that_locks_during_a_wait_is_an_error_and_nothing_is_reported() {
        let gate = gate_reading_in_turn(vec![locked]);

        let outcome: Result<String, _> = gate
            .wait(async { Ok(()) }, |(), _| {
                panic!("a locked session must not be reported as a result")
            })
            .await;

        let message = outcome.unwrap_err().message;
        assert!(
            message.starts_with("the session locked during the wait"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn a_wait_reports_and_notes_the_desktop_read_after_waiting() {
        let gate = gate_reading_in_turn(vec![with_the_overview_open]);

        let report = gate
            .wait(async { Ok("seen") }, |outcome, after| {
                Ok(format!(
                    "{outcome}: {}",
                    after.why_nothing_changed(&Area::Window("chat".to_owned()))
                ))
            })
            .await;

        assert_eq!(
            report,
            Ok(format!(
                "seen: window chat (teams, \"Team\") is minimized, so it is not drawn \
                 {OVERVIEW_NOTE}"
            ))
        );
    }
}
