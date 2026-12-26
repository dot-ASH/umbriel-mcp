use crate::config_edit::{self, PreparedChange};
use crate::profile::{self, Profile};
use crate::rules;
use crate::setting;
use anyhow::Result;
use rmcp::ErrorData;
use serde_json::Value as Json;
use std::future::Future;
use std::pin::Pin;

pub enum Change {
    SetKeybind {
        chord: String,
        action: String,
        repeat: Option<bool>,
    },
    RemoveKeybind {
        chord: String,
    },
    SetOption {
        key: String,
        value: Json,
    },
    ResetOption {
        key: String,
    },
    AddRule {
        list: String,
        rule: Json,
    },
    ReplaceRule {
        list: String,
        position: usize,
        rule: Json,
    },
    RemoveRule {
        list: String,
        position: usize,
    },
}

pub trait Desk {
    fn schema_options(&self) -> Result<Vec<Json>>;
    fn prepare(
        &self,
        change: &Change,
        fields: Vec<(String, toml_edit::Value)>,
    ) -> Result<Option<PreparedChange>>;
    fn ask_and_commit<'a>(
        &'a self,
        change: PreparedChange,
    ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>>;
}

fn as_failed(error: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(format!("{error:#}"), None)
}

fn as_refused(reason: String) -> ErrorData {
    ErrorData::invalid_request(reason, None)
}

pub struct Live<'a> {
    pub peer: &'a rmcp::Peer<rmcp::RoleServer>,
    pub pending: &'a crate::approval::PendingChanges,
    pub keep_backups: usize,
}

impl Desk for Live<'_> {
    fn schema_options(&self) -> Result<Vec<Json>> {
        crate::compositor::schema_options()
    }

    fn prepare(
        &self,
        change: &Change,
        fields: Vec<(String, toml_edit::Value)>,
    ) -> Result<Option<PreparedChange>> {
        match change {
            Change::SetKeybind {
                chord,
                action,
                repeat,
            } => config_edit::prepare_set_keybind(chord, action, *repeat),
            Change::RemoveKeybind { chord } => config_edit::prepare_remove_keybind(chord).map(Some),
            Change::SetOption { key, value } => setting::prepare_set_option(key, value),
            Change::ResetOption { key } => setting::prepare_reset_option(key).map(Some),
            Change::AddRule { list, .. } => rules::prepare_add(list.trim(), fields),
            Change::ReplaceRule { list, position, .. } => {
                rules::prepare_replace(list.trim(), *position, fields)
            }
            Change::RemoveRule { list, position } => {
                rules::prepare_remove(list, *position).map(Some)
            }
        }
    }

    fn ask_and_commit<'a>(
        &'a self,
        change: PreparedChange,
    ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>> {
        let peer = self.peer;
        let pending = self.pending;
        let keep_backups = self.keep_backups;
        Box::pin(async move {
            crate::approval::ask_then_commit(peer, pending, change, keep_backups).await
        })
    }
}

fn permit_setting(
    profile: Profile,
    tool: &str,
    key: &str,
    value: Option<&Json>,
) -> Result<(), ErrorData> {
    match setting::policy(key) {
        setting::Policy::UseKeybindTools => Err(ErrorData::invalid_params(
            format!(
                "`{}` is a keybind; use set_keybind or remove_keybind for keybinds",
                key.trim()
            ),
            None,
        )),
        setting::Policy::RunsProgramsOrLoadsFiles | setting::Policy::WeakensSecurity
            if value.is_some() && profile < Profile::Full =>
        {
            Err(as_refused(format!(
                "`{tool}` cannot change `{}` in the `{profile}` profile: it can start programs, \
                 load files, or weaken a security check. Restart umbriel-mcp with `--profile \
                 full` to allow it.",
                key.trim(),
            )))
        }
        setting::Policy::TakesAnAction => match value {
            Some(value) => profile.permit_actions_in(tool, value).map_err(as_refused),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

fn permit_rule(
    profile: Profile,
    tool: &str,
    list: &str,
    fields: &[(String, toml_edit::Value)],
) -> Result<Option<&'static str>, ErrorData> {
    let reason = rules::needs_full_profile(list.trim(), fields);
    if let Some(reason) = reason
        && profile < Profile::Full
    {
        return Err(as_refused(format!(
            "`{tool}` cannot change this {} rule in the `{profile}` profile: {reason}. Restart \
             umbriel-mcp with `--profile full` to allow it.",
            list.trim(),
        )));
    }
    Ok(reason)
}

fn setting_that_always_asks(key: &str, value: &Json) -> Option<&'static str> {
    match setting::policy(key.trim()) {
        setting::Policy::RunsProgramsOrLoadsFiles => {
            Some("this setting can start programs or load files")
        }
        setting::Policy::WeakensSecurity => Some("this setting can weaken a security check"),
        setting::Policy::TakesAnAction if profile::value_holds_spawn_action(value) => {
            Some("it starts a program")
        }
        _ => None,
    }
}

fn fields_for(
    desk: &impl Desk,
    change: &Change,
) -> Result<Vec<(String, toml_edit::Value)>, ErrorData> {
    match change {
        Change::AddRule { list, rule } | Change::ReplaceRule { list, rule, .. } => {
            let options = desk.schema_options().map_err(as_failed)?;
            rules::fields_for_in(&options, list, rule).map_err(as_failed)
        }
        _ => Ok(Vec::new()),
    }
}

fn check_allowed(
    profile: Profile,
    change: &Change,
    fields: &[(String, toml_edit::Value)],
) -> Result<Option<&'static str>, ErrorData> {
    match change {
        Change::SetKeybind { action, .. } => {
            profile
                .permit_action("set_keybind", action)
                .map_err(as_refused)?;
            Ok(profile::is_spawn_action(action).then_some("it binds a key to start a program"))
        }
        Change::RemoveKeybind { .. } => Ok(None),
        Change::SetOption { key, value } => {
            permit_setting(profile, "set_option", key, Some(value))?;
            Ok(setting_that_always_asks(key, value))
        }
        Change::ResetOption { key } => {
            permit_setting(profile, "reset_option", key, None)?;
            Ok(None)
        }
        Change::AddRule { list, .. } => permit_rule(profile, "add_rule", list, fields),
        Change::ReplaceRule { list, .. } => permit_rule(profile, "replace_rule", list, fields),
        Change::RemoveRule { list, .. } => {
            permit_rule(profile, "remove_rule", list, &[])?;
            Ok(None)
        }
    }
}

fn unchanged_wording(change: &Change) -> String {
    match change {
        Change::SetKeybind { chord, action, .. } => format!(
            "{} is already bound to {}; nothing changed",
            chord.trim(),
            action.trim()
        ),
        Change::SetOption { key, .. } => {
            format!("{} already has that value; nothing changed", key.trim())
        }
        Change::AddRule { .. } => {
            "that rule would not change the config; nothing changed".to_owned()
        }
        Change::ReplaceRule { .. } => {
            "the new rule is identical to the old one; nothing changed".to_owned()
        }
        Change::RemoveKeybind { .. } | Change::ResetOption { .. } | Change::RemoveRule { .. } => {
            "nothing changed".to_owned()
        }
    }
}

pub async fn perform(
    desk: &impl Desk,
    profile: Profile,
    change: Change,
) -> Result<String, ErrorData> {
    let fields = fields_for(desk, &change)?;
    let reason = check_allowed(profile, &change, &fields)?;
    let Some(prepared) = desk.prepare(&change, fields).map_err(as_failed)? else {
        return Ok(unchanged_wording(&change));
    };
    desk.ask_and_commit(prepared.asking_every_time_because(reason))
        .await
        .map_err(as_failed)
}

#[cfg(test)]
mod tests {
    use super::{Change, Desk, perform};
    use crate::config_edit::PreparedChange;
    use crate::profile::Profile;
    use anyhow::Result;
    use serde_json::{Value as Json, json};
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;

    struct ScriptedDesk {
        schema: Vec<Json>,
        prepared: Mutex<VecDeque<Result<Option<PreparedChange>>>>,
        answers: Mutex<VecDeque<Result<String>>>,
        prepare_called: Mutex<bool>,
        asked: Mutex<Vec<(String, Option<String>)>>,
    }

    impl ScriptedDesk {
        fn new() -> ScriptedDesk {
            ScriptedDesk {
                schema: schema(),
                prepared: Mutex::new(VecDeque::new()),
                answers: Mutex::new(VecDeque::new()),
                prepare_called: Mutex::new(false),
                asked: Mutex::new(Vec::new()),
            }
        }

        fn preparing(self, outcome: Result<Option<PreparedChange>>) -> ScriptedDesk {
            self.prepared.lock().unwrap().push_back(outcome);
            self
        }

        fn answering(self, answer: Result<String>) -> ScriptedDesk {
            self.answers.lock().unwrap().push_back(answer);
            self
        }
    }

    fn schema() -> Vec<Json> {
        json!([
            {"path": "hot_corners.top_left.action", "type": "string", "format": "action"},
            {"path": "scratchpad", "type": "array_of_tables"},
            {"path": "scratchpad[].name", "type": "string"},
            {"path": "scratchpad[].spawn_when_empty", "type": "string"},
            {"path": "window_rule", "type": "array_of_tables"},
            {"path": "window_rule[].match", "type": "table"},
            {"path": "window_rule[].match.app_id", "type": "string"},
            {"path": "window_rule[].default_floating", "type": "bool"}
        ])
        .as_array()
        .cloned()
        .unwrap()
    }

    impl Desk for ScriptedDesk {
        fn schema_options(&self) -> Result<Vec<Json>> {
            Ok(self.schema.clone())
        }

        fn prepare(
            &self,
            _change: &Change,
            _fields: Vec<(String, toml_edit::Value)>,
        ) -> Result<Option<PreparedChange>> {
            *self.prepare_called.lock().unwrap() = true;
            self.prepared
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(None))
        }

        fn ask_and_commit<'a>(
            &'a self,
            change: PreparedChange,
        ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>> {
            Box::pin(async move {
                self.asked.lock().unwrap().push((
                    change.summary.clone(),
                    change.reason_to_ask_anyway().map(str::to_owned),
                ));
                self.answers
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| Ok("Applied.".to_owned()))
            })
        }
    }

    fn keybind_spawn() -> Change {
        Change::SetKeybind {
            chord: "Mod+T".to_owned(),
            action: "spawn:kitty".to_owned(),
            repeat: None,
        }
    }

    fn ready() -> ScriptedDesk {
        ScriptedDesk::new().preparing(Ok(Some(PreparedChange::for_tests("the change"))))
    }

    #[tokio::test]
    async fn a_profile_that_cannot_write_is_refused_before_anything_is_prepared() {
        let desk = ScriptedDesk::new();

        let refusal = perform(
            &desk,
            Profile::NoExec,
            Change::SetOption {
                key: "hot_corners.top_left.action".to_owned(),
                value: json!("spawn:kitty"),
            },
        )
        .await
        .unwrap_err();

        assert!(
            refusal.message.contains("spawn:kitty"),
            "{}",
            refusal.message
        );
        assert!(!*desk.prepare_called.lock().unwrap());
        assert!(desk.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_rule_that_starts_a_program_is_refused_for_a_restricted_profile_before_prepare() {
        let desk = ScriptedDesk::new();
        let scratchpad_spawn = || Change::AddRule {
            list: "scratchpad".to_owned(),
            rule: json!({"name": "notes", "spawn_when_empty": "kitty"}),
        };

        let refusal = perform(&desk, Profile::NoExec, scratchpad_spawn())
            .await
            .unwrap_err();

        assert!(
            refusal
                .message
                .contains("scratchpad's spawn_when_empty starts a program"),
            "{}",
            refusal.message
        );
        assert!(!*desk.prepare_called.lock().unwrap());
    }

    #[tokio::test]
    async fn each_change_that_changes_nothing_answers_with_its_own_wording() {
        for (change, expected) in [
            (
                Change::SetKeybind {
                    chord: " Mod+F ".to_owned(),
                    action: " window-close ".to_owned(),
                    repeat: None,
                },
                "Mod+F is already bound to window-close; nothing changed",
            ),
            (
                Change::SetOption {
                    key: " layout.gap ".to_owned(),
                    value: json!(8),
                },
                "layout.gap already has that value; nothing changed",
            ),
            (
                Change::AddRule {
                    list: "window_rule".to_owned(),
                    rule: json!({"default_floating": true}),
                },
                "that rule would not change the config; nothing changed",
            ),
            (
                Change::ReplaceRule {
                    list: "window_rule".to_owned(),
                    position: 1,
                    rule: json!({"default_floating": true}),
                },
                "the new rule is identical to the old one; nothing changed",
            ),
        ] {
            let desk = ScriptedDesk::new().preparing(Ok(None));

            let answer = perform(&desk, Profile::Full, change).await.unwrap();

            assert_eq!(answer, expected);
            assert!(desk.asked.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn each_kind_of_change_carries_the_reason_to_always_ask() {
        let scratchpad = json!({"name": "notes", "spawn_when_empty": "kitty"});
        let cases = [
            (keybind_spawn(), Some("it binds a key to start a program")),
            (
                Change::SetOption {
                    key: "hot_corners.top_left.action".to_owned(),
                    value: json!("spawn:kitty"),
                },
                Some("it starts a program"),
            ),
            (
                Change::AddRule {
                    list: "scratchpad".to_owned(),
                    rule: scratchpad.clone(),
                },
                Some("a scratchpad's spawn_when_empty starts a program"),
            ),
            (
                Change::ReplaceRule {
                    list: "scratchpad".to_owned(),
                    position: 1,
                    rule: scratchpad.clone(),
                },
                Some("a scratchpad's spawn_when_empty starts a program"),
            ),
            (
                Change::RemoveKeybind {
                    chord: "Mod+T".to_owned(),
                },
                None,
            ),
            (
                Change::ResetOption {
                    key: "layout.gap".to_owned(),
                },
                None,
            ),
            (
                Change::RemoveRule {
                    list: "window_rule".to_owned(),
                    position: 1,
                },
                None,
            ),
        ];

        for (change, expected) in cases {
            let desk = ready();

            perform(&desk, Profile::Full, change).await.unwrap();

            assert_eq!(desk.asked.lock().unwrap()[0].1.as_deref(), expected);
        }
    }

    #[tokio::test]
    async fn the_desks_answer_is_returned_and_its_failure_is_an_error() {
        let written = ready().answering(Ok("Applied without asking.".to_owned()));
        let declined = ready().answering(Err(anyhow::anyhow!(
            "The user did not approve the change, so nothing was written."
        )));

        let answer = perform(&written, Profile::Full, keybind_spawn())
            .await
            .unwrap();
        let refusal = perform(&declined, Profile::Full, keybind_spawn())
            .await
            .unwrap_err();

        assert_eq!(answer, "Applied without asking.");
        assert!(
            refusal.message.contains("did not approve"),
            "{}",
            refusal.message
        );
    }
}
