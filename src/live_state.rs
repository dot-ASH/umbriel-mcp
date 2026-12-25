use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const PROBE_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
];
const RETRY_AFTER_FALLING_BACK: Duration = Duration::from_secs(30);
const STEADY_STREAM: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Family {
    Windows,
    Workspaces,
    Layers,
    Outputs,
    Overview,
}

const FOLLOWED: [Family; 5] = [
    Family::Windows,
    Family::Workspaces,
    Family::Layers,
    Family::Outputs,
    Family::Overview,
];

impl Family {
    fn event_name(self) -> &'static str {
        match self {
            Family::Windows => "windows",
            Family::Workspaces => "workspaces",
            Family::Layers => "layers",
            Family::Outputs => "outputs",
            Family::Overview => "overview",
        }
    }

    fn named(name: &str) -> Option<Family> {
        FOLLOWED
            .into_iter()
            .find(|family| family.event_name() == name)
    }

    fn answering_query(command: &str) -> Option<Family> {
        Family::named(command).filter(|family| *family != Family::Overview)
    }
}

#[derive(Debug, PartialEq)]
enum StreamLine {
    Update(Family, Value),
    OtherEvent,
    Refused(String),
    Unexpected(String),
}

fn read_stream_line(line: &str) -> StreamLine {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return StreamLine::Unexpected(line.trim().to_owned());
    };
    if let Some(refusal) = message.get("err") {
        let reason = refusal
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| refusal.to_string());
        return StreamLine::Refused(reason);
    }
    match (
        message.get("event").and_then(Value::as_str),
        message.get("data"),
    ) {
        (Some(name), Some(data)) => match Family::named(name) {
            Some(family) => StreamLine::Update(family, data.clone()),
            None => StreamLine::OtherEvent,
        },
        _ => StreamLine::Unexpected(line.trim().to_owned()),
    }
}

fn subscription_request(families: &[Family]) -> Value {
    json!({
        "cmd": "subscribe",
        "events": families.iter().map(|family| family.event_name()).collect::<Vec<_>>(),
    })
}

#[derive(Default)]
struct Known {
    families: HashMap<Family, Value>,
}

impl Known {
    fn is_complete(&self) -> bool {
        FOLLOWED
            .iter()
            .all(|family| self.families.contains_key(family))
    }
}

#[derive(Default)]
struct LiveState {
    known: Mutex<Known>,
    changed: Condvar,
}

impl LiveState {
    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn apply(&self, family: Family, data: Value) {
        self.known().families.insert(family, data);
        self.changed.notify_all();
    }

    fn is_live(&self) -> bool {
        self.known().is_complete()
    }

    fn wait_for_change(&self, longest: Duration) {
        let known = self.known();
        let _ = self.changed.wait_timeout(known, longest);
    }

    fn forget(&self) {
        self.known().families.clear();
    }

    fn current(&self, family: Family) -> Option<Value> {
        let known = self.known();
        if !known.is_complete() {
            return None;
        }
        known.families.get(&family).cloned()
    }
}

#[derive(Debug)]
enum StreamEnd {
    Unsupported,
    Lost { received_events: bool },
}

fn subscribed_stream(families: &[Family]) -> anyhow::Result<UnixStream> {
    let stream = crate::ipc::connect()?;
    let mut outgoing = stream.try_clone()?;
    writeln!(outgoing, "{}", subscription_request(families))?;
    Ok(stream)
}

fn follow_once(state: &LiveState) -> StreamEnd {
    let Ok(stream) = subscribed_stream(&FOLLOWED) else {
        return StreamEnd::Lost {
            received_events: false,
        };
    };
    let mut received_events = false;
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else {
            break;
        };
        match read_stream_line(&line) {
            StreamLine::Update(family, data) => {
                state.apply(family, data);
                received_events = true;
            }
            StreamLine::OtherEvent => {}
            StreamLine::Refused(_) | StreamLine::Unexpected(_) if !received_events => {
                return StreamEnd::Unsupported;
            }
            StreamLine::Refused(_) | StreamLine::Unexpected(_) => break,
        }
    }
    StreamEnd::Lost { received_events }
}

#[derive(Debug, PartialEq)]
enum Next {
    GiveUp,
    Retry {
        after: Duration,
        consecutive_failures: usize,
    },
}

fn next_after(
    end: &StreamEnd,
    lasted: Duration,
    ever_streamed: bool,
    consecutive_failures: usize,
) -> Next {
    if matches!(end, StreamEnd::Unsupported) && !ever_streamed {
        return Next::GiveUp;
    }
    let failures_so_far = if lasted >= STEADY_STREAM {
        0
    } else {
        consecutive_failures
    };
    Next::Retry {
        after: retry_delay(failures_so_far),
        consecutive_failures: failures_so_far.saturating_add(1),
    }
}

fn retry_delay(consecutive_failures: usize) -> Duration {
    RETRY_DELAYS
        .get(consecutive_failures)
        .copied()
        .unwrap_or(RETRY_AFTER_FALLING_BACK)
}

fn follow_forever(state: &LiveState) {
    let mut consecutive_failures = 0;
    let mut ever_streamed = false;
    loop {
        let started = Instant::now();
        let end = follow_once(state);
        state.forget();
        ever_streamed |= matches!(
            end,
            StreamEnd::Lost {
                received_events: true
            }
        );
        match next_after(&end, started.elapsed(), ever_streamed, consecutive_failures) {
            Next::GiveUp => return,
            Next::Retry {
                after,
                consecutive_failures: now_failing,
            } => {
                consecutive_failures = now_failing;
                std::thread::sleep(after);
            }
        }
    }
}

static LIVE: OnceLock<Arc<LiveState>> = OnceLock::new();

pub fn start() {
    LIVE.get_or_init(|| {
        let state = Arc::new(LiveState::default());
        let followed = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("umbriel-events".to_owned())
            .spawn(move || follow_forever(&followed));
        state
    });
}

pub fn cached_reply(command: &str) -> Option<Value> {
    let family = Family::answering_query(command)?;
    LIVE.get()?.current(family)
}

pub fn cached_overview_open() -> Option<bool> {
    LIVE.get()?
        .current(Family::Overview)?
        .get("open")?
        .as_bool()
}

pub fn overview_asked_once() -> Option<bool> {
    let stream = subscribed_stream(&[Family::Overview]).ok()?;
    stream.set_read_timeout(Some(PROBE_REPLY_TIMEOUT)).ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    match read_stream_line(&line) {
        StreamLine::Update(Family::Overview, data) => data.get("open")?.as_bool(),
        _ => None,
    }
}

pub fn pause_until_changed(longest: Duration) {
    match LIVE.get().filter(|state| state.is_live()) {
        Some(state) => state.wait_for_change(longest),
        None => std::thread::sleep(longest),
    }
}

pub fn probe() -> Result<(), String> {
    let stream = subscribed_stream(&FOLLOWED).map_err(|error| format!("{error:#}"))?;
    stream
        .set_read_timeout(Some(PROBE_REPLY_TIMEOUT))
        .map_err(|error| error.to_string())?;

    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|error| format!("no reply to the subscription ({error})"))?;
    match read_stream_line(&line) {
        StreamLine::Update(..) | StreamLine::OtherEvent => Ok(()),
        StreamLine::Refused(reason) => Err(format!("Umbriel refused it: {reason}")),
        StreamLine::Unexpected(reply) if reply.is_empty() => {
            Err("Umbriel closed the connection without answering".to_owned())
        }
        StreamLine::Unexpected(reply) => Err(format!("Umbriel answered {reply}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Family, LiveState, Next, RETRY_AFTER_FALLING_BACK, StreamEnd, StreamLine, next_after,
        read_stream_line, retry_delay, subscription_request,
    };
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn the_subscription_asks_for_the_families_tools_read() {
        assert_eq!(
            subscription_request(&super::FOLLOWED),
            json!({"cmd": "subscribe", "events": ["windows", "workspaces", "layers", "outputs", "overview"]})
        );
    }

    #[test]
    fn event_lines_become_updates_of_their_family() {
        assert_eq!(
            read_stream_line(r#"{"event":"windows","data":[{"id":"a"}]}"#),
            StreamLine::Update(Family::Windows, json!([{"id": "a"}]))
        );
        assert_eq!(
            read_stream_line(r#"{"event":"overview","data":{"open":true}}"#),
            StreamLine::Update(Family::Overview, json!({"open": true}))
        );
    }

    #[test]
    fn events_of_other_families_are_ignored() {
        assert_eq!(
            read_stream_line(r#"{"event":"theme","data":{}}"#),
            StreamLine::OtherEvent
        );
    }

    #[test]
    fn a_refusal_or_a_plain_reply_is_not_an_event() {
        assert_eq!(
            read_stream_line(r#"{"err":"unknown command: subscribe"}"#),
            StreamLine::Refused("unknown command: subscribe".to_owned())
        );
        assert_eq!(
            read_stream_line(r#"{"ok":[]}"#),
            StreamLine::Unexpected(r#"{"ok":[]}"#.to_owned())
        );
        assert_eq!(
            read_stream_line("not json"),
            StreamLine::Unexpected("not json".to_owned())
        );
    }

    #[test]
    fn nothing_is_served_until_every_family_has_arrived() {
        let state = LiveState::default();
        state.apply(Family::Windows, json!([{"id": "a"}]));
        assert_eq!(state.current(Family::Windows), None);

        for family in [
            Family::Workspaces,
            Family::Layers,
            Family::Outputs,
            Family::Overview,
        ] {
            state.apply(family, json!([]));
        }
        assert_eq!(state.current(Family::Windows), Some(json!([{"id": "a"}])));
    }

    #[test]
    fn a_forgotten_state_serves_nothing() {
        let state = LiveState::default();
        for family in super::FOLLOWED {
            state.apply(family, json!([]));
        }
        state.forget();
        assert_eq!(state.current(Family::Layers), None);
    }

    #[test]
    fn only_listing_commands_are_answered_from_the_stream() {
        assert_eq!(Family::answering_query("windows"), Some(Family::Windows));
        assert_eq!(Family::answering_query("outputs"), Some(Family::Outputs));
        assert_eq!(Family::answering_query("overview"), None);
        assert_eq!(Family::answering_query("focused-window"), None);
    }

    const BRIEF: Duration = Duration::from_millis(200);
    const STEADY: Duration = Duration::from_secs(60);

    #[test]
    fn an_umbriel_that_never_streamed_and_refuses_is_given_up_on() {
        assert_eq!(
            next_after(&StreamEnd::Unsupported, BRIEF, false, 0),
            Next::GiveUp
        );
    }

    #[test]
    fn a_refusal_after_a_stream_once_worked_is_retried_like_a_lost_connection() {
        assert_eq!(
            next_after(&StreamEnd::Unsupported, BRIEF, true, 0),
            Next::Retry {
                after: Duration::from_millis(250),
                consecutive_failures: 1
            }
        );
    }

    #[test]
    fn a_stream_that_keeps_dropping_soon_after_connecting_keeps_backing_off() {
        let lost = StreamEnd::Lost {
            received_events: true,
        };
        assert_eq!(
            next_after(&lost, BRIEF, true, 3),
            Next::Retry {
                after: RETRY_AFTER_FALLING_BACK,
                consecutive_failures: 4
            }
        );
    }

    #[test]
    fn a_stream_that_stayed_up_resets_the_backoff() {
        let lost = StreamEnd::Lost {
            received_events: true,
        };
        assert_eq!(
            next_after(&lost, STEADY, true, 3),
            Next::Retry {
                after: Duration::from_millis(250),
                consecutive_failures: 1
            }
        );
    }

    #[test]
    fn reconnecting_backs_off_then_settles_on_a_slow_retry() {
        assert_eq!(retry_delay(0), Duration::from_millis(250));
        assert_eq!(retry_delay(1), Duration::from_millis(500));
        assert_eq!(retry_delay(2), Duration::from_secs(1));
        assert_eq!(retry_delay(3), RETRY_AFTER_FALLING_BACK);
        assert_eq!(retry_delay(50), RETRY_AFTER_FALLING_BACK);
    }
}
