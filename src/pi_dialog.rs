use crate::harness::{
    SERVER_BINARY, SERVER_NAME, pi_agent_folder, pi_approval_dialog_in, pi_config_in, pi_servers_in,
};
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SHIPPED_DIALOG: &str = include_str!("../integrations/pi/umbriel-approval.ts");
const INSTALL_ARGUMENTS: [&str; 3] = ["install", "pi", "--only-extension"];

#[derive(Debug, PartialEq, Eq)]
enum Problem {
    Missing,
    Outdated,
    ServerNamedDifferently(String),
}

fn runs_umbriel_mcp(server: &serde_json::Value) -> bool {
    let arguments = server["args"].as_array().into_iter().flatten();
    std::iter::once(&server["command"])
        .chain(arguments)
        .filter_map(serde_json::Value::as_str)
        .any(|word| {
            Path::new(word)
                .file_name()
                .is_some_and(|name| name == SERVER_BINARY)
        })
}

fn is_enabled(server: &serde_json::Value) -> bool {
    server["enabled"] != false
}

fn problem_in(agent_folder: &Path) -> Option<Problem> {
    let mut servers = pi_servers_in(agent_folder)?;
    servers.retain(|_, server| is_enabled(server));
    if !servers.contains_key(SERVER_NAME) {
        return servers
            .iter()
            .find(|(_, server)| runs_umbriel_mcp(server))
            .map(|(name, _)| Problem::ServerNamedDifferently(name.clone()));
    }
    match std::fs::read_to_string(pi_approval_dialog_in(agent_folder)) {
        Ok(installed) if installed == SHIPPED_DIALOG => None,
        Ok(_) => Some(Problem::Outdated),
        Err(_) => Some(Problem::Missing),
    }
}

fn install_command() -> String {
    format!("{SERVER_BINARY} {}", INSTALL_ARGUMENTS.join(" "))
}

fn advice_about(problem: &Problem, agent_folder: &Path) -> String {
    let install = install_command();
    match problem {
        Problem::Missing => format!(
            "pi's approval dialog for umbriel-mcp is not installed, so pi asks you in the chat \
             instead. Run `{install}`, then restart pi. Ignore this if you skipped it on purpose."
        ),
        Problem::Outdated => format!(
            "pi's approval dialog for umbriel-mcp differs from the one in this version. Run \
             `{install}`, then restart pi."
        ),
        Problem::ServerNamedDifferently(name) => format!(
            "pi's approval dialog only works when the server is named \"{SERVER_NAME}\", but {} \
             names it \"{name}\", so pi asks you in the chat instead. Rename it there, run \
             `{install}`, then restart pi.",
            pi_config_in(agent_folder).display()
        ),
    }
}

pub fn advice() -> Option<String> {
    let agent_folder = pi_agent_folder()?;
    problem_in(&agent_folder).map(|problem| advice_about(&problem, &agent_folder))
}

fn runs_under_sudo() -> bool {
    std::env::var_os("SUDO_USER").is_some()
}

pub fn refresh_or_advise(executable: &Path) -> Option<String> {
    if runs_under_sudo() {
        return Some(format!(
            "If you use pi, also run `{}` without sudo and restart pi, so its approval dialog \
             matches this version.",
            install_command()
        ));
    }
    let agent_folder = pi_agent_folder()?;
    let was_installed = pi_approval_dialog_in(&agent_folder).is_file();
    let is_registered = pi_servers_in(&agent_folder)?.contains_key(SERVER_NAME);
    if !was_installed || !is_registered {
        return advice();
    }
    let report = report_of_installing_with(executable)
        .unwrap_or_else(|reason| format!("pi's approval dialog could not be refreshed: {reason}"));
    (!report.is_empty()).then_some(report)
}

fn report_of_installing_with(executable: &Path) -> Result<String, String> {
    let output = Command::new(executable)
        .args(INSTALL_ARGUMENTS)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let printed = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if output.status.success() {
        Ok(printed(&output.stdout))
    } else {
        Err(printed(&output.stderr))
    }
}

fn keep_as_backup(dialog: &Path) -> Result<PathBuf> {
    let backup = dialog.with_extension("ts.bak");
    std::fs::rename(dialog, &backup)
        .map_err(|error| anyhow!("cannot keep the old {}: {error}", dialog.display()))?;
    Ok(backup)
}

pub fn install() -> Result<String> {
    let agent_folder =
        pi_agent_folder().ok_or_else(|| anyhow!("cannot find pi's folder: HOME is not set"))?;
    let target = pi_approval_dialog_in(&agent_folder);
    let existing = std::fs::read_to_string(&target).ok();
    if existing.as_deref() == Some(SHIPPED_DIALOG) {
        return Ok(format!(
            "pi's approval dialog for umbriel-mcp is already installed at {}.",
            target.display()
        ));
    }
    if let Some(folder) = target.parent() {
        std::fs::create_dir_all(folder)
            .map_err(|error| anyhow!("cannot create {}: {error}", folder.display()))?;
    }
    let kept = match existing {
        Some(_) => format!(
            " The previous copy is saved as {}.",
            keep_as_backup(&target)?.display()
        ),
        None => String::new(),
    };
    std::fs::write(&target, SHIPPED_DIALOG)
        .map_err(|error| anyhow!("cannot write {}: {error}", target.display()))?;
    Ok(format!(
        "Installed pi's approval dialog for umbriel-mcp at {}: config changes, program launches \
         and what to capture are asked in a pi dialog the model cannot answer. Restart pi to use \
         it. Skip it with --no-extension.{kept}",
        target.display()
    ))
}
