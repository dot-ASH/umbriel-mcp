use anyhow::{Result, anyhow};
use serde_json::{Map, Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct CompositorAction {
    name: String,
    fields: Map<String, Value>,
    legacy_argument: Option<String>,
}

fn workspace_field(workspace: &str) -> Value {
    let workspace = workspace.trim();
    match workspace.parse::<u64>() {
        Ok(position) if !workspace.is_empty() => json!(position),
        _ => json!(workspace),
    }
}

impl CompositorAction {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            fields: Map::new(),
            legacy_argument: None,
        }
    }

    fn with(mut self, field: &str, value: Value, legacy_argument: String) -> Self {
        self.fields.insert(field.to_owned(), value);
        self.legacy_argument = Some(legacy_argument);
        self
    }

    pub fn plain(name: &str) -> Self {
        Self::new(name)
    }

    pub fn on_workspace(name: &str, workspace: &str, output: Option<&str>) -> Self {
        let legacy = match output {
            Some(output) => format!("{}/{output}", workspace.trim()),
            None => workspace.trim().to_owned(),
        };
        let mut action = Self::new(name).with("workspace", workspace_field(workspace), legacy);
        if let Some(output) = output {
            action.fields.insert("output".to_owned(), json!(output));
        }
        action
    }

    pub fn on_window(name: &str, window_id: Option<&str>) -> Self {
        match window_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => Self::new(name).with("window", json!(id), id.to_owned()),
            None => Self::new(name),
        }
    }

    pub fn by_delta(name: &str, delta: f64) -> Self {
        Self::new(name).with("delta", json!(delta), delta.to_string())
    }

    pub fn set_layout(mode: &str) -> Self {
        let mode = mode.trim().to_lowercase();
        let typed = if mode == "floating" {
            "stacking"
        } else {
            &mode
        };
        let legacy = if mode == "stacking" {
            "floating"
        } else {
            &mode
        };
        Self::new("workspace-set-layout").with("layout", json!(typed), legacy.to_owned())
    }

    pub fn spawn(command: &str) -> Self {
        Self::new("spawn").with("command", json!(command), command.to_owned())
    }

    pub fn typed_request(&self) -> Value {
        let mut request = Map::new();
        request.insert("cmd".to_owned(), json!("action"));
        request.insert("action".to_owned(), json!(self.name));
        request.extend(self.fields.clone());
        Value::Object(request)
    }

    pub fn summary(&self) -> String {
        let mut words = vec![self.name.clone()];
        for (field, value) in &self.fields {
            let value = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            if field == "output" {
                words.push("--output".to_owned());
            }
            words.push(value);
        }
        words.join(" ")
    }

    pub fn legacy_text(&self) -> String {
        match &self.legacy_argument {
            Some(argument) => format!("{}:{argument}", self.name),
            None => self.name.clone(),
        }
    }
}

pub fn quoted_for_the_shell(word: &str) -> String {
    let needs_no_quotes = !word.is_empty()
        && word
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-./=:,@+%".contains(character));
    if needs_no_quotes {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

pub fn file_name_of(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

pub fn split_words(text: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some(open), close) if close == open => quote = None,
            (Some('"') | None, '\\') => {
                let escaped = characters
                    .next()
                    .ok_or_else(|| anyhow!("the action ends with a lone backslash"))?;
                current.push(escaped);
                in_word = true;
            }
            (Some(_), other) => current.push(other),
            (None, '\'' | '"') => {
                quote = Some(character);
                in_word = true;
            }
            (None, blank) if blank.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            (None, other) => {
                current.push(other);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return Err(anyhow!("the action has an unclosed quote"));
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

const WORKSPACE_SELECTING_ACTIONS: &[&str] = &[
    "workspace-switch",
    "window-move-to-workspace",
    "window-move-to-workspace-silent",
    "column-move-to-workspace",
];

fn legacy_form(text: &str) -> Option<(&str, &str)> {
    let first_word = text.split_whitespace().next()?;
    let (name, _) = first_word.split_once(':')?;
    let looks_like_an_action_name = name
        .starts_with(|character: char| character.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-');
    looks_like_an_action_name.then(|| (name, &text[name.len() + 1..]))
}

pub fn words_for_command_line(text: &str) -> Result<Vec<String>> {
    let text = text.trim();
    if let Some((name, argument)) = legacy_form(text) {
        let argument = argument.trim();
        let mut words = vec![name.to_owned()];
        match argument.split_once('/') {
            Some((workspace, output)) if WORKSPACE_SELECTING_ACTIONS.contains(&name) => {
                words.extend([
                    workspace.to_owned(),
                    "--output".to_owned(),
                    output.to_owned(),
                ]);
            }
            _ if argument.is_empty() => {}
            _ => words.push(argument.to_owned()),
        }
        return Ok(words);
    }
    if let Some(command) = text
        .strip_prefix("spawn")
        .filter(|rest| rest.starts_with(char::is_whitespace))
    {
        return Ok(vec!["spawn".to_owned(), command.trim().to_owned()]);
    }
    let words = split_words(text)?;
    match words.first() {
        None => Err(anyhow!("the action is empty")),
        Some(name) if name.starts_with('-') => Err(anyhow!(
            "the action must start with an action name, not `{name}`; see list_actions"
        )),
        Some(_) => Ok(words),
    }
}

pub fn action_name(text: &str) -> Result<String> {
    let words = words_for_command_line(text)?;
    let first_word = words.first().expect("at least one word");
    let name = first_word.split(':').next().unwrap_or_default();
    Ok(name.to_ascii_lowercase())
}

pub fn legacy_text_for(text: &str) -> Result<String> {
    let text = text.trim();
    if legacy_form(text).is_some() {
        return Ok(text.to_owned());
    }
    let words = words_for_command_line(text)?;
    let (name, arguments) = words.split_first().expect("at least one word");
    if arguments.is_empty() {
        return Ok(name.clone());
    }
    let mut argument = String::new();
    let mut remaining = arguments.iter();
    while let Some(word) = remaining.next() {
        if word == "--output" {
            let output = remaining
                .next()
                .ok_or_else(|| anyhow!("--output needs an output name after it"))?;
            argument.push('/');
            argument.push_str(output);
        } else {
            if !argument.is_empty() {
                argument.push(' ');
            }
            argument.push_str(word);
        }
    }
    Ok(format!("{name}:{argument}"))
}

fn argument_parts_before_the_window(action_name: &str) -> Option<usize> {
    match action_name {
        "window-focus"
        | "window-focus-warp"
        | "window-close"
        | "window-kill"
        | "window-minimize"
        | "window-toggle-floating"
        | "window-toggle-fullscreen"
        | "screencast-set-window"
        | "effect-border-reset"
        | "effect-border-toggle"
        | "effect-window-reset"
        | "effect-window-toggle" => Some(0),
        "effect-border-cycle"
        | "effect-border-set"
        | "effect-window-cycle"
        | "effect-window-set" => Some(1),
        "window-move-by" => Some(2),
        "window-move-to" => Some(3),
        _ => None,
    }
}

pub fn window_named_in(action: &str) -> Option<String> {
    let words = words_for_command_line(action).ok()?;
    let (name, arguments) = words.split_first()?;
    if let Some(flag) = arguments.iter().position(|word| word == "--window") {
        return arguments.get(flag + 1).cloned();
    }
    let parts_before = argument_parts_before_the_window(name)?;
    arguments
        .first()?
        .splitn(parts_before + 1, '/')
        .nth(parts_before)
        .map(str::to_owned)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ActionWords {
    pub name: String,
    pub argument: Option<String>,
    pub output: Option<String>,
    pub window: Option<String>,
}

impl ActionWords {
    pub fn read(words: &[String]) -> Option<ActionWords> {
        let (name, rest) = words.split_first()?;
        let mut read = ActionWords {
            name: name.clone(),
            ..ActionWords::default()
        };
        let mut rest = rest.iter();
        while let Some(word) = rest.next() {
            match word.as_str() {
                "--output" => read.output = Some(rest.next()?.clone()),
                "--window" => read.window = Some(rest.next()?.clone()),
                flag if flag.starts_with('-') => return None,
                _ if read.argument.is_some() => return None,
                argument => read.argument = Some(argument.to_owned()),
            }
        }
        Some(read)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionWords, CompositorAction, action_name, legacy_text_for, split_words, window_named_in,
        words_for_command_line,
    };
    use serde_json::json;

    #[test]
    fn the_window_an_action_names_is_found_wherever_the_action_puts_it() {
        for action in [
            "window-focus:a",
            "window-focus-warp a",
            "window-close:a",
            "window-kill:a",
            "window-minimize:a",
            "window-toggle-floating a",
            "screencast-set-window:a",
            "effect-border-reset:a",
            "effect-window-toggle:a",
            "effect-border-set:glow/a",
            "effect-window-cycle:/a",
            "window-move-by:-200/0/a",
            "window-move-to:top_left/10/20/a",
            "window-move-to-workspace 4 --window a",
            "window-modify-width-left -0.1 --window a",
            "window-move-by 200 0 --window a",
        ] {
            assert_eq!(window_named_in(action).as_deref(), Some("a"), "{action}");
        }
    }

    #[test]
    fn an_action_on_the_focused_window_or_on_something_else_names_no_window() {
        for action in [
            "window-close",
            "window-close --window",
            "window-move-by:200/0",
            "window-move-to:top_left/10/20",
            "effect-border-set:glow",
            "window-modify-width-left:-0.1",
            "workspace-switch:4/DP-1",
            "window-move-to-workspace:4/DP-1",
            "window-move-to-scratchpad:notes",
            "spawn kitty --window a",
            "",
        ] {
            assert_eq!(window_named_in(action), None, "{action}");
        }
    }

    #[test]
    fn workspace_actions_send_positions_as_numbers_and_names_as_text() {
        let switch = CompositorAction::on_workspace("workspace-switch", "2", Some("DP-1"));
        assert_eq!(
            switch.typed_request(),
            json!({"cmd": "action", "action": "workspace-switch", "workspace": 2, "output": "DP-1"})
        );
        assert_eq!(switch.legacy_text(), "workspace-switch:2/DP-1");
        let named = CompositorAction::on_workspace("workspace-switch", "web", None);
        assert_eq!(named.typed_request()["workspace"], "web");
        assert_eq!(named.legacy_text(), "workspace-switch:web");
    }

    #[test]
    fn window_actions_name_the_window_only_when_given() {
        let focus = CompositorAction::on_window("window-focus", Some("abc"));
        assert_eq!(
            focus.typed_request(),
            json!({"cmd": "action", "action": "window-focus", "window": "abc"})
        );
        assert_eq!(focus.legacy_text(), "window-focus:abc");
        let close = CompositorAction::on_window("window-close", None);
        assert_eq!(
            close.typed_request(),
            json!({"cmd": "action", "action": "window-close"})
        );
        assert_eq!(close.legacy_text(), "window-close");
    }

    #[test]
    fn the_floating_layout_is_called_stacking_by_newer_umbriel() {
        assert_eq!(
            CompositorAction::set_layout("floating").typed_request()["layout"],
            "stacking"
        );
        assert_eq!(
            CompositorAction::set_layout("stacking").legacy_text(),
            "workspace-set-layout:floating"
        );
        assert_eq!(
            CompositorAction::set_layout("dwindle").legacy_text(),
            "workspace-set-layout:dwindle"
        );
    }

    #[test]
    fn deltas_and_commands_keep_their_values() {
        let resize = CompositorAction::by_delta("window-modify-width-left", -0.1);
        assert_eq!(resize.typed_request()["delta"], json!(-0.1));
        assert_eq!(resize.legacy_text(), "window-modify-width-left:-0.1");
        let spawn = CompositorAction::spawn("sh -c 'echo hi'");
        assert_eq!(spawn.typed_request()["command"], "sh -c 'echo hi'");
        assert_eq!(spawn.legacy_text(), "spawn:sh -c 'echo hi'");
    }

    #[test]
    fn words_split_like_config_strings() {
        assert_eq!(
            split_words(r#"workspace-switch 'My web' --output "DP 1" a\ b"#).unwrap(),
            ["workspace-switch", "My web", "--output", "DP 1", "a b"]
        );
        assert!(split_words("workspace-switch 'open").is_err());
    }

    fn words(text: &str) -> Vec<String> {
        words_for_command_line(text).unwrap()
    }

    #[test]
    fn either_syntax_becomes_command_line_words() {
        assert_eq!(
            words("workspace-switch 2 --output DP-1"),
            ["workspace-switch", "2", "--output", "DP-1"]
        );
        assert_eq!(
            words("workspace-switch:2/DP-1"),
            ["workspace-switch", "2", "--output", "DP-1"]
        );
        assert_eq!(words("window-focus:abc"), ["window-focus", "abc"]);
        assert_eq!(words("overview-toggle"), ["overview-toggle"]);
        assert_eq!(words("spawn sh -c 'echo hi'"), ["spawn", "sh -c 'echo hi'"]);
        assert_eq!(words("spawn:kitty --hold"), ["spawn", "kitty --hold"]);
        assert!(words_for_command_line("   ").is_err());
    }

    #[test]
    fn actions_cannot_start_with_an_option_that_hides_the_real_name() {
        for text in ["-- spawn kitty", "--json spawn kitty", "-x:spawn kitty"] {
            assert!(
                words_for_command_line(text).is_err(),
                "{text:?} should be refused"
            );
        }
    }

    #[test]
    fn the_action_name_is_read_after_quotes_and_escapes_are_removed() {
        assert_eq!(action_name("'spawn' kitty").unwrap(), "spawn");
        assert_eq!(action_name("sp\"\"awn kitty").unwrap(), "spawn");
        assert_eq!(action_name("\"SPAWN:kitty\"").unwrap(), "spawn");
        assert_eq!(
            action_name("workspace-switch:2/DP-1").unwrap(),
            "workspace-switch"
        );
    }

    #[test]
    fn either_syntax_becomes_the_older_name_colon_argument_form() {
        assert_eq!(
            legacy_text_for("workspace-switch 2 --output DP-1").unwrap(),
            "workspace-switch:2/DP-1"
        );
        assert_eq!(
            legacy_text_for("window-focus abc").unwrap(),
            "window-focus:abc"
        );
        assert_eq!(
            legacy_text_for("window-focus:abc").unwrap(),
            "window-focus:abc"
        );
        assert_eq!(
            legacy_text_for("overview-toggle").unwrap(),
            "overview-toggle"
        );
        assert_eq!(
            legacy_text_for("spawn kitty --hold").unwrap(),
            "spawn:kitty --hold"
        );
    }

    #[test]
    fn an_actions_words_are_read_into_its_argument_output_and_window() {
        let read = |text: &str| ActionWords::read(&words_for_command_line(text).unwrap());

        assert_eq!(
            read("workspace-switch:4/DP-1"),
            Some(ActionWords {
                name: "workspace-switch".to_owned(),
                argument: Some("4".to_owned()),
                output: Some("DP-1".to_owned()),
                window: None,
            })
        );
        assert_eq!(
            read("window-close --window a").unwrap().window.as_deref(),
            Some("a")
        );
        assert_eq!(read("workspace-switch 4 --wrap"), None);
        assert_eq!(read("window-resize left 0.1"), None);
    }

    #[test]
    fn every_workspace_action_takes_a_workspace_and_output_in_the_older_syntax() {
        for name in [
            "workspace-switch",
            "window-move-to-workspace",
            "window-move-to-workspace-silent",
            "column-move-to-workspace",
        ] {
            assert_eq!(
                words_for_command_line(&format!("{name}:4/DP-1")).unwrap(),
                [name, "4", "--output", "DP-1"],
                "{name}"
            );
        }
    }
}
