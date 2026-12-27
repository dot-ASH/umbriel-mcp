mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use support::scratch_directory;

struct Desk {
    home: PathBuf,
    programs: PathBuf,
}

impl Desk {
    fn new() -> Desk {
        Desk {
            home: scratch_directory("round-trip-home"),
            programs: scratch_directory("round-trip-programs"),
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
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&[stdout, stderr].concat()).into_owned();
        assert!(status.success(), "{arguments:?}: {printed}");
        printed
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
