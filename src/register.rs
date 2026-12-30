use crate::harness::{AfterAdding, Capability, Harness, Registration, SERVER_BINARY, Snippet};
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

fn version_reported_by(program: &str, version_arguments: &[&str]) -> String {
    Command::new(program)
        .args(version_arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map(|output| {
            String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
        })
        .unwrap_or_default()
}

fn finish(program: &str, after_adding: &AfterAdding) -> Result<String> {
    if !after_adding.saved_according_to.lists_umbriel_mcp() {
        return Err(anyhow!(
            "{} did not save umbriel, so it is not registered now, even if it was before. Run \
             this again in a terminal and accept the tools when it asks.",
            after_adding.saved_according_to.owner
        ));
    }
    let owner = after_adding.saved_according_to.owner;
    let dialogs = after_adding.dialogs;
    let approvals = dialogs.approvals_for(&version_reported_by(program, dialogs.version_arguments));
    let setting = dialogs.setting_for(approvals);
    let was_set = Command::new(program)
        .args(&setting)
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|output| output.status.success());
    if !was_set {
        return Err(anyhow!(
            "umbriel was registered, but {}. Run this yourself:\n  {program} {}",
            dialogs.problem_when_not_set(owner, approvals),
            setting.join(" ")
        ));
    }
    Ok(dialogs.report(owner, program, approvals))
}

fn execute(registration: Registration) -> Result<()> {
    let (program, arguments, follow_up, capability, fallback, remove_existing, after_adding) =
        match registration {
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
                after_adding,
            } => (
                program,
                arguments,
                follow_up,
                capability,
                fallback,
                remove_existing,
                after_adding,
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
    let note_after_adding = match after_adding {
        Some(after_adding) => Some(finish(program, after_adding)?),
        None => None,
    };
    println!("Registered umbriel with {program}.\n{follow_up}");
    if let Some(note) = note_after_adding {
        println!("{note}");
    }
    Ok(())
}

pub enum PiDialog {
    WithTheServer,
    Skipped,
    Only,
}

pub fn run(harness: Harness, profile: Option<Profile>, dialog: PiDialog) -> ExitCode {
    if let PiDialog::Only = dialog {
        return exit_code_reporting_errors(match harness {
            Harness::Pi => crate::pi_dialog::install().map(|report| println!("{report}")),
            _ => Err(anyhow!("--only-extension is only for pi")),
        });
    }
    let registration = harness.registration(profile, &server_command_for_registration());
    let registered = execute(registration);
    let registered = match registered {
        Ok(()) if harness == Harness::Pi && matches!(dialog, PiDialog::WithTheServer) => {
            crate::pi_dialog::install()
                .map(|report| println!("{report}"))
                .map_err(|error| anyhow!("umbriel was registered, but {error:#}"))
        }
        other => other,
    };
    exit_code_reporting_errors(registered)
}

fn exit_code_reporting_errors(outcome: Result<()>) -> ExitCode {
    match outcome {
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
