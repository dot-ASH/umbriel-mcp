use crate::actions::{
    CompositorAction, file_name_of, quoted_for_the_shell, split_words, words_for_command_line,
};
use crate::approval::{Consent, Request, Wording, approval_window_in_minutes};
use crate::checked_actions::{LiveUmbriel, Opened, Sending, Umbriel, window_opened_by};
use crate::installed_apps::{InstalledApp, InstalledApps, Lookup};
use anyhow::{Result, anyhow};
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

#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    App { app: InstalledApp, command: String },
    Command(String),
    Action(String),
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    OpenWithoutAsking(Launch),
    Ask(Launch),
}

fn web_address(text: &str) -> Option<&str> {
    let text = text.trim();
    let scheme_length = ["https://", "http://"]
        .into_iter()
        .find(|scheme| {
            text.get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        })?
        .len();
    let has_a_host = text[scheme_length..].starts_with(|first: char| !"/?#".contains(first));
    let is_one_word = !text
        .chars()
        .any(|character| character.is_whitespace() || character.is_control());
    (has_a_host && is_one_word).then_some(text)
}

fn choices_among(apps: &[&InstalledApp]) -> String {
    apps.iter()
        .map(|app| app.describe())
        .collect::<Vec<_>>()
        .join(", ")
}

fn several_apps_named(name: &str, apps: &[&InstalledApp]) -> String {
    format!(
        "several installed apps are called {name:?}, so nothing was opened: {}. Call again with \
         the id in brackets as the command.",
        choices_among(apps)
    )
}

fn app_and_address_in(command: &str) -> Option<(String, String)> {
    let mut words = split_words(command).ok()?;
    let address = web_address(&words.pop()?)?.to_owned();
    Some((words.join(" "), address))
}

fn open_or_ask(app: &InstalledApp, address: Option<&str>) -> Decision {
    let may_open = match address {
        Some(address) => app.is_browser && web_address(address).is_some(),
        None => true,
    };
    let launch = Launch::App {
        app: app.clone(),
        command: app.command(address),
    };
    if may_open && !app.gives_a_command_line {
        Decision::OpenWithoutAsking(launch)
    } else {
        Decision::Ask(launch)
    }
}

fn ask_to_open_with_xdg_open(address: &str) -> Decision {
    Decision::Ask(Launch::Command(format!(
        "xdg-open {}",
        quoted_for_the_shell(address)
    )))
}

fn open_in_the_default_browser(apps: &InstalledApps, address: &str) -> Result<Decision, String> {
    match apps.default_browser() {
        Lookup::Found(browser) => Ok(open_or_ask(browser, Some(address))),
        Lookup::Several(browsers) => Err(format!(
            "no default browser is set, so nothing was opened. Call again with one of these \
             browsers' ids as the command: {}.",
            choices_among(&browsers)
        )),
        Lookup::NotFound => Ok(ask_to_open_with_xdg_open(address)),
    }
}

fn decide_for_app_named(
    apps: &InstalledApps,
    name: &str,
    address: Option<&str>,
) -> Option<Result<Decision, String>> {
    match apps.named(name) {
        Lookup::Found(app) => Some(Ok(open_or_ask(app, address))),
        Lookup::Several(several) => Some(Err(several_apps_named(name, &several))),
        Lookup::NotFound => None,
    }
}

fn decide_for_address(apps: &InstalledApps, address: &str) -> Result<Decision, String> {
    if web_address(address).is_some() {
        open_in_the_default_browser(apps, address)
    } else {
        Ok(ask_to_open_with_xdg_open(address))
    }
}

fn decide_for_command(apps: &InstalledApps, command: &str) -> Result<Decision, String> {
    let ask = || Ok(Decision::Ask(Launch::Command(command.to_owned())));
    if let Some(decision) = decide_for_app_named(apps, command, None) {
        return decision;
    }
    match app_and_address_in(command) {
        Some((name, address)) if name.is_empty() => open_in_the_default_browser(apps, &address),
        Some((name, address)) => {
            decide_for_app_named(apps, &name, Some(&address)).unwrap_or_else(ask)
        }
        None => ask(),
    }
}

fn trimmed_unless_blank(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

pub fn decide(
    apps: &InstalledApps,
    command: Option<&str>,
    url: Option<&str>,
) -> Result<Decision, String> {
    match (trimmed_unless_blank(command), trimmed_unless_blank(url)) {
        (None, None) => Err("nothing to start: give a command, a url or both".to_owned()),
        (None, Some(url)) => decide_for_address(apps, url),
        (Some(command), None) => decide_for_command(apps, command),
        (Some(command), Some(url)) => decide_for_app_named(apps, command, Some(url))
            .unwrap_or_else(|| {
                Ok(Decision::Ask(Launch::Command(format!(
                    "{command} {}",
                    quoted_for_the_shell(url)
                ))))
            }),
    }
}

pub fn decide_action(apps: &InstalledApps, action: &str) -> Result<Decision, String> {
    let words = words_for_command_line(action).map_err(|error| format!("{error:#}"))?;
    let ask_as_written = Decision::Ask(Launch::Action(action.to_owned()));
    let [name, command] = words.as_slice() else {
        return Ok(ask_as_written);
    };
    if name != "spawn" || command.trim().is_empty() {
        return Ok(ask_as_written);
    }
    Ok(match decide(apps, Some(command), None)? {
        Decision::Ask(Launch::Command(unchanged)) if unchanged == command.trim() => ask_as_written,
        decision => decision,
    })
}

impl Launch {
    pub fn program(&self) -> &str {
        match self {
            Launch::App { command, .. } => command,
            Launch::Command(command) => command.trim(),
            Launch::Action(action) => action.trim(),
        }
    }

    fn names_its_windows_may_use(&self) -> Vec<String> {
        let command = match self {
            Launch::App { app, .. } => return app.names_its_windows_may_use(),
            Launch::Command(command) => command.clone(),
            Launch::Action(action) => words_for_command_line(action)
                .ok()
                .and_then(|words| words.get(1).cloned())
                .unwrap_or_default(),
        };
        split_words(&command)
            .ok()
            .and_then(|words| {
                words
                    .first()
                    .map(|program| file_name_of(program).to_owned())
            })
            .into_iter()
            .collect()
    }

    fn started_message(&self) -> String {
        match self {
            Launch::App { app, command } => format!("Started {} with {command:?}.", app.describe()),
            _ => format!("Started {:?}.", self.program()),
        }
    }

    fn why_there_may_be_no_window(&self) -> &'static str {
        match self {
            Launch::App { app, .. } if app.runs_in_terminal => {
                "it runs inside a terminal, so start it as an argument of one instead"
            }
            _ => {
                "it may have used a window that was already open, still be starting, or have none; \
                 see list_windows"
            }
        }
    }

    fn start_on(&self, umbriel: &impl Umbriel) -> Result<String> {
        let action;
        let sending = match self {
            Launch::App { command, .. } | Launch::Command(command) => {
                action = CompositorAction::spawn(command);
                Sending::Typed(&action)
            }
            Launch::Action(text) => Sending::AsWritten(text),
        };
        let opened = window_opened_by(umbriel, sending, &self.names_its_windows_may_use())
            .map_err(|reason| anyhow!(reason))?;
        let started = self.started_message();
        Ok(match opened {
            Opened::Recognised(window) => format!("{started} It opened {}.", window.describe()),
            Opened::Unrecognised(windows) => format!(
                "{started} New since then, though umbriel-mcp cannot tell whether this program \
                 opened it: {}.",
                windows
                    .iter()
                    .map(|window| window.describe())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Opened::Nothing { waited_seconds } => format!(
                "{started} No new window appeared within {waited_seconds} seconds: {}.",
                self.why_there_may_be_no_window()
            ),
            Opened::NotChecked => {
                format!("{started} Umbriel did not list its windows, so look for the new one.")
            }
        })
    }
}

pub fn start(launch: &Launch, _: ()) -> Result<String> {
    tokio::task::block_in_place(|| launch.start_on(&LiveUmbriel))
}

pub fn open_without_asking(launch: &Launch) -> Result<String> {
    start(launch, ()).map(|report| {
        format!("{report} The user was not asked, because this only opens an installed app.")
    })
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

    fn done_without_asking(&self, report: String) -> String {
        format!(
            "{report} It was started without asking, because the user allowed starting programs \
             for the rest of this session."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Launch, decide, decide_action};
    use crate::installed_apps::InstalledApps;

    fn installed_apps() -> InstalledApps {
        let entry = |id: &str, name: &str, exec: &str, more: &str| {
            (
                id.to_owned(),
                format!("[Desktop Entry]\nName={name}\nExec={exec}\n{more}\n"),
            )
        };
        let browser = "Categories=WebBrowser;\nMimeType=x-scheme-handler/https;";
        InstalledApps::from_entries(
            &[
                entry("zen", "Zen Browser", "/opt/zen/zen-bin %u", browser),
                entry("firefox", "Firefox", "/usr/lib/firefox/firefox %u", browser),
                entry("mpv", "mpv Media Player", "mpv -- %U", ""),
                entry("kitty", "kitty", "kitty", "Categories=TerminalEmulator;"),
                entry("btop", "btop++", "btop", "Terminal=true"),
                entry("notes-a", "Notes", "notes-a", ""),
                entry("notes-b", "Notes", "notes-b", ""),
            ],
            &["zen".to_owned()],
            &["umbriel".to_owned()],
        )
    }

    fn outcome(command: Option<&str>, url: Option<&str>) -> String {
        described(decide(&installed_apps(), command, url))
    }

    fn described(decision: Result<Decision, String>) -> String {
        match decision {
            Ok(Decision::OpenWithoutAsking(launch)) => format!("opens {}", launch.program()),
            Ok(Decision::Ask(launch)) => format!("asks {}", launch.program()),
            Err(reason) => format!("refuses {reason}"),
        }
    }

    #[test]
    fn installed_apps_and_web_pages_in_browsers_open_without_asking() {
        for (command, url, expected) in [
            (Some("Firefox"), None, "opens /usr/lib/firefox/firefox"),
            (Some("mpv"), None, "opens mpv --"),
            (
                None,
                Some("https://x.org/?q=cats&b=1"),
                "opens /opt/zen/zen-bin 'https://x.org/?q=cats&b=1'",
            ),
            (
                Some("https://x.org"),
                None,
                "opens /opt/zen/zen-bin https://x.org",
            ),
            (
                Some("firefox"),
                Some("HTTP://x.org"),
                "opens /usr/lib/firefox/firefox HTTP://x.org",
            ),
            (
                Some("firefox \"https://x.org/?q=a&b\""),
                None,
                "opens /usr/lib/firefox/firefox 'https://x.org/?q=a&b'",
            ),
            (
                Some("zen browser https://x.org/$(id);reboot"),
                None,
                "opens /opt/zen/zen-bin 'https://x.org/$(id);reboot'",
            ),
        ] {
            assert_eq!(outcome(command, url), expected, "{command:?} {url:?}");
        }
    }

    #[test]
    fn everything_else_asks_and_shows_what_would_run() {
        for (command, url, expected) in [
            (Some("kitty"), None, "asks kitty"),
            (Some("btop"), None, "asks btop"),
            (Some("kitty -e id"), None, "asks kitty -e id"),
            (Some("sh -c 'firefox'"), None, "asks sh -c 'firefox'"),
            (
                Some("firefox --profile x"),
                None,
                "asks firefox --profile x",
            ),
            (Some("firefox; reboot"), None, "asks firefox; reboot"),
            (
                Some("firefox --profile /x https://x.org"),
                None,
                "asks firefox --profile /x https://x.org",
            ),
            (
                Some("firefox https://x.org; reboot"),
                None,
                "asks firefox https://x.org; reboot",
            ),
            (
                Some("firefox /etc/passwd"),
                None,
                "asks firefox /etc/passwd",
            ),
            (
                Some("mpv"),
                Some("https://x.org"),
                "asks mpv -- https://x.org",
            ),
            (
                Some("firefox"),
                Some("file:///etc/passwd"),
                "asks /usr/lib/firefox/firefox file:///etc/passwd",
            ),
            (
                Some("firefox"),
                Some("--profile"),
                "asks /usr/lib/firefox/firefox --profile",
            ),
            (
                Some("firefox"),
                Some("https://x.org\nreboot"),
                "asks /usr/lib/firefox/firefox 'https://x.org\nreboot'",
            ),
            (
                Some("curl"),
                Some("https://x.org/;id"),
                "asks curl 'https://x.org/;id'",
            ),
            (None, Some("mailto:a@b.c"), "asks xdg-open mailto:a@b.c"),
            (None, Some("https:///x"), "asks xdg-open https:///x"),
        ] {
            assert_eq!(outcome(command, url), expected, "{command:?} {url:?}");
        }
    }

    #[test]
    fn a_name_several_apps_share_opens_nothing_and_lists_them() {
        let refused = outcome(Some("notes"), None);

        assert!(refused.starts_with("refuses"), "{refused}");
        assert!(refused.contains("nothing was opened"), "{refused}");
        assert!(
            refused.contains("Notes (notes-a), Notes (notes-b)"),
            "{refused}"
        );
        assert!(outcome(None, None).contains("nothing to start"));
    }

    #[test]
    fn a_spawn_action_follows_the_same_rules_and_asks_as_written() {
        let decided = |action: &str| described(decide_action(&installed_apps(), action));

        for action in ["spawn firefox", "spawn:firefox", "'spawn' firefox"] {
            assert_eq!(
                decided(action),
                "opens /usr/lib/firefox/firefox",
                "{action}"
            );
        }
        for action in [
            "spawn",
            "spawn sh -c 'firefox'",
            "spawn-later:firefox",
            "Spawn:firefox",
        ] {
            assert_eq!(
                decide_action(&installed_apps(), action),
                Ok(Decision::Ask(Launch::Action(action.to_owned()))),
                "{action}"
            );
        }
        assert_eq!(decided("spawn kitty"), "asks kitty");

        let nothing_installed = InstalledApps::from_entries(&[], &[], &[]);
        assert_eq!(
            described(decide_action(
                &nothing_installed,
                "spawn https://x.org/$(id)"
            )),
            "asks xdg-open 'https://x.org/$(id)'"
        );
    }
}
