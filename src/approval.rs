use anyhow::{Result, anyhow};
use rmcp::model::{ElicitRequestParams, ElicitResult, ElicitationAction, ElicitationSchema};
use rmcp::service::{ElicitationMode, ElicitationSafe, ServiceError};
use rmcp::{Peer, RoleServer};
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const APPROVAL_WINDOW: Duration = Duration::from_secs(600);
pub const CLOSED_WITHOUT_AN_ANSWER: &str = "The question was closed without an answer";

pub fn approval_window_in_minutes() -> u64 {
    APPROVAL_WINDOW.as_secs() / 60
}

pub trait ApprovalForm: ElicitationSafe + DeserializeOwned + Send {}

impl<Form: ElicitationSafe + DeserializeOwned + Send> ApprovalForm for Form {}

pub struct Consent<Terms> {
    pub terms: Terms,
    pub allow_rest_of_session: bool,
}

pub struct Wording {
    pub subject: &'static str,
    pub already_finished: &'static str,
    pub nothing_happened: &'static str,
    pub purpose_of_asking: &'static str,
    pub refused: &'static str,
}

pub trait Request: Send + Sync {
    type Form: ApprovalForm;
    type Terms: Copy + Send;
    const WORDING: Wording;

    fn question(&self) -> String;
    fn instructions_for_asking_in_chat(&self, code: &str) -> String;
    fn consent_in(form: Self::Form) -> Option<Consent<Self::Terms>>;
    fn not_done_because(&self, reason: &str) -> String;
    fn done_without_asking(&self, report: String) -> String;
    fn must_always_be_asked(&self) -> bool {
        false
    }
}

pub enum Reply<Form> {
    Answered(Form),
    Refused,
    Closed,
    Unanswered,
    NoDialog,
    Failed(String),
}

pub trait Dialog: Sync {
    fn ask<Form: ApprovalForm>(&self, question: String)
    -> impl Future<Output = Reply<Form>> + Send;
}

fn form_without_top_level_labels<Form: ApprovalForm>() -> serde_json::Result<ElicitationSchema> {
    let mut form = ElicitationSchema::from_type::<Form>()?;
    form.title = None;
    form.description = None;
    Ok(form)
}

fn reply_in<Form: ApprovalForm>(result: ElicitResult) -> Reply<Form> {
    match (result.action, result.content) {
        (ElicitationAction::Accept, Some(content)) => serde_json::from_value(content)
            .map_or_else(|error| Reply::Failed(error.to_string()), Reply::Answered),
        (ElicitationAction::Accept, None) | (ElicitationAction::Decline, _) => Reply::Refused,
        _ => Reply::Closed,
    }
}

impl Dialog for Peer<RoleServer> {
    async fn ask<Form: ApprovalForm>(&self, question: String) -> Reply<Form> {
        if !self
            .supported_elicitation_modes()
            .contains(&ElicitationMode::Form)
        {
            return Reply::NoDialog;
        }
        let requested_schema = match form_without_top_level_labels::<Form>() {
            Ok(form) => form,
            Err(error) => return Reply::Failed(error.to_string()),
        };
        let request = ElicitRequestParams::FormElicitationParams {
            meta: None,
            message: question,
            requested_schema,
        };
        match self
            .create_elicitation_with_timeout(request, Some(APPROVAL_WINDOW))
            .await
        {
            Ok(result) => reply_in(result),
            Err(ServiceError::Timeout { .. }) => Reply::Unanswered,
            Err(error) => Reply::Failed(error.to_string()),
        }
    }
}

struct Held<Requested> {
    request: Requested,
    since: Instant,
}

pub struct Approvals<Requested: Request> {
    held: Mutex<HashMap<String, Held<Requested>>>,
    issued: AtomicU64,
    allowed_for_session: Mutex<Option<Requested::Terms>>,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
}

impl<Requested: Request> Default for Approvals<Requested> {
    fn default() -> Self {
        Self::timed_by(Instant::now)
    }
}

fn locked<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn one_time_code(issued: &AtomicU64) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or_default();
    let sequence = issued.fetch_add(1, Ordering::SeqCst);
    let mixed = nanos ^ sequence.rotate_left(32) ^ u64::from(std::process::id()).rotate_left(16);
    format!("{:012x}", mixed & 0xffff_ffff_ffff)
}

impl<Requested: Request> Approvals<Requested> {
    fn timed_by(now: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        Self {
            held: Mutex::default(),
            issued: AtomicU64::default(),
            allowed_for_session: Mutex::new(None),
            now: Box::new(now),
        }
    }

    pub async fn ask_then_finish(
        &self,
        dialog: &impl Dialog,
        request: Requested,
        finish: impl FnOnce(&Requested, Requested::Terms) -> Result<String> + Send,
    ) -> Result<String> {
        let allowed_for_session = *locked(&self.allowed_for_session);
        if let Some(terms) = allowed_for_session
            && !request.must_always_be_asked()
        {
            let report = finish(&request, terms)?;
            return Ok(request.done_without_asking(report));
        }
        let wording = Requested::WORDING;
        match dialog.ask::<Requested::Form>(request.question()).await {
            Reply::Answered(form) => match Requested::consent_in(form) {
                Some(consent) => self.finish_with_consent(&request, consent, finish),
                None => Err(anyhow!(request.not_done_because(wording.refused))),
            },
            Reply::Refused => Err(anyhow!(request.not_done_because(wording.refused))),
            Reply::Closed => Err(anyhow!(request.not_done_because(CLOSED_WITHOUT_AN_ANSWER))),
            Reply::Unanswered => Err(anyhow!(request.not_done_because(&format!(
                "The user did not answer within {} minutes",
                approval_window_in_minutes()
            )))),
            Reply::NoDialog => Ok(self.hold_for_confirmation(request)),
            Reply::Failed(error) => Err(anyhow!(
                "could not ask the user {} ({error}); {}",
                wording.purpose_of_asking,
                wording.nothing_happened
            )),
        }
    }

    pub fn confirm(
        &self,
        code: &str,
        consent: Consent<Requested::Terms>,
        finish: impl FnOnce(&Requested, Requested::Terms) -> Result<String>,
    ) -> Result<String> {
        let request = self.take(code)?;
        self.finish_with_consent(&request, consent, finish)
    }

    fn finish_with_consent(
        &self,
        request: &Requested,
        consent: Consent<Requested::Terms>,
        finish: impl FnOnce(&Requested, Requested::Terms) -> Result<String>,
    ) -> Result<String> {
        if consent.allow_rest_of_session {
            *locked(&self.allowed_for_session) = Some(consent.terms);
        }
        finish(request, consent.terms)
    }

    fn has_expired(&self, held: &Held<Requested>) -> bool {
        (self.now)().duration_since(held.since) >= APPROVAL_WINDOW
    }

    fn hold_for_confirmation(&self, request: Requested) -> String {
        let code = one_time_code(&self.issued);
        let instructions = request.instructions_for_asking_in_chat(&code);
        let mut held = locked(&self.held);
        held.retain(|_, held| !self.has_expired(held));
        held.insert(
            code,
            Held {
                request,
                since: (self.now)(),
            },
        );
        instructions
    }

    fn take(&self, code: &str) -> Result<Requested> {
        let Wording {
            subject,
            already_finished,
            nothing_happened,
            ..
        } = Requested::WORDING;
        let held = locked(&self.held).remove(code.trim()).ok_or_else(|| {
            anyhow!(
                "no {subject} is waiting for confirmation code {code}; it was already \
                 {already_finished}, has expired, or was never issued. {}.",
                crate::seat::capitalized(nothing_happened)
            )
        })?;
        if self.has_expired(&held) {
            return Err(anyhow!(
                "confirmation code {code} expired after {} minutes; {nothing_happened}. Make the \
                 request again.",
                approval_window_in_minutes()
            ));
        }
        Ok(held.request)
    }
}

#[cfg(test)]
pub mod scripted {
    use super::{ApprovalForm, Dialog, Reply};
    use serde_json::Value;
    use std::sync::Mutex;

    pub enum Script {
        Answers(Value),
        Refuses,
        Closes,
        NeverAnswers,
        HasNoDialog,
        Breaks,
    }

    pub struct ScriptedDialog {
        pub script: Script,
        pub questions: Mutex<Vec<String>>,
    }

    impl ScriptedDialog {
        pub fn new(script: Script) -> Self {
            Self {
                script,
                questions: Mutex::default(),
            }
        }

        pub fn times_asked(&self) -> usize {
            self.questions.lock().unwrap().len()
        }
    }

    impl Dialog for ScriptedDialog {
        async fn ask<Form: ApprovalForm>(&self, question: String) -> Reply<Form> {
            self.questions.lock().unwrap().push(question);
            match &self.script {
                Script::Answers(form) => {
                    Reply::Answered(serde_json::from_value(form.clone()).unwrap())
                }
                Script::Refuses => Reply::Refused,
                Script::Closes => Reply::Closed,
                Script::NeverAnswers => Reply::Unanswered,
                Script::HasNoDialog => Reply::NoDialog,
                Script::Breaks => Reply::Failed("the pipe closed".to_owned()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scripted::{Script, ScriptedDialog};
    use super::{APPROVAL_WINDOW, Approvals, Consent};
    use crate::launching::Launch;
    use anyhow::Result;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn kitty() -> Launch {
        Launch::Command("kitty".to_owned())
    }

    fn started(launch: &Launch, _: ()) -> Result<String> {
        Ok(format!("Started {:?}.", launch.program()))
    }

    fn must_not_start(_: &Launch, _: ()) -> Result<String> {
        panic!("nothing may start without a yes")
    }

    fn agreed() -> Consent<()> {
        Consent {
            terms: (),
            allow_rest_of_session: false,
        }
    }

    fn code_in(instructions: &str) -> String {
        instructions
            .split("confirmation \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap()
            .to_owned()
    }

    fn approvals_with_clock() -> (Approvals<Launch>, Arc<Mutex<Instant>>) {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let read = Arc::clone(&clock);
        (Approvals::timed_by(move || *read.lock().unwrap()), clock)
    }

    async fn held_code(approvals: &Approvals<Launch>) -> String {
        let no_dialog = ScriptedDialog::new(Script::HasNoDialog);
        code_in(
            &approvals
                .ask_then_finish(&no_dialog, kitty(), must_not_start)
                .await
                .unwrap(),
        )
    }

    #[tokio::test]
    async fn only_a_yes_in_the_dialog_finishes_the_request() {
        let approvals = Approvals::<Launch>::default();
        let yes = ScriptedDialog::new(Script::Answers(json!({"start": true})));
        assert_eq!(
            approvals
                .ask_then_finish(&yes, kitty(), started)
                .await
                .unwrap(),
            "Started \"kitty\"."
        );
        for (script, expected) in [
            (
                Script::Answers(json!({"start": false, "allow_rest_of_session": true})),
                "The user did not allow it, so \"kitty\" was not started.",
            ),
            (
                Script::Refuses,
                "The user did not allow it, so \"kitty\" was not started.",
            ),
            (
                Script::Closes,
                "The question was closed without an answer, so \"kitty\" was not started.",
            ),
            (
                Script::NeverAnswers,
                "The user did not answer within 10 minutes, so \"kitty\" was not started.",
            ),
            (
                Script::Breaks,
                "could not ask the user before starting the program (the pipe closed); nothing \
                 was started",
            ),
        ] {
            let refusal = approvals
                .ask_then_finish(&ScriptedDialog::new(script), kitty(), must_not_start)
                .await
                .unwrap_err();
            assert_eq!(refusal.to_string(), expected);
        }
    }

    #[tokio::test]
    async fn allowing_the_rest_of_the_session_stops_the_asking() {
        let approvals = Approvals::<Launch>::default();
        let yes_to_all = ScriptedDialog::new(Script::Answers(
            json!({"start": true, "allow_rest_of_session": true}),
        ));

        approvals
            .ask_then_finish(&yes_to_all, kitty(), started)
            .await
            .unwrap();
        let second = approvals
            .ask_then_finish(&yes_to_all, kitty(), started)
            .await
            .unwrap();

        assert_eq!(yes_to_all.times_asked(), 1);
        assert!(second.contains("without asking"), "{second}");
    }

    #[tokio::test]
    async fn a_code_finishes_its_request_once() {
        let approvals = Approvals::<Launch>::default();
        let code = held_code(&approvals).await;

        assert_eq!(
            approvals
                .confirm(&format!(" {code} "), agreed(), started)
                .unwrap(),
            "Started \"kitty\"."
        );
        let again = approvals
            .confirm(&code, agreed(), must_not_start)
            .unwrap_err();
        assert!(
            again.to_string().contains("it was already started"),
            "{again}"
        );
    }

    #[tokio::test]
    async fn a_code_works_until_the_window_closes_and_not_after() {
        let (approvals, clock) = approvals_with_clock();
        let used_in_time = held_code(&approvals).await;
        let used_too_late = held_code(&approvals).await;

        *clock.lock().unwrap() += APPROVAL_WINDOW - Duration::from_secs(1);
        assert!(approvals.confirm(&used_in_time, agreed(), started).is_ok());
        *clock.lock().unwrap() += Duration::from_secs(1);
        let late = approvals
            .confirm(
                &used_too_late,
                Consent {
                    terms: (),
                    allow_rest_of_session: true,
                },
                must_not_start,
            )
            .unwrap_err();

        assert!(
            late.to_string()
                .contains("expired after 10 minutes; nothing was started"),
            "{late}"
        );
        let refuses = ScriptedDialog::new(Script::Refuses);
        assert!(
            approvals
                .ask_then_finish(&refuses, kitty(), must_not_start)
                .await
                .is_err()
        );
        assert_eq!(refuses.times_asked(), 1);
    }

    #[tokio::test]
    async fn expired_requests_are_dropped_when_another_is_held() {
        let (approvals, clock) = approvals_with_clock();
        held_code(&approvals).await;
        *clock.lock().unwrap() += APPROVAL_WINDOW;

        held_code(&approvals).await;

        assert_eq!(approvals.held.lock().unwrap().len(), 1);
    }
}
