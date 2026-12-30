use crate::profile::Profile;
use clap::ValueEnum;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use toml_edit::{Array, DocumentMut, Item, Table};

pub const SERVER_NAME: &str = "umbriel";
pub const SERVER_BINARY: &str = "umbriel-mcp";
pub const SERVER_SUMMARY: &str = "Inspect and control this desktop's windows, workspaces, monitors, input, screen and clipboard (Umbriel Wayland compositor).";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Harness {
    Pi,
    ClaudeCode,
    Codex,
    Hermes,
    Vscode,
    Opencode,
    Cursor,
    Zed,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Snippet {
    pub file: &'static str,
    pub text: String,
    pub follow_up: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Capability {
    pub help_arguments: &'static [&'static str],
    pub subcommand: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AfterAdding {
    pub saved_according_to: &'static OwnCli,
    pub dialogs: &'static DialogSwitch,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.0, self.1, self.2)
    }
}

fn version_from_word(word: &str) -> Option<Version> {
    let numbers: Vec<u32> = word
        .strip_prefix('v')
        .unwrap_or(word)
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    match numbers[..] {
        [major, minor, patch] => Some(Version(major, minor, patch)),
        _ => None,
    }
}

pub fn first_version_in(text: &str) -> Option<Version> {
    text.split_whitespace().find_map(version_from_word)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Approvals {
    InTheDialog,
    InTheChat,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DialogSwitch {
    pub version_arguments: &'static [&'static str],
    pub first_version_showing_dialogs: Version,
    pub setting: &'static str,
}

impl DialogSwitch {
    pub fn approvals_for(&self, version_text: &str) -> Approvals {
        match first_version_in(version_text) {
            Some(version) if version >= self.first_version_showing_dialogs => {
                Approvals::InTheDialog
            }
            _ => Approvals::InTheChat,
        }
    }

    pub fn setting_for(&self, approvals: Approvals) -> Vec<&'static str> {
        let enabled = match approvals {
            Approvals::InTheDialog => "true",
            Approvals::InTheChat => "false",
        };
        vec!["config", "set", self.setting, enabled]
    }

    pub fn report(&self, owner: &str, program: &str, approvals: Approvals) -> String {
        match approvals {
            Approvals::InTheDialog => format!(
                "This {owner} shows umbriel-mcp's approval dialogs, so they are on. If approvals are \
                 refused without asking you, for example in a chat gateway, turn them off with:\n  \
                 {program} {}",
                self.setting_for(Approvals::InTheChat).join(" ")
            ),
            Approvals::InTheChat => format!(
                "{owner}'s approval dialogs need {owner} {} or newer, so they are turned off for \
                 umbriel and the agent asks you in the chat instead. After updating {owner}, run \
                 `umbriel-mcp install {program}` again.",
                self.first_version_showing_dialogs
            ),
        }
    }

    pub fn problem_when_not_set(&self, owner: &str, approvals: Approvals) -> String {
        match approvals {
            Approvals::InTheDialog => format!(
                "{owner}'s approval dialogs could not be turned on for umbriel, so the agent may ask you in the chat instead"
            ),
            Approvals::InTheChat => format!(
                "{owner}'s own approval dialog could not be turned off for umbriel, so approvals would be refused without asking you"
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Registration {
    Delegate {
        program: &'static str,
        arguments: Vec<String>,
        follow_up: &'static str,
        capability: Option<Capability>,
        fallback: Option<Snippet>,
        remove_existing: Option<Vec<String>>,
        after_adding: Option<&'static AfterAdding>,
    },
    Snippet(Snippet),
}

impl Registration {
    #[cfg(test)]
    fn delegated_arguments(self) -> (&'static str, Vec<String>) {
        match self {
            Registration::Delegate {
                program, arguments, ..
            } => (program, arguments),
            Registration::Snippet(_) => panic!("expected a delegated registration"),
        }
    }
}

fn server_arguments(profile: Option<Profile>) -> Vec<String> {
    match profile {
        Some(profile) => vec!["--profile".to_owned(), profile.to_string()],
        None => Vec::new(),
    }
}

fn server_invocation(profile: Option<Profile>, server_command: &str) -> Vec<String> {
    std::iter::once(server_command.to_owned())
        .chain(server_arguments(profile))
        .collect()
}

fn pretty(value: serde_json::Value) -> String {
    serde_json::to_string_pretty(&value).expect("snippet is serializable")
}

fn codex_config_text(profile: Option<Profile>, server_command: &str) -> String {
    let mut server = Table::new();
    server["command"] = toml_edit::value(server_command);
    server["args"] = toml_edit::value(Array::from_iter(server_arguments(profile)));
    let mut servers = Table::new();
    servers.set_implicit(true);
    servers.insert(SERVER_NAME, Item::Table(server));
    let mut config = DocumentMut::new();
    config.insert(CODEX_SERVERS_KEY, Item::Table(servers));
    config.to_string().trim_end().to_owned()
}

fn hermes_config_text(profile: Option<Profile>, server_command: &str) -> String {
    let command = json!(server_command);
    let arguments = json!(server_arguments(profile));
    format!(
        "{HERMES_SERVERS_KEY}:\n  {SERVER_NAME}:\n    command: {command}\n    args: {arguments}\n    \
         elicitation:\n      enabled: false"
    )
}

const CODEX_SERVERS_KEY: &str = "mcp_servers";
const HERMES_SERVERS_KEY: &str = "mcp_servers";
const OPENCODE_SERVERS_KEY: &str = "mcp";
const CURSOR_SERVERS_KEY: &str = "mcpServers";
const PI_SERVERS_KEY: &str = "mcpServers";
const VSCODE_SERVERS_KEY: &str = "servers";
const ZED_SERVERS_KEY: &str = "context_servers";
const PI_APPROVAL_EXTENSION_FILE: &str = "umbriel-approval.ts";

pub struct Folders {
    pub home: PathBuf,
    pub config_home: PathBuf,
}

pub struct ConfigFile {
    pub owner: &'static str,
    pub path: PathBuf,
    pub servers_key: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OwnCli {
    pub owner: &'static str,
    pub program: &'static str,
    pub lookup: &'static [&'static str],
    pub removal: &'static [&'static str],
    pub advice_when_still_listed: &'static str,
}

impl OwnCli {
    pub fn lists_umbriel_mcp(&self) -> bool {
        Command::new(self.program)
            .args(self.lookup)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains(SERVER_BINARY)
            })
    }
}

const CLAUDE_CLI: OwnCli = OwnCli {
    owner: "Claude Code",
    program: "claude",
    lookup: &["mcp", "get", SERVER_NAME],
    removal: &["mcp", "remove", "--scope", "user", SERVER_NAME],
    advice_when_still_listed: "probably in a project or local scope; remove it by hand with `claude mcp remove umbriel`.",
};

const CODEX_CLI: OwnCli = OwnCli {
    owner: "Codex",
    program: "codex",
    lookup: &["mcp", "get", SERVER_NAME, "--json"],
    removal: &["mcp", "remove", SERVER_NAME],
    advice_when_still_listed: "probably from a project's .codex/config.toml; remove the [mcp_servers.umbriel] table there by hand.",
};

const HERMES_CLI: OwnCli = OwnCli {
    owner: "Hermes",
    program: "hermes",
    lookup: &["config", "get", "mcp_servers.umbriel"],
    removal: &["mcp", "remove", SERVER_NAME],
    advice_when_still_listed: "so remove it by hand with `hermes mcp remove umbriel`.",
};

const HERMES_DIALOGS: DialogSwitch = DialogSwitch {
    version_arguments: &["--version"],
    first_version_showing_dialogs: Version(1, 1, 2),
    setting: "mcp_servers.umbriel.elicitation.enabled",
};

const HERMES_DIALOGS_BY_VERSION: AfterAdding = AfterAdding {
    saved_according_to: &HERMES_CLI,
    dialogs: &HERMES_DIALOGS,
};

#[derive(Clone, Copy)]
pub enum ConfigFormat {
    Toml,
    Yaml,
}

pub struct ConfigEditedByHand {
    pub file: ConfigFile,
    pub format: ConfigFormat,
}

pub enum WhereRegistered {
    InFiles(Vec<ConfigFile>),
    InItsOwnCli {
        cli: OwnCli,
        config: Option<ConfigEditedByHand>,
    },
}

impl Harness {
    pub fn where_registered(self, folders: &Folders) -> WhereRegistered {
        let Folders { home, config_home } = folders;
        let files = |owner, servers_key, paths: Vec<PathBuf>| {
            WhereRegistered::InFiles(
                paths
                    .into_iter()
                    .map(|path| ConfigFile {
                        owner,
                        path,
                        servers_key,
                    })
                    .collect(),
            )
        };
        match self {
            Harness::Pi => files(
                "pi",
                PI_SERVERS_KEY,
                every_pi_agent_folder()
                    .iter()
                    .map(|folder| pi_config_in(folder))
                    .collect(),
            ),
            Harness::ClaudeCode => WhereRegistered::InItsOwnCli {
                cli: CLAUDE_CLI,
                config: None,
            },
            Harness::Codex => WhereRegistered::InItsOwnCli {
                cli: CODEX_CLI,
                config: Some(ConfigEditedByHand {
                    file: ConfigFile {
                        owner: CODEX_CLI.owner,
                        path: codex_folder(home).join("config.toml"),
                        servers_key: CODEX_SERVERS_KEY,
                    },
                    format: ConfigFormat::Toml,
                }),
            },
            Harness::Hermes => WhereRegistered::InItsOwnCli {
                cli: HERMES_CLI,
                config: Some(ConfigEditedByHand {
                    file: ConfigFile {
                        owner: HERMES_CLI.owner,
                        path: hermes_folder(home).join("config.yaml"),
                        servers_key: HERMES_SERVERS_KEY,
                    },
                    format: ConfigFormat::Yaml,
                }),
            },
            Harness::Vscode => files(
                "VS Code",
                VSCODE_SERVERS_KEY,
                ["Code", "Code - OSS", "VSCodium"]
                    .map(|editor| config_home.join(editor).join("User/mcp.json"))
                    .to_vec(),
            ),
            Harness::Opencode => files(
                "opencode",
                OPENCODE_SERVERS_KEY,
                ["opencode.json", "opencode.jsonc", "config.json"]
                    .map(|name| config_home.join("opencode").join(name))
                    .to_vec(),
            ),
            Harness::Cursor => files(
                "Cursor",
                CURSOR_SERVERS_KEY,
                vec![home.join(".cursor/mcp.json")],
            ),
            Harness::Zed => files(
                "Zed",
                ZED_SERVERS_KEY,
                vec![config_home.join("zed/settings.json")],
            ),
        }
    }

    pub fn registration(self, profile: Option<Profile>, server_command: &str) -> Registration {
        let invocation = server_invocation(profile, server_command);
        let words = |prefix: &[&str]| -> Vec<String> {
            prefix
                .iter()
                .map(|word| (*word).to_owned())
                .chain(invocation.clone())
                .collect()
        };
        match self {
            Harness::Pi => Registration::Delegate {
                program: "pi",
                arguments: words(&[
                    "mcp",
                    "add",
                    SERVER_NAME,
                    "--exposure",
                    "direct",
                    "--description",
                    SERVER_SUMMARY,
                    "--",
                ]),
                follow_up: "Start a new pi session; the tools are exposed directly to the model.",
                capability: None,
                fallback: None,
                remove_existing: None,
                after_adding: None,
            },
            Harness::ClaudeCode => Registration::Delegate {
                program: "claude",
                arguments: words(&["mcp", "add", "--scope", "user", SERVER_NAME, "--"]),
                follow_up: "Start a new Claude Code session and check `/mcp` lists umbriel.",
                capability: None,
                fallback: None,
                remove_existing: Some(removal_with(&CLAUDE_CLI)),
                after_adding: None,
            },
            Harness::Codex => Registration::Delegate {
                program: CODEX_CLI.program,
                arguments: words(&["mcp", "add", SERVER_NAME, "--"]),
                follow_up: "Start a new Codex session and check `/mcp` lists umbriel.",
                capability: None,
                fallback: Some(Snippet {
                    file: "~/.codex/config.toml (or config.toml in $CODEX_HOME)",
                    text: codex_config_text(profile, server_command),
                    follow_up: "If the file already has an [mcp_servers.umbriel] table, replace it. Then restart Codex.",
                }),
                remove_existing: None,
                after_adding: None,
            },
            Harness::Hermes => Registration::Delegate {
                program: HERMES_CLI.program,
                arguments: hermes_add_arguments(profile, server_command),
                follow_up: "Start a new Hermes session.",
                capability: None,
                fallback: Some(Snippet {
                    file: "~/.hermes/config.yaml (or config.yaml in $HERMES_HOME)",
                    text: hermes_config_text(profile, server_command),
                    follow_up: "If the file already has \"mcp_servers\", put the \"umbriel\" entry inside it. On Hermes 1.1.2 or newer, set \"enabled: true\" to get umbriel-mcp's approval dialogs instead of being asked in the chat. Then start a new Hermes session.",
                }),
                remove_existing: Some(removal_with(&HERMES_CLI)),
                after_adding: Some(&HERMES_DIALOGS_BY_VERSION),
            },
            Harness::Vscode => Registration::Delegate {
                program: "code",
                arguments: vec![
                    "--add-mcp".to_owned(),
                    json!({
                        "name": SERVER_NAME,
                        "command": server_command,
                        "args": server_arguments(profile),
                    })
                    .to_string(),
                ],
                follow_up: "Reload the VS Code window and start the server from the MCP servers list.",
                capability: None,
                fallback: None,
                remove_existing: None,
                after_adding: None,
            },
            Harness::Opencode => Registration::Delegate {
                program: "opencode",
                arguments: words(&["mcp", "add", SERVER_NAME, "--"]),
                follow_up: "Restart opencode; `opencode mcp list` should show umbriel.",
                capability: None,
                fallback: Some(Snippet {
                    file: "opencode.json (project) or ~/.config/opencode/opencode.json",
                    text: pretty(json!({
                        "$schema": "https://opencode.ai/config.json",
                        OPENCODE_SERVERS_KEY: { SERVER_NAME: {
                            "type": "local",
                            "command": invocation,
                            "enabled": true,
                        }},
                    })),
                    follow_up: "Merge the \"umbriel\" entry into the file's \"mcp\" object, then restart opencode.",
                }),
                remove_existing: None,
                after_adding: None,
            },
            Harness::Cursor => Registration::Delegate {
                program: "cursor-agent",
                arguments: words(&["mcp", "add", SERVER_NAME, "--"]),
                follow_up: "Restart Cursor and enable umbriel under Cursor Settings > MCP if it is not already on.",
                capability: Some(Capability {
                    help_arguments: &["mcp", "--help"],
                    subcommand: "add",
                }),
                fallback: Some(Snippet {
                    file: "~/.cursor/mcp.json (all projects) or .cursor/mcp.json (one project)",
                    text: pretty(json!({
                        CURSOR_SERVERS_KEY: { SERVER_NAME: {
                            "command": server_command,
                            "args": server_arguments(profile),
                        }},
                    })),
                    follow_up: "Merge the \"umbriel\" entry into \"mcpServers\", then enable it under Cursor Settings > MCP.",
                }),
                remove_existing: None,
                after_adding: None,
            },
            Harness::Zed => Registration::Snippet(Snippet {
                file: "Zed settings.json (open it with the `zed: open settings` command)",
                text: pretty(json!({
                    ZED_SERVERS_KEY: { SERVER_NAME: {
                        "command": server_command,
                        "args": server_arguments(profile),
                    }},
                })),
                follow_up: "Merge the \"umbriel\" entry into \"context_servers\"; keep \"args\" even when empty or Zed rejects the whole file.",
            }),
        }
    }
}

fn removal_with(cli: &OwnCli) -> Vec<String> {
    cli.removal.iter().map(|word| (*word).to_owned()).collect()
}

fn hermes_add_arguments(profile: Option<Profile>, server_command: &str) -> Vec<String> {
    let mut arguments: Vec<String> = ["mcp", "add", SERVER_NAME, "--command", server_command]
        .map(str::to_owned)
        .to_vec();
    let server_arguments = server_arguments(profile);
    if !server_arguments.is_empty() {
        arguments.push("--args".to_owned());
        arguments.extend(server_arguments);
    }
    arguments
}

fn folder_named_by(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
}

fn codex_folder(home: &Path) -> PathBuf {
    folder_named_by("CODEX_HOME").unwrap_or_else(|| home.join(".codex"))
}

fn hermes_folder(home: &Path) -> PathBuf {
    folder_named_by("HERMES_HOME").unwrap_or_else(|| home.join(".hermes"))
}

fn home_folder() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn with_home_for_tilde(folder: PathBuf) -> Option<PathBuf> {
    match folder.strip_prefix("~") {
        Ok(inside_home) => Some(home_folder()?.join(inside_home)),
        Err(_) => Some(folder),
    }
}

fn default_pi_agent_folder() -> Option<PathBuf> {
    Some(home_folder()?.join(".pi/agent"))
}

pub fn pi_agent_folder() -> Option<PathBuf> {
    match std::env::var_os("PI_CODING_AGENT_DIR").filter(|folder| !folder.is_empty()) {
        Some(folder) => with_home_for_tilde(PathBuf::from(folder)),
        None => default_pi_agent_folder(),
    }
}

fn are_the_same_folder(one: &Path, other: &Path) -> bool {
    one == other
        || matches!(
            (std::fs::canonicalize(one), std::fs::canonicalize(other)),
            (Ok(one), Ok(other)) if one == other
        )
}

fn every_pi_agent_folder() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = pi_agent_folder().into_iter().collect();
    if let Some(default) = default_pi_agent_folder()
        && !folders
            .iter()
            .any(|folder| are_the_same_folder(folder, &default))
    {
        folders.push(default);
    }
    folders
}

pub fn pi_approval_dialog_in(agent_folder: &Path) -> PathBuf {
    agent_folder
        .join("extensions")
        .join(PI_APPROVAL_EXTENSION_FILE)
}

pub fn pi_config_in(agent_folder: &Path) -> PathBuf {
    agent_folder.join("mcp.json")
}

pub fn pi_servers_in(agent_folder: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let text = std::fs::read_to_string(pi_config_in(agent_folder)).ok()?;
    let config: serde_json::Value =
        jsonc_parser::parse_to_serde_value(&text, &jsonc_parser::ParseOptions::default()).ok()?;
    config[PI_SERVERS_KEY].as_object().cloned()
}

pub fn pi_approval_dialogs() -> Vec<PathBuf> {
    every_pi_agent_folder()
        .iter()
        .map(|folder| pi_approval_dialog_in(folder))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Approvals, Folders, HERMES_DIALOGS, Harness, Registration, SERVER_SUMMARY, Snippet,
        WhereRegistered, codex_config_text, hermes_config_text,
    };
    use crate::profile::Profile;
    use serde_json::{Value, json};
    use toml_edit::DocumentMut;

    fn delegated(harness: Harness, profile: Option<Profile>) -> (&'static str, Vec<String>) {
        match harness.registration(profile, "umbriel-mcp") {
            Registration::Delegate {
                program, arguments, ..
            } => (program, arguments),
            other => panic!("{harness:?} should delegate, got {other:?}"),
        }
    }

    fn snippet(harness: Harness, profile: Option<Profile>) -> (&'static str, Value) {
        let snippet = match harness.registration(profile, "umbriel-mcp") {
            Registration::Snippet(snippet)
            | Registration::Delegate {
                fallback: Some(snippet),
                ..
            } => snippet,
            other => panic!("{harness:?} has no snippet, got {other:?}"),
        };
        let Snippet { file, text, .. } = snippet;
        (
            file,
            serde_json::from_str(&text).expect("snippet is valid JSON"),
        )
    }

    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_owned()).collect()
    }

    #[test]
    fn pi_is_registered_with_direct_exposure_so_tools_reach_the_model() {
        let (program, arguments) = delegated(Harness::Pi, None);
        assert_eq!(program, "pi");
        assert_eq!(
            arguments,
            strings(&[
                "mcp",
                "add",
                "umbriel",
                "--exposure",
                "direct",
                "--description",
                SERVER_SUMMARY,
                "--",
                "umbriel-mcp"
            ])
        );
        assert!(SERVER_SUMMARY.contains("this desktop"));
    }

    #[test]
    fn claude_code_is_registered_for_the_user_across_projects() {
        let (program, arguments) = delegated(Harness::ClaudeCode, None);
        assert_eq!(program, "claude");
        assert_eq!(
            arguments,
            strings(&[
                "mcp",
                "add",
                "--scope",
                "user",
                "umbriel",
                "--",
                "umbriel-mcp"
            ])
        );
    }

    #[test]
    fn codex_is_registered_through_its_own_cli() {
        let (program, arguments) = delegated(Harness::Codex, None);
        assert_eq!(program, "codex");
        assert_eq!(
            arguments,
            strings(&["mcp", "add", "umbriel", "--", "umbriel-mcp"])
        );

        let (_, with_profile) = delegated(Harness::Codex, Some(Profile::NoExec));
        assert_eq!(
            with_profile[3..],
            strings(&["--", "umbriel-mcp", "--profile", "no-exec"])
        );
    }

    #[test]
    fn the_codex_snippet_is_toml_with_the_command_and_profile_quoted() {
        assert_eq!(
            codex_config_text(None, "umbriel-mcp"),
            "[mcp_servers.umbriel]\ncommand = \"umbriel-mcp\"\nargs = []"
        );

        let config: DocumentMut = codex_config_text(Some(Profile::NoExec), "/o\"dd\\/umbriel-mcp")
            .parse()
            .unwrap();
        let server = &config["mcp_servers"]["umbriel"];
        assert_eq!(server["command"].as_str(), Some("/o\"dd\\/umbriel-mcp"));
        let arguments: Vec<_> = server["args"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|argument| argument.as_str())
            .collect();
        assert_eq!(arguments, ["--profile", "no-exec"]);
    }

    #[test]
    fn hermes_gets_the_command_and_its_arguments_as_separate_options() {
        let (program, arguments) = delegated(Harness::Hermes, None);
        assert_eq!(program, "hermes");
        assert_eq!(
            arguments,
            strings(&["mcp", "add", "umbriel", "--command", "umbriel-mcp"])
        );

        let (_, with_profile) = delegated(Harness::Hermes, Some(Profile::NoExec));
        assert_eq!(
            with_profile[4..],
            strings(&["umbriel-mcp", "--args", "--profile", "no-exec"])
        );
    }

    #[test]
    fn the_hermes_snippet_turns_its_dialog_off_and_quotes_the_command() {
        assert_eq!(
            hermes_config_text(Some(Profile::NoExec), "/o\"dd: #/umbriel-mcp"),
            r#"mcp_servers:
  umbriel:
    command: "/o\"dd: #/umbriel-mcp"
    args: ["--profile","no-exec"]
    elicitation:
      enabled: false"#
        );
    }

    #[test]
    fn hermes_dialogs_stay_on_from_the_first_version_that_shows_them() {
        let approvals = |text: &str| HERMES_DIALOGS.approvals_for(text);
        assert_eq!(
            approvals("Hermes Agent v1.1.2 (2026.9.24) · stable · local d8778557d325"),
            Approvals::InTheDialog
        );
        assert_eq!(approvals("Hermes Agent v2.0.0"), Approvals::InTheDialog);
        assert_eq!(approvals("Hermes Agent v1.1.1"), Approvals::InTheChat);
        assert_eq!(approvals("Hermes Agent 0.18.2"), Approvals::InTheChat);
        assert_eq!(approvals("(2026.9.24) unknown"), Approvals::InTheChat);
        assert_eq!(approvals(""), Approvals::InTheChat);
    }

    #[test]
    fn the_hermes_snippet_names_the_first_version_with_dialogs() {
        let Registration::Delegate {
            fallback: Some(snippet),
            ..
        } = Harness::Hermes.registration(None, "umbriel-mcp")
        else {
            panic!("Hermes falls back to a snippet");
        };
        let first = HERMES_DIALOGS.first_version_showing_dialogs.to_string();
        assert!(snippet.follow_up.contains(&first), "{}", snippet.follow_up);
    }

    #[test]
    fn vscode_receives_the_server_definition_as_json() {
        let (program, arguments) = delegated(Harness::Vscode, None);
        assert_eq!(program, "code");
        assert_eq!(arguments[0], "--add-mcp");
        let definition: Value = serde_json::from_str(&arguments[1]).unwrap();
        assert_eq!(
            definition,
            json!({"name":"umbriel","command":"umbriel-mcp","args":[]})
        );
        assert_eq!(arguments.len(), 2);
    }

    #[test]
    fn a_profile_is_passed_through_only_when_requested() {
        let (_, without) = delegated(Harness::Pi, None);
        assert!(!without.contains(&"--profile".to_owned()));

        let (_, with) = delegated(Harness::Pi, Some(Profile::ReadOnly));
        assert_eq!(
            with[with.len() - 3..],
            strings(&["umbriel-mcp", "--profile", "read-only"])
        );

        let (_, claude) = delegated(Harness::ClaudeCode, Some(Profile::NoExec));
        assert_eq!(
            claude[claude.len() - 3..],
            strings(&["umbriel-mcp", "--profile", "no-exec"])
        );

        let (_, code) = delegated(Harness::Vscode, Some(Profile::NoExec));
        let definition: Value = serde_json::from_str(&code[1]).unwrap();
        assert_eq!(definition["args"], json!(["--profile", "no-exec"]));
    }

    #[test]
    fn an_explicit_full_profile_is_passed_through_too() {
        let (_, arguments) = delegated(Harness::Pi, Some(Profile::Full));
        assert_eq!(
            arguments[arguments.len() - 2..],
            strings(&["--profile", "full"])
        );
    }

    #[test]
    fn opencode_snippet_uses_its_local_server_format() {
        let (file, config) = snippet(Harness::Opencode, None);
        assert!(file.contains("opencode"), "{file}");
        assert_eq!(
            config["mcp"]["umbriel"],
            json!({"type":"local","command":["umbriel-mcp"],"enabled":true})
        );
    }

    #[test]
    fn opencode_command_is_one_array_including_the_profile_flag() {
        let (_, config) = snippet(Harness::Opencode, Some(Profile::NoExec));
        assert_eq!(
            config["mcp"]["umbriel"]["command"],
            json!(["umbriel-mcp", "--profile", "no-exec"])
        );
    }

    #[test]
    fn cursor_snippet_uses_mcp_servers() {
        let (file, config) = snippet(Harness::Cursor, None);
        assert!(file.contains(".cursor/mcp.json"), "{file}");
        assert_eq!(
            config["mcpServers"]["umbriel"],
            json!({"command":"umbriel-mcp","args":[]})
        );
    }

    #[test]
    fn zed_snippet_always_has_an_explicit_empty_argument_list() {
        let (file, config) = snippet(Harness::Zed, None);
        assert!(file.contains("zed"), "{file}");
        let server = &config["context_servers"]["umbriel"];
        assert_eq!(server["command"], json!("umbriel-mcp"));
        assert_eq!(server["args"], json!([]));
    }

    #[test]
    fn zed_snippet_carries_the_profile_in_args() {
        let (_, config) = snippet(Harness::Zed, Some(Profile::ReadOnly));
        assert_eq!(
            config["context_servers"]["umbriel"]["args"],
            json!(["--profile", "read-only"])
        );
    }

    #[test]
    fn a_custom_server_command_path_is_used_everywhere() {
        let Registration::Snippet(Snippet { text, .. }) =
            Harness::Zed.registration(None, "/opt/tools/umbriel-mcp")
        else {
            panic!("zed prints a snippet");
        };
        assert!(text.contains("/opt/tools/umbriel-mcp"));
        let (_, arguments) = delegated(Harness::Opencode, None);
        assert_eq!(arguments.last().map(String::as_str), Some("umbriel-mcp"));
        let (_, arguments) = Harness::Opencode
            .registration(None, "/opt/tools/umbriel-mcp")
            .delegated_arguments();
        assert_eq!(
            arguments.last().map(String::as_str),
            Some("/opt/tools/umbriel-mcp")
        );
    }

    #[test]
    fn every_registration_tells_the_user_what_to_do_next() {
        for harness in [
            Harness::Pi,
            Harness::ClaudeCode,
            Harness::Codex,
            Harness::Hermes,
            Harness::Vscode,
            Harness::Opencode,
            Harness::Cursor,
            Harness::Zed,
        ] {
            let follow_up = match harness.registration(None, "umbriel-mcp") {
                Registration::Delegate { follow_up, .. }
                | Registration::Snippet(Snippet { follow_up, .. }) => follow_up,
            };
            assert!(follow_up.len() > 10, "{harness:?} needs a follow-up step");
        }
    }

    #[test]
    fn opencode_is_registered_through_its_own_cli() {
        let (program, arguments) = delegated(Harness::Opencode, None);
        assert_eq!(program, "opencode");
        assert_eq!(
            arguments,
            strings(&["mcp", "add", "umbriel", "--", "umbriel-mcp"])
        );

        let (_, with_profile) = delegated(Harness::Opencode, Some(Profile::NoExec));
        assert_eq!(
            with_profile,
            strings(&[
                "mcp",
                "add",
                "umbriel",
                "--",
                "umbriel-mcp",
                "--profile",
                "no-exec"
            ])
        );
    }

    #[test]
    fn cursor_is_registered_through_cursor_agent_only_when_it_offers_mcp_add() {
        let registration = Harness::Cursor.registration(None, "umbriel-mcp");
        let Registration::Delegate {
            program,
            arguments,
            capability: Some(capability),
            fallback: Some(_),
            ..
        } = registration
        else {
            panic!("cursor should delegate with a capability check and a fallback");
        };
        assert_eq!(program, "cursor-agent");
        assert_eq!(
            arguments,
            strings(&["mcp", "add", "umbriel", "--", "umbriel-mcp"])
        );
        assert_eq!(capability.help_arguments, ["mcp", "--help"]);
        assert_eq!(capability.subcommand, "add");
    }

    #[test]
    fn harnesses_that_are_their_own_cli_have_no_snippet_fallback() {
        for harness in [Harness::Pi, Harness::ClaudeCode, Harness::Vscode] {
            assert!(matches!(
                harness.registration(None, "umbriel-mcp"),
                Registration::Delegate { fallback: None, .. }
            ));
        }
    }

    #[test]
    fn claude_code_replaces_an_existing_registration_instead_of_failing() {
        let Registration::Delegate {
            remove_existing, ..
        } = Harness::ClaudeCode.registration(None, "umbriel-mcp")
        else {
            panic!("claude code delegates");
        };
        assert_eq!(
            remove_existing,
            Some(strings(&["mcp", "remove", "--scope", "user", "umbriel"]))
        );
    }

    #[test]
    fn harnesses_whose_add_already_replaces_skip_the_removal() {
        for harness in [
            Harness::Pi,
            Harness::Opencode,
            Harness::Vscode,
            Harness::Cursor,
        ] {
            assert!(
                matches!(
                    harness.registration(None, "umbriel-mcp"),
                    Registration::Delegate {
                        remove_existing: None,
                        ..
                    }
                ),
                "{harness:?}"
            );
        }
    }

    #[test]
    fn every_printed_snippet_puts_the_server_under_the_key_uninstall_looks_for() {
        let folders = Folders {
            home: "/home/u".into(),
            config_home: "/home/u/.config".into(),
        };
        for harness in [Harness::Opencode, Harness::Cursor, Harness::Zed] {
            let (_, config) = snippet(harness, None);
            let WhereRegistered::InFiles(files) = harness.where_registered(&folders) else {
                panic!("{harness:?} keeps its servers in files");
            };
            for file in files {
                assert!(
                    config[file.servers_key]["umbriel"].is_object(),
                    "{harness:?}: {config}"
                );
            }
        }
    }
}
