mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use support::scratch_directory;

struct Desk {
    home: PathBuf,
    programs: PathBuf,
    codex_home: Option<PathBuf>,
}

impl Desk {
    fn new() -> Desk {
        Desk {
            home: scratch_directory("round-trip-home"),
            programs: scratch_directory("round-trip-programs"),
            codex_home: None,
        }
    }

    fn with_harness_cli(self, name: &str, script: &str) -> Desk {
        let path = self.programs.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    fn with_folder_of(self, file: &str) -> Desk {
        std::fs::create_dir_all(self.home.join(file).parent().unwrap()).unwrap();
        self
    }

    fn run(&self, arguments: &[&str]) -> String {
        let (succeeded, printed) = self.run_to_the_end(arguments);
        assert!(succeeded, "{arguments:?}: {printed}");
        printed
    }

    fn run_to_the_end(&self, arguments: &[&str]) -> (bool, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = Command::new(env!("CARGO_BIN_EXE_umbriel-mcp"))
            .args(arguments)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("PATH", &self.programs)
            .env_remove("PI_CODING_AGENT_DIR")
            .env_remove("CODEX_HOME")
            .envs(self.codex_home.iter().map(|folder| ("CODEX_HOME", folder)))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&[stdout, stderr].concat()).into_owned();
        (status.success(), printed)
    }

    fn uninstall(&self) -> String {
        self.run(&["uninstall", "--yes", "--keep-binary"])
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.home.join(file)).unwrap()
    }
}

fn snippet_in(printed: &str) -> &str {
    let start = printed.find("{\n").expect("a printed snippet");
    let end = printed.rfind("\n}\n").expect("the end of the snippet") + 2;
    &printed[start..end]
}

fn assert_registered_then_removed(desk: &Desk, file: &str, owner: &str) {
    assert!(desk.read(file).contains("umbriel-mcp"));

    let printed = desk.uninstall();

    assert!(
        printed.contains(&format!("Removed umbriel from {owner}")),
        "{printed}"
    );
    assert!(!desk.read(file).contains("umbriel"), "{}", desk.read(file));
}

fn assert_a_printed_snippet_is_removed(harness: &str, file: &str, owner: &str) {
    let desk = Desk::new().with_folder_of(file);
    let printed = desk.run(&["install", harness]);
    let target: &Path = &desk.home.join(file);
    std::fs::write(target, snippet_in(&printed)).unwrap();

    assert_registered_then_removed(&desk, file, owner);
}

#[test]
fn pi_is_registered_and_then_removed() {
    let desk = Desk::new()
        .with_folder_of(".pi/agent/mcp.json")
        .with_harness_cli(
            "pi",
            r#"printf '{"mcpServers": {"%s": {"command": "%s"}}}' "$3" "$9" > "$HOME/.pi/agent/mcp.json""#,
        );
    desk.run(&["install", "pi"]);
    let dialog = desk.home.join(".pi/agent/extensions/umbriel-approval.ts");
    assert!(dialog.is_file());

    assert_registered_then_removed(&desk, ".pi/agent/mcp.json", "pi");

    assert!(!dialog.exists());
}

#[test]
fn claude_code_is_registered_and_then_removed() {
    let desk = Desk::new().with_harness_cli(
        "claude",
        r#"case "$2" in
  add) printf '%s' "$7" > "$HOME/claude-server";;
  get) read -r command < "$HOME/claude-server" || [ -n "$command" ] || exit 1; printf 'Command: %s\n' "$command";;
  remove) : > "$HOME/claude-server";;
esac"#,
    );
    desk.run(&["install", "claude-code"]);

    assert_registered_then_removed(&desk, "claude-server", "Claude Code");
}

const CODEX_WITH_THE_SERVER_DISABLED: &str = r#"config="$HOME/.codex/config.toml"
case "$2" in
  add) printf '[mcp_servers.%s]\ncommand = "%s"\nenabled = false\n' "$3" "$5" > "$config";;
  get) read -r table < "$config" || exit 1
    if [ "$4" = --json ]; then printf '{"command": "umbriel-mcp"}\n'; else echo 'umbriel (disabled)'; fi;;
  remove) : > "$config";;
esac"#;

#[test]
fn codex_is_registered_and_then_removed_even_when_disabled() {
    let file = ".codex/config.toml";
    let desk = Desk::new()
        .with_folder_of(file)
        .with_harness_cli("codex", CODEX_WITH_THE_SERVER_DISABLED);
    desk.run(&["install", "codex"]);

    assert_registered_then_removed(&desk, file, "Codex");
}

fn codex_snippet_in(printed: &str) -> &str {
    let start = printed
        .find("[mcp_servers.umbriel]")
        .expect("a printed table");
    printed[start..].split("\n\n").next().unwrap()
}

#[test]
fn without_the_codex_cli_the_config_is_printed_and_uninstall_names_what_to_remove() {
    for (codex_home, file) in [
        (None, ".codex/config.toml"),
        (Some("codex-elsewhere"), "codex-elsewhere/config.toml"),
    ] {
        let mut desk = Desk::new().with_folder_of(file);
        desk.codex_home = codex_home.map(|folder| desk.home.join(folder));
        let printed = desk.run(&["install", "codex", "--profile", "no-exec"]);
        let snippet = codex_snippet_in(&printed);
        let config: toml_edit::DocumentMut = snippet.parse().unwrap();
        let server = &config["mcp_servers"]["umbriel"];
        assert!(
            server["command"].as_str().unwrap().contains("umbriel-mcp"),
            "{printed}"
        );
        assert_eq!(server["args"].as_array().unwrap().len(), 2, "{printed}");
        std::fs::write(desk.home.join(file), snippet).unwrap();

        let (succeeded, printed) = desk.run_to_the_end(&["uninstall", "--keep-binary"]);

        assert!(!succeeded, "{printed}");
        assert!(printed.contains(file), "{printed}");
        assert!(
            printed.contains("remove the [mcp_servers.umbriel] table by hand"),
            "{printed}"
        );
        assert_eq!(desk.read(file), snippet);
    }
}

#[test]
fn the_codex_table_is_named_even_when_removing_the_rest_is_not_confirmed() {
    let codex = ".codex/config.toml";
    let cursor = ".cursor/mcp.json";
    let desk = Desk::new().with_folder_of(codex).with_folder_of(cursor);
    let table = "[mcp_servers.umbriel]\ncommand = \"umbriel-mcp\"\n";
    std::fs::write(desk.home.join(codex), table).unwrap();
    let servers = r#"{"mcpServers": {"umbriel": {"command": "umbriel-mcp"}}}"#;
    std::fs::write(desk.home.join(cursor), servers).unwrap();

    let (_, printed) = desk.run_to_the_end(&["uninstall", "--keep-binary"]);

    assert!(printed.contains("Nothing was changed"), "{printed}");
    assert!(
        printed.contains("remove the [mcp_servers.umbriel] table by hand"),
        "{printed}"
    );
}

#[test]
fn vscode_is_registered_and_then_removed() {
    let file = ".config/Code/User/mcp.json";
    let desk = Desk::new().with_folder_of(file).with_harness_cli(
        "code",
        r#"printf '{"servers": {"umbriel": %s}}' "$2" > "$HOME/.config/Code/User/mcp.json""#,
    );
    desk.run(&["install", "vscode"]);

    assert_registered_then_removed(&desk, file, "VS Code");
}

#[test]
fn the_opencode_snippet_is_removed_again() {
    assert_a_printed_snippet_is_removed("opencode", ".config/opencode/opencode.json", "opencode");
}

#[test]
fn the_cursor_snippet_is_removed_again() {
    assert_a_printed_snippet_is_removed("cursor", ".cursor/mcp.json", "Cursor");
}

#[test]
fn the_zed_snippet_is_removed_again() {
    assert_a_printed_snippet_is_removed("zed", ".config/zed/settings.json", "Zed");
}
