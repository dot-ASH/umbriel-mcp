use anyhow::{Context, Result, anyhow};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1;
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointerMotion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Default)]
pub(crate) struct InputGlobals {
    pub(crate) seat: Option<wl_seat::WlSeat>,
    pointer_manager: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
    pub(crate) keyboard_manager:
        Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
}

pub fn input_protocol_support() -> Result<(bool, bool)> {
    let (_connection, _queue, globals) = discover_input_globals()?;
    Ok((
        globals.pointer_manager.is_some(),
        globals.keyboard_manager.is_some(),
    ))
}

pub(crate) fn discover_input_globals()
-> Result<(Connection, EventQueue<InputGlobals>, InputGlobals)> {
    let connection = Connection::connect_to_env()
        .context("cannot connect to Wayland; check WAYLAND_DISPLAY and XDG_RUNTIME_DIR")?;
    let mut queue = connection.new_event_queue();
    connection.display().get_registry(&queue.handle(), ());
    let mut globals = InputGlobals::default();
    queue
        .roundtrip(&mut globals)
        .context("could not discover Wayland input protocols")?;
    Ok((connection, queue, globals))
}

impl Dispatch<wl_registry::WlRegistry, ()> for InputGlobals {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_seat" if state.seat.is_none() => {
                state.seat = Some(registry.bind(name, version.min(7), queue, ()))
            }
            "zwlr_virtual_pointer_manager_v1" if state.pointer_manager.is_none() => {
                state.pointer_manager = Some(registry.bind(name, version.min(2), queue, ()))
            }
            "zwp_virtual_keyboard_manager_v1" if state.keyboard_manager.is_none() => {
                state.keyboard_manager = Some(registry.bind(name, version.min(1), queue, ()))
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for InputGlobals {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, ()> for InputGlobals {
    fn event(
        _: &mut Self,
        _: &zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        _: zwlr_virtual_pointer_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1, ()> for InputGlobals {
    fn event(
        _: &mut Self,
        _: &zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
        _: zwlr_virtual_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, ()> for InputGlobals {
    fn event(
        _: &mut Self,
        _: &zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        _: zwp_virtual_keyboard_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

pub struct WaylandPointer {
    connection: Connection,
    _queue: EventQueue<InputGlobals>,
    _globals: InputGlobals,
    pointer: zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    started_at: Instant,
}

impl WaylandPointer {
    fn connect() -> Result<Self> {
        let (connection, mut queue, mut globals) = discover_input_globals()?;
        let queue_handle = queue.handle();
        let seat = globals
            .seat
            .as_ref()
            .ok_or_else(|| anyhow!("Umbriel does not advertise the Wayland seat protocol"))?;
        let manager = globals.pointer_manager.as_ref().ok_or_else(|| {
            anyhow!(
                "Umbriel does not expose zwlr_virtual_pointer_manager_v1; check for a restricted Wayland session"
            )
        })?;
        let pointer = manager.create_virtual_pointer(Some(seat), &queue_handle, ());
        queue
            .roundtrip(&mut globals)
            .context("could not initialize Umbriel's virtual pointer")?;
        Ok(Self {
            connection,
            _queue: queue,
            _globals: globals,
            pointer,
            started_at: Instant::now(),
        })
    }

    fn time(&self) -> u32 {
        self.started_at.elapsed().as_millis().min(u32::MAX as u128) as u32
    }

    fn flush(&self, action: &str) -> Result<()> {
        self.connection
            .flush()
            .with_context(|| format!("could not send virtual pointer {action} to Wayland"))
    }

    pub fn move_to(&self, motion: PointerMotion) -> Result<()> {
        self.pointer
            .motion_absolute(self.time(), motion.x, motion.y, motion.width, motion.height);
        self.pointer.frame();
        self.flush("movement")
    }

    fn set_button(&self, button: Button, state: wl_pointer::ButtonState) -> Result<()> {
        self.pointer.button(self.time(), button.evdev_code(), state);
        self.pointer.frame();
        self.flush("button")
    }

    pub fn button_down(&self, button: Button) -> Result<()> {
        self.set_button(button, wl_pointer::ButtonState::Pressed)
    }

    pub fn button_up(&self, button: Button) -> Result<()> {
        self.set_button(button, wl_pointer::ButtonState::Released)
    }

    pub fn turn_wheel(&self, turn: WheelTurn) -> Result<()> {
        for request in turn.requests() {
            match request {
                WheelRequest::WheelSource => {
                    self.pointer.axis_source(wl_pointer::AxisSource::Wheel)
                }
                WheelRequest::Notches {
                    axis,
                    distance,
                    notches,
                } => self
                    .pointer
                    .axis_discrete(self.time(), axis, distance, notches),
                WheelRequest::Frame => self.pointer.frame(),
            }
        }
        self.flush("scroll")
    }
}

static WAYLAND_POINTER: OnceLock<Mutex<WaylandPointer>> = OnceLock::new();

fn wayland_pointer() -> Result<&'static Mutex<WaylandPointer>> {
    if let Some(pointer) = WAYLAND_POINTER.get() {
        return Ok(pointer);
    }
    let pointer = WaylandPointer::connect()?;
    let _ = WAYLAND_POINTER.set(Mutex::new(pointer));
    WAYLAND_POINTER
        .get()
        .ok_or_else(|| anyhow!("could not retain the Wayland virtual pointer"))
}

pub fn hold_pointer() -> Result<MutexGuard<'static, WaylandPointer>> {
    wayland_pointer()?
        .lock()
        .map_err(|_| anyhow!("Wayland pointer lock was poisoned"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Side,
    Forward,
}

impl Button {
    pub fn name(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
            Button::Side => "side",
            Button::Forward => "forward",
        }
    }

    fn evdev_code(self) -> u32 {
        match self {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
            Button::Side => 0x116,
            Button::Forward => 0x115,
        }
    }
}

impl std::str::FromStr for Button {
    type Err = anyhow::Error;

    fn from_str(name: &str) -> Result<Self> {
        match name {
            "left" => Ok(Button::Left),
            "right" => Ok(Button::Right),
            "middle" => Ok(Button::Middle),
            "side" => Ok(Button::Side),
            "forward" => Ok(Button::Forward),
            other => Err(anyhow!(
                "unknown button {other}; expected left, right, middle, side or forward"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

impl ScrollDirection {
    pub fn name(self) -> &'static str {
        match self {
            ScrollDirection::Up => "up",
            ScrollDirection::Down => "down",
            ScrollDirection::Left => "left",
            ScrollDirection::Right => "right",
        }
    }
}

impl std::str::FromStr for ScrollDirection {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        match text.trim().to_lowercase().as_str() {
            "up" => Ok(ScrollDirection::Up),
            "down" => Ok(ScrollDirection::Down),
            "left" => Ok(ScrollDirection::Left),
            "right" => Ok(ScrollDirection::Right),
            other => Err(anyhow!(
                "unknown direction {other}; expected up, down, left or right"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum WheelRequest {
    WheelSource,
    Notches {
        axis: wl_pointer::Axis,
        distance: f64,
        notches: i32,
    },
    Frame,
}

const WHEEL_NOTCH_DISTANCE: f64 = 15.0;
const MOST_NOTCHES: i32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WheelTurn {
    pub direction: ScrollDirection,
    pub notches: i32,
}

impl WheelTurn {
    pub fn new(direction: ScrollDirection, notches: i32) -> Result<Self> {
        if !(1..=MOST_NOTCHES).contains(&notches) {
            return Err(anyhow!(
                "amount must be 1 to {MOST_NOTCHES} wheel notches, not {notches}"
            ));
        }
        Ok(Self { direction, notches })
    }

    fn requests(self) -> Vec<WheelRequest> {
        wheel_requests(self.direction, self.notches)
    }
}

fn wheel_requests(direction: ScrollDirection, notches: i32) -> Vec<WheelRequest> {
    let (axis, signed_notches) = match direction {
        ScrollDirection::Down => (wl_pointer::Axis::VerticalScroll, notches),
        ScrollDirection::Up => (wl_pointer::Axis::VerticalScroll, -notches),
        ScrollDirection::Right => (wl_pointer::Axis::HorizontalScroll, notches),
        ScrollDirection::Left => (wl_pointer::Axis::HorizontalScroll, -notches),
    };
    vec![
        WheelRequest::WheelSource,
        WheelRequest::Notches {
            axis,
            distance: WHEEL_NOTCH_DISTANCE * f64::from(signed_notches),
            notches: signed_notches,
        },
        WheelRequest::Frame,
    ]
}

#[cfg(test)]
mod tests {
    use super::{ScrollDirection, WheelRequest, WheelTurn};
    use wayland_client::protocol::wl_pointer::Axis;

    fn turn(axis: Axis, notches: i32) -> Vec<WheelRequest> {
        vec![
            WheelRequest::WheelSource,
            WheelRequest::Notches {
                axis,
                distance: 15.0 * f64::from(notches),
                notches,
            },
            WheelRequest::Frame,
        ]
    }

    #[test]
    fn a_wheel_turn_is_a_wheel_source_then_notches_with_their_distance_then_a_frame() {
        assert_eq!(
            WheelTurn::new(ScrollDirection::Down, 3).unwrap().requests(),
            turn(Axis::VerticalScroll, 3)
        );
        assert_eq!(
            WheelTurn::new(ScrollDirection::Up, 2).unwrap().requests(),
            turn(Axis::VerticalScroll, -2)
        );
        assert_eq!(
            WheelTurn::new(ScrollDirection::Right, 1)
                .unwrap()
                .requests(),
            turn(Axis::HorizontalScroll, 1)
        );
        assert_eq!(
            WheelTurn::new(ScrollDirection::Left, 4).unwrap().requests(),
            turn(Axis::HorizontalScroll, -4)
        );
    }

    #[test]
    fn a_wheel_turn_needs_between_one_and_a_hundred_notches() {
        for refused in [0, -1, 101] {
            let message = WheelTurn::new(ScrollDirection::Down, refused)
                .unwrap_err()
                .to_string();
            assert!(message.contains("1 to 100"), "{message}");
        }
        assert!(WheelTurn::new(ScrollDirection::Down, 100).is_ok());
    }

    #[test]
    fn directions_are_read_from_their_names() {
        for (name, direction) in [
            ("up", ScrollDirection::Up),
            ("Down", ScrollDirection::Down),
            (" left ", ScrollDirection::Left),
            ("right", ScrollDirection::Right),
        ] {
            assert_eq!(name.parse::<ScrollDirection>().unwrap(), direction);
        }
        let message = "sideways"
            .parse::<ScrollDirection>()
            .unwrap_err()
            .to_string();
        assert!(message.contains("up, down, left or right"), "{message}");
    }
}
