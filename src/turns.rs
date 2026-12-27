use rmcp::RoleServer;
use rmcp::model::{CallToolRequestParams, ClientRequest, JsonRpcMessage};
use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::watch;

type Finished = watch::Receiver<()>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaterCalls {
    WaitForThisCall,
    MayStartBeforeItEnds,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedTurn {
    window_id: String,
    later_calls: LaterCalls,
}

impl WantedTurn {
    pub fn at(window_id: &str, later_calls: LaterCalls) -> Option<WantedTurn> {
        let window_id = window_id.trim();
        (!window_id.is_empty()).then(|| WantedTurn {
            window_id: window_id.to_owned(),
            later_calls,
        })
    }
}

#[derive(Default)]
pub struct Turns {
    unfinished: Mutex<HashMap<String, Vec<Finished>>>,
}

pub struct Turn {
    earlier: Vec<Finished>,
    _open_until_dropped: Option<watch::Sender<()>>,
}

fn is_running(call: &Finished) -> bool {
    call.has_changed().is_ok()
}

fn locked<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Turns {
    pub fn take(&self, wanted: WantedTurn) -> Turn {
        let mut unfinished = locked(&self.unfinished);
        unfinished.retain(|_, calls| {
            calls.retain(is_running);
            !calls.is_empty()
        });
        let earlier = unfinished
            .get(&wanted.window_id)
            .cloned()
            .unwrap_or_default();
        let open = (wanted.later_calls == LaterCalls::WaitForThisCall).then(|| {
            let (open, finished) = watch::channel(());
            unfinished
                .entry(wanted.window_id)
                .or_default()
                .push(finished);
            open
        });
        Turn {
            earlier,
            _open_until_dropped: open,
        }
    }
}

impl Turn {
    pub async fn comes(&mut self) {
        while let Some(call) = self.earlier.last_mut() {
            while call.changed().await.is_ok() {}
            self.earlier.pop();
        }
    }
}

#[derive(Clone)]
pub struct TurnTakenOnArrival(Arc<Mutex<Option<Turn>>>);

impl TurnTakenOnArrival {
    fn new(turn: Turn) -> Self {
        Self(Arc::new(Mutex::new(Some(turn))))
    }

    pub fn claim(&self) -> Option<Turn> {
        locked(&self.0).take()
    }
}

pub struct TakingTurns<Inner, WantedBy> {
    inner: Inner,
    turns: Turns,
    turn_wanted_by: WantedBy,
}

impl<Inner, WantedBy> TakingTurns<Inner, WantedBy>
where
    WantedBy: Fn(&CallToolRequestParams) -> Option<WantedTurn>,
{
    pub fn over(inner: Inner, turn_wanted_by: WantedBy) -> Self {
        Self {
            inner,
            turns: Turns::default(),
            turn_wanted_by,
        }
    }

    fn give_a_turn(&self, message: &mut RxJsonRpcMessage<RoleServer>) {
        if let JsonRpcMessage::Request(request) = message
            && let ClientRequest::CallToolRequest(call) = &mut request.request
            && let Some(wanted) = (self.turn_wanted_by)(&call.params)
        {
            call.extensions
                .insert(TurnTakenOnArrival::new(self.turns.take(wanted)));
        }
    }
}

impl<Inner, WantedBy> Transport<RoleServer> for TakingTurns<Inner, WantedBy>
where
    Inner: Transport<RoleServer>,
    WantedBy: Fn(&CallToolRequestParams) -> Option<WantedTurn> + Send + Sync,
{
    type Error = Inner::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        let mut message = self.inner.receive().await?;
        self.give_a_turn(&mut message);
        Some(message)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.inner.close()
    }
}

#[cfg(test)]
mod tests {
    use super::{LaterCalls, Turn, Turns, WantedTurn, locked};
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    fn can_start(turn: &mut Turn) -> bool {
        pin!(turn.comes()).poll(&mut Context::from_waker(Waker::noop())) == Poll::Ready(())
    }

    fn action(turns: &Turns, window_id: &str) -> Turn {
        turns.take(WantedTurn::at(window_id, LaterCalls::WaitForThisCall).unwrap())
    }

    fn wait(turns: &Turns, window_id: &str) -> Turn {
        turns.take(WantedTurn::at(window_id, LaterCalls::MayStartBeforeItEnds).unwrap())
    }

    #[test]
    fn calls_to_one_window_start_one_at_a_time_in_the_order_they_arrived() {
        let turns = Turns::default();
        let mut first = action(&turns, "a");
        let mut second = action(&turns, "a");
        let mut third = action(&turns, "a");

        assert!(can_start(&mut first));
        assert!(!can_start(&mut second));

        drop(first);
        assert!(can_start(&mut second));
        assert!(!can_start(&mut third));

        drop(second);
        assert!(can_start(&mut third));
    }

    #[test]
    fn calls_to_different_windows_start_at_once() {
        let turns = Turns::default();
        let _editor = action(&turns, "a");

        assert!(can_start(&mut action(&turns, "b")));
    }

    #[test]
    fn a_wait_starts_after_earlier_calls_but_holds_up_no_later_one() {
        let turns = Turns::default();
        let earlier = action(&turns, "a");
        let mut waiting = wait(&turns, "a");
        assert!(!can_start(&mut waiting));

        drop(earlier);
        assert!(can_start(&mut waiting));
        assert!(can_start(&mut action(&turns, "a")));
    }

    #[test]
    fn a_queued_call_that_is_cancelled_does_not_let_the_next_one_overtake_the_first() {
        let turns = Turns::default();
        let first = action(&turns, "a");
        let cancelled = action(&turns, "a");
        let mut third = action(&turns, "a");

        drop(cancelled);
        assert!(!can_start(&mut third));

        drop(first);
        assert!(can_start(&mut third));
    }

    #[test]
    fn a_call_that_stops_waiting_and_waits_again_still_waits_for_every_earlier_call() {
        let turns = Turns::default();
        let first = action(&turns, "a");
        let second = action(&turns, "a");
        let mut third = action(&turns, "a");

        assert!(!can_start(&mut third));
        assert!(!can_start(&mut third));

        drop(second);
        assert!(!can_start(&mut third));

        drop(first);
        assert!(can_start(&mut third));
    }

    #[test]
    fn spaces_around_a_window_id_do_not_make_it_another_window() {
        let turns = Turns::default();
        let _first = action(&turns, " a ");

        assert!(!can_start(&mut action(&turns, "a")));
        assert_eq!(WantedTurn::at("  ", LaterCalls::WaitForThisCall), None);
    }

    #[tokio::test]
    async fn a_call_that_crashes_gives_up_its_place() {
        let turns = Turns::default();
        let crashing = action(&turns, "a");
        let mut next = action(&turns, "a");

        let crash = tokio::spawn(async move {
            let _held = crashing;
            panic!("the tool crashed");
        });

        assert!(crash.await.is_err());
        next.comes().await;
    }

    #[test]
    fn windows_without_running_calls_are_forgotten() {
        let turns = Turns::default();
        drop(action(&turns, "a"));
        let _running = action(&turns, "b");

        let unfinished = locked(&turns.unfinished);
        assert_eq!(unfinished.keys().collect::<Vec<_>>(), ["b"]);
    }
}
