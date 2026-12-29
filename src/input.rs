use crate::aiming::{self, Aim, PointSpace};
use crate::desktop::Desktop;
use crate::handles::CaptureHandles;
use crate::input_gate::{Gate, LiveReadings, Reading, TakeReadings};
use crate::keyboard::{self, Chord, Typing};
use crate::screen::Area;
use crate::wayland_pointer::{
    self, Button, PointerMotion, ScrollDirection, WaylandPointer, WheelTurn,
};
use anyhow::Result as Fallible;
use std::sync::MutexGuard;
use std::time::Duration;

const PAUSE_BETWEEN_CLICKS: Duration = Duration::from_millis(100);
const PAUSE_AFTER_MOVING: Duration = Duration::from_millis(50);
const PAUSE_WHILE_PRESSED: Duration = Duration::from_millis(50);
const DEFAULT_SCROLL_NOTCHES: i32 = 3;

#[derive(Clone, Copy, Debug, Default)]
pub struct Place<'a> {
    pub window_id: Option<&'a str>,
    pub capture: Option<&'a str>,
}

pub enum Input<'a> {
    Move {
        place: Place<'a>,
        to: (i32, i32),
    },
    Click {
        button: Option<&'a str>,
        double: bool,
        place: Place<'a>,
        at: (Option<i32>, Option<i32>),
    },
    ClickFoundText {
        text: &'a str,
        found_in: &'a Area,
        at: (i64, i64),
    },
    Scroll {
        direction: Option<&'a str>,
        notches: Option<i32>,
        place: Place<'a>,
        at: (Option<i32>, Option<i32>),
    },
    Drag {
        button: Option<&'a str>,
        place: Place<'a>,
        from: (i32, i32),
        to: (i32, i32),
    },
    Type {
        text: &'a str,
        delay_ms: u32,
        window_id: Option<&'a str>,
    },
    Press {
        chord: &'a str,
        window_id: Option<&'a str>,
    },
}

pub trait Pointer {
    fn move_to(&self, motion: PointerMotion) -> Fallible<()>;
    fn button_down(&self, button: Button) -> Fallible<()>;
    fn button_up(&self, button: Button) -> Fallible<()>;
    fn turn_wheel(&self, turn: WheelTurn) -> Fallible<()>;
    fn pause(&self, duration: Duration);
}

pub trait Seat: TakeReadings {
    type HeldPointer<'a>: Pointer
    where
        Self: 'a;

    fn hold_pointer(&self) -> Fallible<Self::HeldPointer<'_>>;
    fn type_keys(&self, typing: &Typing) -> Fallible<()>;
    fn press_chord(&self, chord: &Chord) -> Fallible<()>;
}

pub struct LiveSeat;

impl TakeReadings for LiveSeat {
    fn on_arrival(&self) -> Reading {
        LiveReadings.on_arrival()
    }

    fn now(&self) -> Reading {
        LiveReadings.now()
    }
}

impl Pointer for MutexGuard<'static, WaylandPointer> {
    fn move_to(&self, motion: PointerMotion) -> Fallible<()> {
        WaylandPointer::move_to(self, motion)
    }

    fn button_down(&self, button: Button) -> Fallible<()> {
        WaylandPointer::button_down(self, button)
    }

    fn button_up(&self, button: Button) -> Fallible<()> {
        WaylandPointer::button_up(self, button)
    }

    fn turn_wheel(&self, turn: WheelTurn) -> Fallible<()> {
        WaylandPointer::turn_wheel(self, turn)
    }

    fn pause(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

impl Seat for LiveSeat {
    type HeldPointer<'a> = MutexGuard<'static, WaylandPointer>;

    fn hold_pointer(&self) -> Fallible<Self::HeldPointer<'_>> {
        wayland_pointer::hold_pointer()
    }

    fn type_keys(&self, typing: &Typing) -> Fallible<()> {
        keyboard::type_keys(typing)
    }

    fn press_chord(&self, chord: &Chord) -> Fallible<()> {
        keyboard::press_chord(chord)
    }
}

fn as_reason(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn chosen_button(name: Option<&str>) -> Result<Button, String> {
    name.map_or(Ok(Button::Left), |name| name.parse().map_err(as_reason))
}

fn chosen_wheel_turn(direction: Option<&str>, notches: Option<i32>) -> Result<WheelTurn, String> {
    let direction: ScrollDirection = direction.unwrap_or("down").parse().map_err(as_reason)?;
    WheelTurn::new(direction, notches.unwrap_or(DEFAULT_SCROLL_NOTCHES)).map_err(as_reason)
}

fn wheel_turn_text(turn: WheelTurn) -> String {
    let unit = if turn.notches == 1 {
        "notch"
    } else {
        "notches"
    };
    format!("scrolled {} {} {unit}", turn.direction.name(), turn.notches)
}

struct PointerInput<Held: Pointer> {
    pointer: Held,
    already_happened: Vec<String>,
}

impl<Held: Pointer> PointerInput<Held> {
    fn where_the_pointer_is<'a, S: Seat<HeldPointer<'a> = Held>>(
        seat: &'a S,
    ) -> Result<Self, String> {
        Ok(PointerInput {
            pointer: seat.hold_pointer().map_err(as_reason)?,
            already_happened: Vec::new(),
        })
    }

    fn at<'a, S: Seat<HeldPointer<'a> = Held>>(seat: &'a S, aimed: &Aim) -> Result<Self, String> {
        let (x, y) = aimed.point;
        let not_moved =
            |reason: String| format!("could not move the pointer to screen ({x}, {y}): {reason}");
        let motion = aimed.motion().map_err(not_moved)?;
        let mut input = Self::where_the_pointer_is(seat).map_err(not_moved)?;
        input.move_onto(aimed.point, motion).map_err(not_moved)?;
        Ok(input)
    }

    fn settled_at<'a, S: Seat<HeldPointer<'a> = Held>>(
        seat: &'a S,
        aimed: &Aim,
    ) -> Result<Self, String> {
        let input = Self::at(seat, aimed)?;
        input.pointer.pause(PAUSE_AFTER_MOVING);
        Ok(input)
    }

    fn settled_at_target<'a, S: Seat<HeldPointer<'a> = Held>>(
        seat: &'a S,
        target: Option<&Aim>,
    ) -> Result<Self, String> {
        match target {
            Some(aimed) => Self::settled_at(seat, aimed),
            None => Self::where_the_pointer_is(seat),
        }
    }

    fn move_onto(&mut self, (x, y): (i32, i32), motion: PointerMotion) -> Result<(), String> {
        self.pointer
            .move_to(motion)
            .map_err(|error| self.stopped_by(error))?;
        self.already_happened
            .push(format!("the pointer was moved to ({x}, {y})"));
        Ok(())
    }

    fn stopped_by(&self, error: anyhow::Error) -> String {
        if self.already_happened.is_empty() {
            return as_reason(error);
        }
        format!("{error:#}; {}", self.already_happened.join(" and "))
    }

    fn click_once(&mut self, button: Button) -> Result<(), String> {
        self.pointer
            .button_down(button)
            .map_err(|error| self.stopped_by(error))?;
        self.pointer.pause(PAUSE_WHILE_PRESSED);
        if let Err(error) = self.pointer.button_up(button) {
            self.already_happened.push(format!(
                "{} was pressed and may still be held down",
                button.name()
            ));
            return Err(self.stopped_by(error));
        }
        Ok(())
    }

    fn double_click(&mut self, button: Button) -> Result<(), String> {
        self.click_once(button)?;
        self.already_happened
            .push(format!("{} was clicked once", button.name()));
        self.pointer.pause(PAUSE_BETWEEN_CLICKS);
        self.click_once(button)
    }

    fn turn_wheel(&self, turn: WheelTurn) -> Result<(), String> {
        self.pointer
            .turn_wheel(turn)
            .map_err(|error| self.stopped_by(error))
    }

    fn drag(
        &mut self,
        button: Button,
        (from, start): ((i32, i32), PointerMotion),
        end: PointerMotion,
    ) -> Result<(), String> {
        self.move_onto(from, start)?;
        self.pointer.pause(PAUSE_AFTER_MOVING);
        self.pointer
            .button_down(button)
            .map_err(|error| self.stopped_by(error))?;
        self.pointer.pause(PAUSE_WHILE_PRESSED);
        let moved = self.pointer.move_to(end);
        if moved.is_ok() {
            self.pointer.pause(PAUSE_AFTER_MOVING);
        }
        let released = self.pointer.button_up(button);
        let button_state = match released {
            Ok(()) => "released again",
            Err(_) => "may still be held down",
        };
        self.already_happened
            .push(format!("{} was pressed and {button_state}", button.name()));
        moved.and(released).map_err(|error| self.stopped_by(error))
    }
}

struct Performance<'a, S: Seat> {
    seat: &'a S,
    gate: Gate<&'a S>,
    captures: &'a CaptureHandles,
}

pub fn perform(
    seat: &impl Seat,
    captures: &CaptureHandles,
    input: Input,
) -> Result<String, String> {
    let performance = Performance {
        seat,
        gate: Gate::taking(seat),
        captures,
    };
    match input {
        Input::Move { place, to } => performance.move_pointer(place, to),
        Input::Click {
            button,
            double,
            place,
            at,
        } => performance.click(button, double, place, at),
        Input::ClickFoundText { text, found_in, at } => {
            performance.click_found_text(text, found_in, at)
        }
        Input::Scroll {
            direction,
            notches,
            place,
            at,
        } => performance.scroll(direction, notches, place, at),
        Input::Drag {
            button,
            place,
            from,
            to,
        } => performance.drag(button, place, from, to),
        Input::Type {
            text,
            delay_ms,
            window_id,
        } => performance.type_text(text, delay_ms, window_id),
        Input::Press { chord, window_id } => performance.press(chord, window_id),
    }
}

impl<S: Seat> Performance<'_, S> {
    fn aim(&self, place: Place, (x, y): (i32, i32), desktop: &Desktop) -> Result<Aim, String> {
        let space = PointSpace::chosen(place.window_id, place.capture)?;
        aiming::aim(space, x, y, desktop, self.captures)
    }

    fn aim_if_given(
        &self,
        place: Place,
        point: (Option<i32>, Option<i32>),
        desktop: &Desktop,
    ) -> Result<Option<Aim>, String> {
        aiming::aim_if_given(
            place.window_id,
            place.capture,
            point,
            desktop,
            self.captures,
        )
    }

    fn move_pointer(&self, place: Place, to: (i32, i32)) -> Result<String, String> {
        self.gate.input("the pointer was not moved", |entry| {
            let aimed = self.aim(place, to, entry.desktop())?;
            PointerInput::at(self.seat, &aimed)?;
            Ok(aiming::describe_pointer_action(
                "moved the pointer",
                Some(&aimed),
            ))
        })
    }

    fn click(
        &self,
        button: Option<&str>,
        double: bool,
        place: Place,
        at: (Option<i32>, Option<i32>),
    ) -> Result<String, String> {
        let button = self.gate.noting_refusals(|| chosen_button(button))?;
        self.gate
            .input_reporting_focus("nothing was clicked", |entry| {
                let target = self.aim_if_given(place, at, entry.desktop())?;
                let mut pointer = PointerInput::settled_at_target(self.seat, target.as_ref())?;
                if double {
                    pointer.double_click(button)?;
                } else {
                    pointer.click_once(button)?;
                }
                Ok(aiming::describe_pointer_action(
                    &format!("clicked {}", button.name()),
                    target.as_ref(),
                ))
            })
    }

    fn click_found_text(
        &self,
        text: &str,
        found_in: &Area,
        at: (i64, i64),
    ) -> Result<String, String> {
        self.gate
            .input_on_text_already_found("nothing was clicked", |entry| {
                let aimed = aiming::aim_at_text_found_in(found_in, at, entry.desktop())?;
                PointerInput::settled_at(self.seat, &aimed)?.click_once(Button::Left)?;
                Ok(aiming::describe_pointer_action(
                    &format!("clicked {text:?}"),
                    Some(&aimed),
                ))
            })
    }

    fn scroll(
        &self,
        direction: Option<&str>,
        notches: Option<i32>,
        place: Place,
        at: (Option<i32>, Option<i32>),
    ) -> Result<String, String> {
        let turn = self
            .gate
            .noting_refusals(|| chosen_wheel_turn(direction, notches))?;
        self.gate.input("nothing was scrolled", |entry| {
            let target = self.aim_if_given(place, at, entry.desktop())?;
            PointerInput::settled_at_target(self.seat, target.as_ref())?.turn_wheel(turn)?;
            Ok(aiming::describe_pointer_action(
                &wheel_turn_text(turn),
                target.as_ref(),
            ))
        })
    }

    fn drag(
        &self,
        button: Option<&str>,
        place: Place,
        from: (i32, i32),
        to: (i32, i32),
    ) -> Result<String, String> {
        let button = self.gate.noting_refusals(|| chosen_button(button))?;
        self.gate
            .input_reporting_focus("nothing was dragged", |entry| {
                let from = self.aim(place, from, entry.desktop())?;
                let to = self.aim(place, to, entry.desktop())?;
                let not_dragged = |reason: String| {
                    format!(
                        "could not drag from screen ({}, {}) to ({}, {}): {reason}",
                        from.point.0, from.point.1, to.point.0, to.point.1
                    )
                };
                let start = from.motion().map_err(not_dragged)?;
                let end = to.motion().map_err(not_dragged)?;
                PointerInput::where_the_pointer_is(self.seat)
                    .and_then(|mut pointer| pointer.drag(button, (from.point, start), end))
                    .map_err(not_dragged)?;
                Ok(aiming::describe_drag(button.name(), &from, &to))
            })
    }

    fn type_text(
        &self,
        text: &str,
        delay_ms: u32,
        window_id: Option<&str>,
    ) -> Result<String, String> {
        let typing = self
            .gate
            .noting_refusals(|| Typing::of(text, delay_ms).map_err(as_reason))?;
        self.gate
            .input_reporting_focus("nothing was typed", |entry| {
                entry.require_keyboard_target(window_id)?;
                self.seat.type_keys(&typing).map_err(as_reason)?;
                Ok(format!("typed {} characters", text.chars().count()))
            })
    }

    fn press(&self, keys: &str, window_id: Option<&str>) -> Result<String, String> {
        let chord = self
            .gate
            .noting_refusals(|| keyboard::parse_chord(keys).map_err(as_reason))?;
        self.gate
            .input_reporting_focus("nothing was pressed", |entry| {
                entry.require_keyboard_target(window_id)?;
                self.seat.press_chord(&chord).map_err(as_reason)?;
                Ok(format!("pressed {keys}"))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, Place, Pointer, Seat, perform};
    use crate::desktop::Desktop;
    use crate::handles::{CaptureHandles, CapturedArea};
    use crate::input_gate::{Reading, TakeReadings};
    use crate::keyboard::{Chord, Typing};
    use crate::placement::Rect;
    use crate::screen::Area;
    use crate::seat::SessionLock;
    use crate::wayland_pointer::{Button, PointerMotion, WheelTurn};
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    struct RecordingSeat {
        readings: Vec<fn() -> Reading>,
        readings_taken: Cell<usize>,
        steps: RefCell<Vec<String>>,
        failing_step: Option<&'static str>,
        steps_before_failing: Cell<usize>,
    }

    impl RecordingSeat {
        fn reading_in_turn(readings: Vec<fn() -> Reading>) -> RecordingSeat {
            RecordingSeat {
                readings,
                readings_taken: Cell::new(0),
                steps: RefCell::default(),
                failing_step: None,
                steps_before_failing: Cell::new(0),
            }
        }

        fn unlocked() -> RecordingSeat {
            RecordingSeat::reading_in_turn(vec![editor_focused])
        }

        fn failing_at(step: &'static str) -> RecordingSeat {
            RecordingSeat {
                failing_step: Some(step),
                ..RecordingSeat::unlocked()
            }
        }

        fn failing_at_the_second(step: &'static str) -> RecordingSeat {
            RecordingSeat {
                steps_before_failing: Cell::new(1),
                ..RecordingSeat::failing_at(step)
            }
        }

        fn take_step(&self, step: String) -> anyhow::Result<()> {
            let fails = self
                .failing_step
                .is_some_and(|failing| step.starts_with(failing));
            if fails && self.steps_before_failing.get() == 0 {
                self.steps.borrow_mut().push(format!("{step} failed"));
                return Err(anyhow::anyhow!("Wayland went away"));
            }
            if fails {
                self.steps_before_failing
                    .set(self.steps_before_failing.get() - 1);
            }
            self.steps.borrow_mut().push(step);
            Ok(())
        }

        fn steps(&self) -> Vec<String> {
            self.steps.borrow().clone()
        }

        fn perform(&self, input: Input) -> Result<String, String> {
            perform(self, &CaptureHandles::default(), input)
        }
    }

    impl TakeReadings for RecordingSeat {
        fn on_arrival(&self) -> Reading {
            let turn = self.readings_taken.replace(self.readings_taken.get() + 1);
            self.readings[turn.min(self.readings.len() - 1)]()
        }

        fn now(&self) -> Reading {
            self.on_arrival()
        }
    }

    struct RecordingPointer<'a>(&'a RecordingSeat);

    impl Drop for RecordingPointer<'_> {
        fn drop(&mut self) {
            self.0.steps.borrow_mut().push("let go".to_owned());
        }
    }

    impl Pointer for RecordingPointer<'_> {
        fn move_to(&self, motion: PointerMotion) -> anyhow::Result<()> {
            self.0.take_step(format!("move {},{}", motion.x, motion.y))
        }

        fn button_down(&self, button: Button) -> anyhow::Result<()> {
            self.0.take_step(format!("down {}", button.name()))
        }

        fn button_up(&self, button: Button) -> anyhow::Result<()> {
            self.0.take_step(format!("up {}", button.name()))
        }

        fn turn_wheel(&self, turn: WheelTurn) -> anyhow::Result<()> {
            self.0
                .take_step(format!("wheel {} {}", turn.direction.name(), turn.notches))
        }

        fn pause(&self, duration: Duration) {
            self.0
                .steps
                .borrow_mut()
                .push(format!("pause {}", duration.as_millis()));
        }
    }

    impl Seat for RecordingSeat {
        type HeldPointer<'a> = RecordingPointer<'a>;

        fn hold_pointer(&self) -> anyhow::Result<RecordingPointer<'_>> {
            self.take_step("hold".to_owned())?;
            Ok(RecordingPointer(self))
        }

        fn type_keys(&self, typing: &Typing) -> anyhow::Result<()> {
            self.take_step(format!("type {} keys", typing.key_count()))
        }

        fn press_chord(&self, chord: &Chord) -> anyhow::Result<()> {
            self.take_step(format!("press {:?}+{:?}", chord.modifiers, chord.key))
        }
    }

    fn desktop(active_window: &str, overview_open: bool) -> Desktop {
        let window = |id: &str, app_id: &str, workspace: &str, visible: bool, x: i64| {
            json!({"id": id, "app_id": app_id, "title": format!("{id} title"),
                   "output": "DP-1", "workspace": workspace, "visible": visible,
                   "floating": false, "active": id == active_window,
                   "x": x, "y": 35, "w": 900, "h": 500})
        };
        Desktop::from_listings(&[
            (
                "windows",
                Value::Array(vec![
                    window("editor", "zed", "DP-1:1", true, 7),
                    window("chat", "teams", "DP-1:3", false, 7),
                ]),
            ),
            (
                "outputs",
                json!([{"name": "DP-1", "enabled": true, "position": {"x": 0, "y": 0},
                        "logical_size": {"width": 1920, "height": 1080}}]),
            ),
            (
                "workspaces",
                json!([{"id": "DP-1:1", "name": "1", "index": 1, "output": "DP-1",
                        "layout": "dwindle", "active": true, "focused": true}]),
            ),
            ("layers", json!([])),
            ("overview", json!({"open": overview_open})),
        ])
    }

    fn editor_focused() -> Reading {
        Reading::new(SessionLock::Unlocked, desktop("editor", false))
    }

    fn chat_focused() -> Reading {
        Reading::new(SessionLock::Unlocked, desktop("chat", false))
    }

    fn overview_open() -> Reading {
        Reading::new(SessionLock::Unlocked, desktop("editor", true))
    }

    fn locked() -> Reading {
        Reading::new(SessionLock::Locked, desktop("editor", false))
    }

    const IN_EDITOR: Place = Place {
        window_id: Some("editor"),
        capture: None,
    };
    const ON_SCREEN: Place = Place {
        window_id: None,
        capture: None,
    };
    const WHERE_THE_POINTER_IS: (Option<i32>, Option<i32>) = (None, None);
    const FOCUS_ON_EDITOR: &str = "Keyboard focus is now on window editor (zed: \"editor title\").";

    fn click_in_editor(button: Option<&'static str>, double: bool) -> Input<'static> {
        Input::Click {
            button,
            double,
            place: IN_EDITOR,
            at: (Some(10), Some(20)),
        }
    }

    fn drag_in_editor(button: Option<&'static str>) -> Input<'static> {
        Input::Drag {
            button,
            place: IN_EDITOR,
            from: (10, 20),
            to: (110, 20),
        }
    }

    #[test]
    fn a_move_goes_to_the_aimed_point_and_reports_no_focus() {
        let seat = RecordingSeat::unlocked();

        let moved = seat.perform(Input::Move {
            place: IN_EDITOR,
            to: (10, 20),
        });

        assert_eq!(seat.steps(), ["hold", "move 17,55", "let go"]);
        let moved = moved.unwrap();
        assert!(
            moved.starts_with("moved the pointer at screen (17, 55), over window editor"),
            "{moved}"
        );
        assert!(!moved.contains("Keyboard focus"), "{moved}");
    }

    #[test]
    fn a_click_moves_and_presses_without_letting_go_of_the_pointer_in_between() {
        let seat = RecordingSeat::unlocked();

        let clicked = seat.perform(click_in_editor(None, false)).unwrap();

        assert_eq!(
            seat.steps(),
            [
                "hold",
                "move 17,55",
                "pause 50",
                "down left",
                "pause 50",
                "up left",
                "let go"
            ]
        );
        assert!(
            clicked.starts_with("clicked left at screen (17, 55), over window editor"),
            "{clicked}"
        );
        assert!(clicked.ends_with(FOCUS_ON_EDITOR), "{clicked}");
    }

    #[test]
    fn a_double_click_pauses_between_two_whole_clicks() {
        let seat = RecordingSeat::unlocked();

        seat.perform(Input::Click {
            button: Some("right"),
            double: true,
            place: ON_SCREEN,
            at: WHERE_THE_POINTER_IS,
        })
        .unwrap();

        assert_eq!(
            seat.steps(),
            [
                "hold",
                "down right",
                "pause 50",
                "up right",
                "pause 100",
                "down right",
                "pause 50",
                "up right",
                "let go"
            ]
        );
    }

    #[test]
    fn a_double_click_somewhere_else_settles_once_before_the_first_press() {
        let seat = RecordingSeat::unlocked();

        seat.perform(click_in_editor(None, true)).unwrap();

        assert_eq!(
            seat.steps(),
            [
                "hold",
                "move 17,55",
                "pause 50",
                "down left",
                "pause 50",
                "up left",
                "pause 100",
                "down left",
                "pause 50",
                "up left",
                "let go"
            ]
        );
    }

    #[test]
    fn a_click_that_moves_focus_reports_where_focus_went() {
        let seat = RecordingSeat::reading_in_turn(vec![editor_focused, chat_focused]);

        let clicked = seat.perform(click_in_editor(None, false)).unwrap();

        assert!(
            clicked.ends_with("Keyboard focus is now on window chat (teams: \"chat title\")."),
            "{clicked}"
        );
    }

    #[test]
    fn a_click_where_the_pointer_is_does_not_move_it_and_notes_what_is_in_the_way() {
        let seat = RecordingSeat::reading_in_turn(vec![overview_open]);

        let clicked = seat
            .perform(Input::Click {
                button: None,
                double: false,
                place: ON_SCREEN,
                at: WHERE_THE_POINTER_IS,
            })
            .unwrap();

        assert_eq!(
            seat.steps(),
            ["hold", "down left", "pause 50", "up left", "let go"]
        );
        assert!(
            clicked.contains("In the way: the workspace overview is open"),
            "{clicked}"
        );
    }

    #[test]
    fn an_unknown_button_is_refused_before_anything_is_aimed_or_sent() {
        for input in [
            click_in_editor(Some("paddle"), false),
            drag_in_editor(Some("paddle")),
            Input::Click {
                button: Some("paddle"),
                double: false,
                place: Place {
                    window_id: Some("chat"),
                    capture: None,
                },
                at: (Some(1), Some(1)),
            },
        ] {
            let seat = RecordingSeat::unlocked();

            let refusal = seat.perform(input).unwrap_err();

            assert_eq!(
                refusal,
                "unknown button paddle; expected left, right, middle, side or forward"
            );
            assert_eq!(seat.steps(), Vec::<String>::new());
        }
    }

    #[test]
    fn a_bad_argument_is_reported_before_missing_focus() {
        for (input, reason) in [
            (
                Input::Press {
                    chord: "ctrl+nonsense",
                    window_id: Some("chat"),
                },
                "nonsense",
            ),
            (
                Input::Type {
                    text: "bell\u{7}",
                    delay_ms: 0,
                    window_id: Some("chat"),
                },
                "control character U+0007",
            ),
        ] {
            let seat = RecordingSeat::reading_in_turn(vec![overview_open]);

            let refusal = seat.perform(input).unwrap_err();

            assert!(refusal.contains(reason), "{refusal}");
            assert!(!refusal.contains("keyboard focus"), "{refusal}");
            assert!(refusal.contains("In the way: "), "{refusal}");
            assert_eq!(seat.steps(), Vec::<String>::new());
        }
    }

    #[test]
    fn a_click_that_fails_after_the_move_says_the_pointer_was_moved() {
        let seat = RecordingSeat::failing_at("down");

        let failure = seat.perform(click_in_editor(None, false)).unwrap_err();

        assert_eq!(
            failure,
            "Wayland went away; the pointer was moved to (17, 55)"
        );
    }

    #[test]
    fn a_click_whose_release_fails_says_the_button_may_still_be_held() {
        let seat = RecordingSeat::failing_at("up");

        let failure = seat.perform(click_in_editor(None, false)).unwrap_err();

        assert_eq!(
            failure,
            "Wayland went away; the pointer was moved to (17, 55) and left was pressed and may \
             still be held down"
        );
    }

    #[test]
    fn a_double_click_that_fails_halfway_says_it_clicked_once() {
        let seat = RecordingSeat::failing_at_the_second("down");

        let failure = seat.perform(click_in_editor(None, true)).unwrap_err();

        assert_eq!(
            failure,
            "Wayland went away; the pointer was moved to (17, 55) and left was clicked once"
        );
    }

    #[test]
    fn a_move_that_fails_names_the_point_and_claims_nothing_happened() {
        for step in ["hold", "move"] {
            let seat = RecordingSeat::failing_at(step);

            let failure = seat.perform(click_in_editor(None, false)).unwrap_err();

            assert_eq!(
                failure,
                "could not move the pointer to screen (17, 55): Wayland went away"
            );
            assert!(!seat.steps().contains(&"down left".to_owned()));
        }
    }

    #[test]
    fn a_scroll_turns_the_wheel_down_three_notches_by_default() {
        let seat = RecordingSeat::unlocked();

        let scrolled = seat
            .perform(Input::Scroll {
                direction: None,
                notches: None,
                place: IN_EDITOR,
                at: (Some(10), Some(20)),
            })
            .unwrap();

        assert_eq!(
            seat.steps(),
            ["hold", "move 17,55", "pause 50", "wheel down 3", "let go"]
        );
        assert!(
            scrolled.starts_with("scrolled down 3 notches at screen (17, 55)"),
            "{scrolled}"
        );
        assert!(!scrolled.contains("Keyboard focus"), "{scrolled}");
    }

    #[test]
    fn a_scroll_of_one_notch_is_singular_and_a_failed_one_says_the_pointer_was_moved() {
        let scroll_right_once = |at| Input::Scroll {
            direction: Some("right"),
            notches: Some(1),
            place: ON_SCREEN,
            at,
        };

        let seat = RecordingSeat::unlocked();
        let scrolled = seat
            .perform(scroll_right_once(WHERE_THE_POINTER_IS))
            .unwrap();
        let failure = RecordingSeat::failing_at("wheel")
            .perform(scroll_right_once((Some(5), Some(6))))
            .unwrap_err();

        assert_eq!(seat.steps(), ["hold", "wheel right 1", "let go"]);
        assert!(
            scrolled.starts_with("scrolled right 1 notch where the pointer is"),
            "{scrolled}"
        );
        assert_eq!(
            failure,
            "Wayland went away; the pointer was moved to (5, 6)"
        );
    }

    #[test]
    fn a_scroll_with_a_bad_direction_or_amount_sends_nothing() {
        for (direction, notches, reason) in [
            (Some("sideways"), None, "up, down, left or right"),
            (None, Some(0), "1 to 100"),
            (None, Some(-3), "1 to 100"),
            (None, Some(101), "1 to 100"),
        ] {
            let seat = RecordingSeat::unlocked();

            let refusal = seat
                .perform(Input::Scroll {
                    direction,
                    notches,
                    place: IN_EDITOR,
                    at: (Some(10), Some(20)),
                })
                .unwrap_err();

            assert!(refusal.contains(reason), "{refusal}");
            assert_eq!(seat.steps(), Vec::<String>::new());
        }
    }

    #[test]
    fn a_drag_presses_at_the_start_and_releases_at_the_end() {
        let seat = RecordingSeat::unlocked();

        let dragged = seat.perform(drag_in_editor(None)).unwrap();

        assert_eq!(
            seat.steps(),
            [
                "hold",
                "move 17,55",
                "pause 50",
                "down left",
                "pause 50",
                "move 117,55",
                "pause 50",
                "up left",
                "let go"
            ]
        );
        assert!(
            dragged.starts_with("dragged left from screen (17, 55), over window editor"),
            "{dragged}"
        );
        assert!(dragged.contains("to screen (117, 55)"), "{dragged}");
        assert!(dragged.ends_with(FOCUS_ON_EDITOR), "{dragged}");
    }

    #[test]
    fn a_drag_whose_second_move_fails_still_releases_the_button() {
        let seat = RecordingSeat::failing_at_the_second("move");

        let failure = seat.perform(drag_in_editor(None)).unwrap_err();

        assert_eq!(
            seat.steps(),
            [
                "hold",
                "move 17,55",
                "pause 50",
                "down left",
                "pause 50",
                "move 117,55 failed",
                "up left",
                "let go"
            ]
        );
        assert_eq!(
            failure,
            "could not drag from screen (17, 55) to (117, 55): Wayland went away; the pointer was \
             moved to (17, 55) and left was pressed and released again"
        );
    }

    #[test]
    fn a_drag_whose_release_fails_says_the_button_may_still_be_held() {
        let failure = RecordingSeat::failing_at("up")
            .perform(drag_in_editor(None))
            .unwrap_err();

        assert!(
            failure.ends_with("left was pressed and may still be held down"),
            "{failure}"
        );
    }

    #[test]
    fn a_point_in_a_window_that_is_not_shown_sends_nothing() {
        let in_chat = Place {
            window_id: Some("chat"),
            capture: None,
        };
        for input in [
            Input::Move {
                place: in_chat,
                to: (1, 1),
            },
            Input::Click {
                button: None,
                double: false,
                place: in_chat,
                at: (Some(1), Some(1)),
            },
            Input::Scroll {
                direction: None,
                notches: None,
                place: in_chat,
                at: (Some(1), Some(1)),
            },
            Input::Drag {
                button: None,
                place: in_chat,
                from: (1, 1),
                to: (2, 2),
            },
        ] {
            let seat = RecordingSeat::unlocked();

            let refusal = seat.perform(input).unwrap_err();

            assert!(refusal.contains("not on screen"), "{refusal}");
            assert_eq!(seat.steps(), Vec::<String>::new());
        }
    }

    #[test]
    fn a_click_in_a_capture_lands_on_the_screen_point_its_pixel_shows() {
        let desktop = desktop("editor", false);
        let mut captures = CaptureHandles::default();
        let handle = captures.remember(CapturedArea::taken(
            &Area::Window("editor".to_owned()),
            Rect {
                x: 7,
                y: 35,
                width: 900,
                height: 500,
            },
            (450, 250),
            desktop.windows().unwrap(),
            desktop.outputs().unwrap(),
        ));
        let seat = RecordingSeat::unlocked();

        perform(
            &seat,
            &captures,
            Input::Click {
                button: None,
                double: false,
                place: Place {
                    window_id: None,
                    capture: Some(&handle),
                },
                at: (Some(100), Some(50)),
            },
        )
        .unwrap();

        assert_eq!(seat.steps()[1], "move 208,136");
    }

    fn click_on_save(found_in: &Area) -> Input<'_> {
        Input::ClickFoundText {
            text: "Save",
            found_in,
            at: (40, 60),
        }
    }

    #[test]
    fn found_text_is_clicked_where_it_was_found_and_named() {
        let seat = RecordingSeat::unlocked();

        let clicked = seat
            .perform(click_on_save(&Area::Window("editor".to_owned())))
            .unwrap();

        assert_eq!(
            seat.steps(),
            [
                "hold",
                "move 40,60",
                "pause 50",
                "down left",
                "pause 50",
                "up left",
                "let go"
            ]
        );
        assert!(
            clicked.starts_with("clicked \"Save\" at screen (40, 60), over window editor"),
            "{clicked}"
        );
        assert!(clicked.ends_with(FOCUS_ON_EDITOR), "{clicked}");
    }

    #[test]
    fn found_text_is_not_clicked_when_the_session_locked_meanwhile() {
        let seat = RecordingSeat::reading_in_turn(vec![locked]);

        let refusal = seat.perform(click_on_save(&Area::WholeScreen)).unwrap_err();

        assert!(
            refusal.starts_with("the session locked while the screen was being read"),
            "{refusal}"
        );
        assert!(refusal.contains("nothing was clicked"), "{refusal}");
        assert_eq!(seat.steps(), Vec::<String>::new());
    }

    #[test]
    fn text_is_typed_into_the_focused_window_and_refused_for_another() {
        let type_hello_into = |window_id| Input::Type {
            text: "hello\r\n",
            delay_ms: 0,
            window_id,
        };
        let seat = RecordingSeat::unlocked();

        let typed = seat.perform(type_hello_into(Some("editor"))).unwrap();
        let refusal = seat.perform(type_hello_into(Some("chat"))).unwrap_err();

        assert_eq!(typed, format!("typed 7 characters. {FOCUS_ON_EDITOR}"));
        assert!(refusal.contains("so nothing was typed"), "{refusal}");
        assert_eq!(seat.steps(), ["type 6 keys"]);
    }

    #[test]
    fn a_chord_is_pressed_in_the_focused_window_and_refused_for_another() {
        let press_undo_in = |window_id| Input::Press {
            chord: "ctrl+z",
            window_id,
        };
        let seat = RecordingSeat::unlocked();

        let pressed = seat.perform(press_undo_in(None)).unwrap();
        let refusal = seat.perform(press_undo_in(Some("chat"))).unwrap_err();

        assert_eq!(pressed, format!("pressed ctrl+z. {FOCUS_ON_EDITOR}"));
        assert!(refusal.contains("so nothing was pressed"), "{refusal}");
        assert_eq!(seat.steps(), ["press [Control]+Letter('z')"]);
    }
}
