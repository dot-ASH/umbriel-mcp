use crate::harness::{
    Capability, Harness, Registration, SERVER_BINARY, Snippet, pi_agent_folder,
    pi_approval_dialog_in,
};
use crate::profile::Profile;
use anyhow::{Result, anyhow};
use std::process::{Command, ExitCode};

fn is_on_path(program: &str) -> bool {
    crate::doctor::is_on_path(program)
}

fn server_command_for_registration() -> String {
    if is_on_path(SERVER_BINARY) {
        return SERVER_BINARY.to_owned();
    }
    std::env::current_exe()
        .ok()
        .and_then(|path| path.to_str().map(str::to_owned))
        .unwrap_or_else(|| SERVER_BINARY.to_owned())
}

fn manual_command(program: &str, arguments: &[String]) -> String {
    let quoted: Vec<String> = arguments
        .iter()
        .map(|argument| format!("'{}'", argument.replace('\'', "'\\''")))
        .collect();
    format!("{program} {}", quoted.join(" "))
}

fn print_snippet(snippet: &Snippet, reason: Option<String>) {
    if let Some(reason) = reason {
        println!("{reason}\n");
    }
    println!(
        "Add this to {}:\n\n{}\n\n{}",
        snippet.file, snippet.text, snippet.follow_up
    );
    println!("umbriel-mcp does not edit this file for you.");
}

pub fn help_lists_subcommand(help: &str, subcommand: &str) -> bool {
    help.lines().any(|line| {
        line.trim_start()
            .strip_prefix(subcommand)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    })
}

fn supports(program: &str, capability: &Capability) -> bool {
    Command::new(program)
        .args(capability.help_arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map(|output| {
            let help =
                String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
            help_lists_subcommand(&help, capability.subcommand)
        })
        .unwrap_or(false)
}

fn execute(registration: Registration) -> Result<()> {
    let (program, arguments, follow_up, capability, fallback, remove_existing) = match registration
    {
        Registration::Snippet(snippet) => {
            print_snippet(&snippet, None);
            return Ok(());
        }
        Registration::Delegate {
            program,
            arguments,
            follow_up,
            capability,
            fallback,
            remove_existing,
        } => (
            program,
            arguments,
            follow_up,
            capability,
            fallback,
            remove_existing,
        ),
    };
    if !is_on_path(program) {
        return match fallback {
            Some(snippet) => {
                print_snippet(
                    &snippet,
                    Some(format!(
                        "`{program}` was not found on PATH, so it could not register umbriel."
                    )),
                );
                Ok(())
            }
            None => Err(anyhow!(
                "`{program}` was not found on PATH, so nothing was registered. \
                 Install it, or run this yourself later:\n  {}",
                manual_command(program, &arguments)
            )),
        };
    }
    if let (Some(capability), Some(snippet)) = (&capability, &fallback)
        && !supports(program, capability)
    {
        print_snippet(
            snippet,
            Some(format!(
                "This `{program}` has no `{} {}` command, so it could not register umbriel.",
                capability.help_arguments[0], capability.subcommand
            )),
        );
        return Ok(());
    }
    if let Some(removal) = &remove_existing {
        let _ = Command::new(program)
            .args(removal)
            .stdin(std::process::Stdio::null())
            .output();
    }
    let status = Command::new(program)
        .args(&arguments)
        .status()
        .map_err(|error| anyhow!("could not run `{program}`: {error}"))?;
    if !status.success() {
        return Err(anyhow!(
            "`{program}` exited with {status}; registration was not completed"
        ));
    }
    println!("Registered umbriel with {program}.\n{follow_up}");
    Ok(())
}

pub const PI_APPROVAL_EXTENSION: &str = include_str!("../integrations/pi/umbriel-approval.ts");
fn install_pi_approval_dialog() -> Result<String> {
    let agent_folder =
        pi_agent_folder().ok_or_else(|| anyhow!("cannot find pi's folder: HOME is not set"))?;
    let target = pi_approval_dialog_in(&agent_folder);
    let existing = std::fs::read_to_string(&target).ok();
    if existing.as_deref() == Some(PI_APPROVAL_EXTENSION) {
        return Ok(format!(
            "pi's approval dialog for umbriel-mcp is already installed at {}.",
            target.display()
        ));
    }
    let folder = agent_folder.join("extensions");
    std::fs::create_dir_all(&folder)
        .map_err(|error| anyhow!("cannot create {}: {error}", folder.display()))?;
    let mut kept = String::new();
    if existing.is_some() {
        let backup = target.with_extension("ts.bak");
        std::fs::rename(&target, &backup)
            .map_err(|error| anyhow!("cannot keep the old {}: {error}", target.display()))?;
        kept = format!(" The previous copy is saved as {}.", backup.display());
    }
    std::fs::write(&target, PI_APPROVAL_EXTENSION)
        .map_err(|error| anyhow!("cannot write {}: {error}", target.display()))?;
    Ok(format!(
        "Installed pi's approval dialog for umbriel-mcp at {}: config changes and program \
         launches are confirmed in a pi dialog the model cannot answer. Skip it with \
         --no-extension.{kept}",
        target.display()
    ))
}

pub fn run(harness: Harness, profile: Option<Profile>, with_extension: bool) -> ExitCode {
    let registration = harness.registration(profile, &server_command_for_registration());
    let registered = execute(registration);
    let registered = match registered {
        Ok(()) if harness == Harness::Pi && with_extension => install_pi_approval_dialog()
            .map(|report| println!("{report}"))
            .map_err(|error| anyhow!("umbriel was registered, but {error:#}")),
        other => other,
    };
    match registered {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::help_lists_subcommand;

    #[test]
    fn a_help_listing_is_read_for_real_subcommands_only() {
        let help =
            "Commands:\n  list       List servers\n  add <name>  Add a server\n  addons  x\n";
        assert!(help_lists_subcommand(help, "add"));
        assert!(help_lists_subcommand("  add\n", "add"));
        assert!(!help_lists_subcommand(
            "Commands:\n  list\n  addons\n",
            "add"
        ));
        assert!(!help_lists_subcommand("Use this to add things\n", "add"));
    }
}
