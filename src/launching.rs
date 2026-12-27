use crate::approval::{Consent, Request, Wording, approval_window_in_minutes};
use anyhow::Result;
use rmcp::schemars;
use serde::Deserialize;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct LaunchApproval {
    /// Start this program
    pub start: bool,
    /// Also start further programs in this session without asking
    #[serde(default)]
    pub allow_rest_of_session: bool,
}

rmcp::elicit_safe!(LaunchApproval);

#[derive(Clone, Debug)]
pub enum Launch {
    App(String),
    Action(String),
}

impl Launch {
    pub fn program(&self) -> &str {
        match self {
            Launch::App(command) => command.trim(),
            Launch::Action(action) => action.trim(),
        }
    }
}

pub fn start(launch: &Launch, _: ()) -> Result<String> {
    match launch {
        Launch::App(command) => {
            crate::ipc::perform(&crate::actions::CompositorAction::spawn(command))?
        }
        Launch::Action(action) => crate::ipc::perform_text(action)?,
    }
    Ok(format!("Started {:?}.", launch.program()))
}

impl Request for Launch {
    type Form = LaunchApproval;
    type Terms = ();
    const WORDING: Wording = Wording {
        subject: "program",
        already_finished: "started",
        nothing_happened: "nothing was started",
        purpose_of_asking: "before starting the program",
        refused: "The user did not allow it",
    };

    fn question(&self) -> String {
        format!(
            "umbriel-mcp wants to start a program on your desktop:\n\n  {}\n\nStart it? You can \
             also allow starting programs for the rest of this session.",
            self.program()
        )
    }

    fn instructions_for_asking_in_chat(&self, code: &str) -> String {
        format!(
            "Nothing was started yet. This client cannot ask the user directly, so ask them now \
             whether to start this program:\n\n  {}\n\nOnly after they agree, call \
             confirm_launch with confirmation \"{code}\". If, and only if, the user explicitly \
             says to stop asking about programs for the rest of this session, also pass \
             allow_rest_of_session: true; never set it on your own. The code works once and \
             expires in {} minutes. If they decline, do nothing.",
            self.program(),
            approval_window_in_minutes()
        )
    }

    fn consent_in(form: LaunchApproval) -> Option<Consent<()>> {
        form.start.then_some(Consent {
            terms: (),
            allow_rest_of_session: form.allow_rest_of_session,
        })
    }

    fn not_done_because(&self, reason: &str) -> String {
        format!("{reason}, so {:?} was not started.", self.program())
    }

    fn done_without_asking(&self, _report: String) -> String {
        format!(
            "Started {:?} without asking, because the user allowed starting programs for the \
             rest of this session.",
            self.program()
        )
    }
}
