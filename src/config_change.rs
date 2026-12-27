use crate::approval::{Approvals, Consent, Request, Wording, approval_window_in_minutes};
use crate::config_edit::{self, BackupPolicy, Planned, PreparedChange, UserConfig};
use crate::profile::{self, Profile};
use crate::rules;
use crate::setting;
use anyhow::Result;
use rmcp::{ErrorData, schemars};
use serde::Deserialize;
use serde_json::Value as Json;
use std::future::Future;
use std::path::Path;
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
    fn enabled_outputs(&self) -> Result<Vec<String>>;
    fn user_config(&self) -> Result<UserConfig>;
    fn check(&self, config_file: &Path, new_text: &str) -> Result<()>;
    fn ask_and_commit<'a>(
        &'a self,
        change: PreparedChange,
    ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>>;
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct WriteApproval {
    /// Write this change to your Umbriel config
    pub apply: bool,
    /// Keep a backup of the previous config next to it (backups accumulate in the config folder)
    #[serde(default = "keep_backup_unless_told_otherwise")]
    pub backup: bool,
    /// Also apply further config changes in this session without asking (changes with a caution,
    /// or that start programs, still ask)
    #[serde(default)]
    pub allow_rest_of_session: bool,
}

pub fn keep_backup_unless_told_otherwise() -> bool {
    true
}

rmcp::elicit_safe!(WriteApproval);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeepBackup(pub bool);

impl Request for PreparedChange {
    type Form = WriteApproval;
    type Terms = KeepBackup;
    const WORDING: Wording = Wording {
        subject: "change",
        already_finished: "applied",
        nothing_happened: "nothing was written",
        purpose_of_asking: "to approve the change",
        refused: "The user did not approve the change",
    };

    fn question(&self) -> String {
        format!(
            "umbriel-mcp wants to change your Umbriel config.\n\n{}\n\nApply this change? You can \
             also choose whether to keep a backup of the previous config, and whether to stop \
             asking for further changes in this session.",
            self.preview()
        )
    }

    fn instructions_for_asking_in_chat(&self, code: &str) -> String {
        format!(
            "Nothing has been written yet. This client cannot ask the user directly, so ask them \
             now: show them exactly this change, ask whether to apply it and whether they want a \
             backup of the previous config kept (backups accumulate next to the config), and wait \
             for an explicit answer.\n\n{}\n\nOnly after the user approves, call \
             apply_config_change with confirmation \"{code}\" and backup set to their answer. If, \
             and only if, the user explicitly says to stop asking for the rest of this session, \
             also pass allow_rest_of_session: true; never set it on your own. The code works once \
             and expires in {} minutes. If they decline, do nothing.",
            self.preview(),
            approval_window_in_minutes()
        )
    }

    fn consent_in(form: WriteApproval) -> Option<Consent<KeepBackup>> {
        form.apply.then_some(Consent {
            terms: KeepBackup(form.backup),
            allow_rest_of_session: form.allow_rest_of_session,
        })
    }

    fn not_done_because(&self, reason: &str) -> String {
        format!("{reason}, so nothing was written.\n{}", self.preview())
    }

    fn done_without_asking(&self, report: String) -> String {
        format!(
            "Applied without asking, because the user allowed config changes for the rest of this \
             session. Tell them what changed.\n{report}"
        )
    }

    fn must_always_be_asked(&self) -> bool {
        self.reason_to_ask_anyway().is_some()
    }
}

pub fn write(
    change: &PreparedChange,
    keep_backup: KeepBackup,
    keep_newest: usize,
) -> Result<String> {
    config_edit::commit(
        change,
        BackupPolicy {
            keep_backup: keep_backup.0,
            keep_newest,
        },
    )
}

fn as_failed(error: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(format!("{error:#}"), None)
}

fn as_refused(reason: String) -> ErrorData {
    ErrorData::invalid_request(reason, None)
}

pub struct Live<'a> {
    pub peer: &'a rmcp::Peer<rmcp::RoleServer>,
    pub approvals: &'a Approvals<PreparedChange>,
    pub keep_backups: usize,
}

impl Desk for Live<'_> {
    fn schema_options(&self) -> Result<Vec<Json>> {
        crate::compositor::schema_options()
    }

    fn enabled_outputs(&self) -> Result<Vec<String>> {
        crate::desktop::Desktop::fresh().enabled_output_names()
    }

    fn user_config(&self) -> Result<UserConfig> {
        config_edit::load_user_config()
    }

    fn check(&self, config_file: &Path, new_text: &str) -> Result<()> {
        config_edit::check_with_umbriel(config_file, new_text)
    }

    fn ask_and_commit<'a>(
        &'a self,
        change: PreparedChange,
    ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>> {
        let keep_newest = self.keep_backups;
        Box::pin(
            self.approvals
                .ask_then_finish(self.peer, change, move |change, keep_backup| {
                    write(change, keep_backup, keep_newest)
                }),
        )
    }
}

fn plan(
    desk: &impl Desk,
    change: &Change,
    fields: Vec<(String, toml_edit::Value)>,
) -> Result<(UserConfig, Planned)> {
    match change {
        Change::SetOption { key, value } => {
            let options = desk.schema_options()?;
            let value = setting::checked_value(&options, key, value, || desk.enabled_outputs())?;
            let config = desk.user_config()?;
            let planned = setting::plan_setting(&config.text, &options, key, value)?;
            Ok((config, planned))
        }
        Change::ResetOption { key } => {
            let options = desk.schema_options()?;
            setting::schema_entry(&options, key)?;
            let config = desk.user_config()?;
            let planned = setting::plan_default(&config.text, &options, key)?;
            Ok((config, planned))
        }
        Change::SetKeybind {
            chord,
            action,
            repeat,
        } => {
            let config = desk.user_config()?;
            let planned = config_edit::plan_binding(&config, chord, action, *repeat)?;
            Ok((config, planned))
        }
        Change::RemoveKeybind { chord } => {
            let config = desk.user_config()?;
            let planned = config_edit::plan_unbinding(&config, chord)?;
            Ok((config, planned))
        }
        Change::AddRule { list, .. } => {
            let config = desk.user_config()?;
            let planned = rules::plan_add(&config.text, list.trim(), fields)?;
            Ok((config, planned))
        }
        Change::ReplaceRule { list, position, .. } => {
            let config = desk.user_config()?;
            let planned = rules::plan_replace(&config.text, list.trim(), *position, fields)?;
            Ok((config, planned))
        }
        Change::RemoveRule { list, position } => {
            let config = desk.user_config()?;
            let planned = rules::plan_remove(&config.text, list.trim(), *position)?;
            Ok((config, planned))
        }
    }
}

fn prepare(
    desk: &impl Desk,
    change: &Change,
    fields: Vec<(String, toml_edit::Value)>,
) -> Result<Option<PreparedChange>> {
    let (config, planned) = plan(desk, change, fields)?;
    if planned.new_text == config.text {
        return Ok(None);
    }
    desk.check(&config.file, &planned.new_text)?;
    Ok(Some(PreparedChange::new(config, planned)))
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
    let Some(prepared) = prepare(desk, &change, fields).map_err(as_failed)? else {
        return Ok(unchanged_wording(&change));
    };
    desk.ask_and_commit(prepared.asking_every_time_because(reason))
        .await
        .map_err(as_failed)
}

#[cfg(test)]
mod tests {
    use super::{Change, Desk, KeepBackup, perform};
    use crate::approval::Approvals;
    use crate::approval::scripted::{Script, ScriptedDialog};
    use crate::config_edit::{PreparedChange, UserConfig};
    use crate::profile::Profile;
    use anyhow::Result;
    use serde_json::{Value as Json, json};
    use std::collections::VecDeque;
    use std::future::Future;
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::sync::Mutex;

    const CONFIG: &str = r#"[layout]
gap = 8

[keybinds]
"Mod+F" = "window-close"
"Mod+T" = "spawn:foot"

[[window_rule]]
default_floating = true

[[scratchpad]]
name = "notes"
"#;

    struct ScriptedDesk {
        config: UserConfig,
        enabled_outputs: Vec<String>,
        checked: Mutex<Vec<String>>,
        verdict: Option<String>,
        answers: Mutex<VecDeque<Result<String>>>,
        asked: Mutex<Vec<PreparedChange>>,
    }

    impl ScriptedDesk {
        fn new() -> ScriptedDesk {
            ScriptedDesk {
                config: UserConfig {
                    file: PathBuf::from("/config.toml"),
                    text: CONFIG.to_owned(),
                    included: Vec::new(),
                },
                enabled_outputs: vec!["DP-1".to_owned()],
                checked: Mutex::default(),
                verdict: None,
                answers: Mutex::default(),
                asked: Mutex::default(),
            }
        }

        fn answering(self, answer: Result<String>) -> ScriptedDesk {
            self.answers.lock().unwrap().push_back(answer);
            self
        }

        fn stopped_before_the_check(&self) -> bool {
            self.checked.lock().unwrap().is_empty() && self.asked.lock().unwrap().is_empty()
        }
    }

    fn schema() -> Vec<Json> {
        json!([
            {"path": "layout.gap", "type": "int", "default": 4, "min": 0, "max": 100},
            {"path": "output.<name>.enabled", "type": "bool"},
            {"path": "general.mod_key", "type": "string"},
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
            Ok(schema())
        }

        fn enabled_outputs(&self) -> Result<Vec<String>> {
            Ok(self.enabled_outputs.clone())
        }

        fn user_config(&self) -> Result<UserConfig> {
            Ok(UserConfig {
                file: self.config.file.clone(),
                text: self.config.text.clone(),
                included: self.config.included.clone(),
            })
        }

        fn check(&self, _config_file: &Path, new_text: &str) -> Result<()> {
            self.checked.lock().unwrap().push(new_text.to_owned());
            match &self.verdict {
                Some(rejection) => Err(anyhow::anyhow!("{rejection}")),
                None => Ok(()),
            }
        }

        fn ask_and_commit<'a>(
            &'a self,
            change: PreparedChange,
        ) -> Pin<Box<dyn Future<Output = Result<String>> + Send + 'a>> {
            Box::pin(async move {
                self.asked.lock().unwrap().push(change);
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
        assert!(desk.stopped_before_the_check());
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
        assert!(desk.stopped_before_the_check());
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
                Change::ReplaceRule {
                    list: "window_rule".to_owned(),
                    position: 1,
                    rule: json!({"default_floating": true}),
                },
                "the new rule is identical to the old one; nothing changed",
            ),
        ] {
            let desk = ScriptedDesk::new();

            let answer = perform(&desk, Profile::Full, change).await.unwrap();

            assert_eq!(answer, expected);
            assert!(desk.stopped_before_the_check());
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
            let desk = ScriptedDesk::new();

            perform(&desk, Profile::Full, change).await.unwrap();

            assert_eq!(
                desk.asked.lock().unwrap()[0].reason_to_ask_anyway(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn the_desks_answer_is_returned_and_its_failure_is_an_error() {
        let written = ScriptedDesk::new().answering(Ok("Applied without asking.".to_owned()));
        let declined = ScriptedDesk::new().answering(Err(anyhow::anyhow!(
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

    #[tokio::test]
    async fn every_kind_of_change_is_previewed_as_the_lines_it_changes() {
        let set = |key: &str, value: Json| Change::SetOption {
            key: key.to_owned(),
            value,
        };
        for (change, summary, lines) in [
            (
                set("layout.gap", json!(12)),
                "Set layout.gap to 12 (was 8)",
                "- gap = 8\n+ gap = 12",
            ),
            (
                Change::ResetOption {
                    key: "layout.gap".to_owned(),
                },
                "Reset layout.gap to Umbriel's default (4) (was 8)",
                "- gap = 8",
            ),
            (
                keybind_spawn(),
                "Bind Mod+T to spawn:kitty (was spawn:foot)",
                "- \"Mod+T\" = \"spawn:foot\"\n+ \"Mod+T\" = \"spawn:kitty\"",
            ),
            (
                Change::RemoveKeybind {
                    chord: "mod+f".to_owned(),
                },
                "Remove the binding for Mod+F (was window-close)",
                "- \"Mod+F\" = \"window-close\"",
            ),
        ] {
            let desk = ScriptedDesk::new();

            perform(&desk, Profile::Full, change).await.unwrap();

            let asked = desk.asked.lock().unwrap();
            assert_eq!(asked[0].summary, summary);
            assert_eq!(asked[0].change, lines);
            assert_eq!(desk.checked.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn a_change_umbriel_rejects_is_never_shown_to_the_user() {
        let desk = ScriptedDesk {
            verdict: Some("Umbriel rejected the change".to_owned()),
            ..ScriptedDesk::new()
        };

        let refusal = perform(&desk, Profile::Full, keybind_spawn())
            .await
            .unwrap_err();

        assert!(refusal.message.contains("Umbriel rejected the change"));
        assert!(desk.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_chord_bound_in_an_included_file_is_left_to_that_file() {
        let mut desk = ScriptedDesk::new();
        desk.config.included = vec![(
            PathBuf::from("/binds.toml"),
            "[keybinds]\n\"Mod+T\" = \"spawn:foot\"\n".to_owned(),
        )];

        let refusal = perform(&desk, Profile::Full, keybind_spawn())
            .await
            .unwrap_err();

        assert!(
            refusal.message.contains("/binds.toml"),
            "{}",
            refusal.message
        );
        assert!(desk.stopped_before_the_check());
    }

    #[tokio::test]
    async fn a_change_with_nothing_to_act_on_is_refused_before_the_check() {
        for (change, expected) in [
            (
                Change::RemoveKeybind {
                    chord: "Mod+F12".to_owned(),
                },
                "Mod+F12 is not bound",
            ),
            (
                Change::ResetOption {
                    key: "output.DP-1.enabled".to_owned(),
                },
                "output.DP-1.enabled",
            ),
            (
                Change::ReplaceRule {
                    list: "window_rule".to_owned(),
                    position: 9,
                    rule: json!({"default_floating": false}),
                },
                "position 9 does not exist",
            ),
            (
                Change::RemoveRule {
                    list: "window_rule".to_owned(),
                    position: 9,
                },
                "position 9 does not exist",
            ),
        ] {
            let desk = ScriptedDesk::new();

            let refusal = perform(&desk, Profile::Full, change).await.unwrap_err();

            assert!(refusal.message.contains(expected), "{}", refusal.message);
            assert!(desk.stopped_before_the_check());
        }
    }

    #[tokio::test]
    async fn the_only_enabled_output_cannot_be_disabled() {
        let desk = ScriptedDesk::new();

        let refusal = perform(
            &desk,
            Profile::Full,
            Change::SetOption {
                key: "output.DP-1.enabled".to_owned(),
                value: json!(false),
            },
        )
        .await
        .unwrap_err();

        assert!(
            refusal.message.contains("your only enabled output"),
            "{}",
            refusal.message
        );
        assert!(desk.stopped_before_the_check());
    }

    async fn prepared(change: Change) -> PreparedChange {
        let desk = ScriptedDesk::new();
        perform(&desk, Profile::Full, change).await.unwrap();
        desk.asked.into_inner().unwrap().remove(0)
    }

    #[tokio::test]
    async fn allowing_config_changes_keeps_the_backup_choice_but_risky_changes_still_ask() {
        let approvals = Approvals::<PreparedChange>::default();
        let yes_to_all = ScriptedDialog::new(Script::Answers(
            json!({"apply": true, "backup": false, "allow_rest_of_session": true}),
        ));
        let gap = || {
            prepared(Change::SetOption {
                key: "layout.gap".to_owned(),
                value: json!(12),
            })
        };
        let backups_kept = Mutex::new(Vec::new());
        let write = |_: &PreparedChange, KeepBackup(kept): KeepBackup| {
            backups_kept.lock().unwrap().push(kept);
            Ok("Applied.".to_owned())
        };

        approvals
            .ask_then_finish(&yes_to_all, gap().await, write)
            .await
            .unwrap();
        let unasked = approvals
            .ask_then_finish(&yes_to_all, gap().await, write)
            .await
            .unwrap();
        assert_eq!(yes_to_all.times_asked(), 1);
        assert!(unasked.starts_with("Applied without asking"), "{unasked}");

        let new_mod_key = Change::SetOption {
            key: "general.mod_key".to_owned(),
            value: json!("Alt"),
        };
        for risky in [keybind_spawn(), new_mod_key] {
            approvals
                .ask_then_finish(&yes_to_all, prepared(risky).await, write)
                .await
                .unwrap();
        }
        assert_eq!(yes_to_all.times_asked(), 3);
        assert_eq!(*backups_kept.lock().unwrap(), [false; 4]);
    }

    #[tokio::test]
    async fn an_unapproved_change_repeats_its_preview() {
        let refusal = Approvals::<PreparedChange>::default()
            .ask_then_finish(
                &ScriptedDialog::new(Script::NeverAnswers),
                prepared(keybind_spawn()).await,
                |_, _| panic!("nothing may be written without a yes"),
            )
            .await
            .unwrap_err()
            .to_string();

        assert!(
            refusal.starts_with(
                "The user did not answer within 10 minutes, so nothing was written.\nBind Mod+T"
            ),
            "{refusal}"
        );
    }
}
