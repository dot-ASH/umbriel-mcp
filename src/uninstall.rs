use crate::harness::{
    self, ConfigEditedByHand, ConfigFile, ConfigFormat, Folders, Harness, OwnCli, SERVER_BINARY,
    SERVER_NAME, WhereRegistered,
};
use crate::update::{PackageManager, package_manager_of};
use anyhow::{Context, Result, anyhow};
use clap::ValueEnum;
use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstObjectProp, CstRootNode};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use toml_edit::DocumentMut;

#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    Ours,
    SomeoneElses,
    Absent,
    Unreadable(String),
}

fn umbriel_entry(root: &CstRootNode, servers_key: &str) -> Option<CstObjectProp> {
    root.object_value()?
        .object_value(servers_key)?
        .get(SERVER_NAME)
}

fn parse(text: &str) -> std::result::Result<CstRootNode, String> {
    CstRootNode::parse(text, &ParseOptions::default()).map_err(|error| error.to_string())
}

pub fn entry_in(text: &str, servers_key: &str) -> Entry {
    let root = match parse(text) {
        Ok(root) => root,
        Err(error) => return Entry::Unreadable(error),
    };
    match umbriel_entry(&root, servers_key) {
        Some(entry) if entry.to_string().contains(SERVER_BINARY) => Entry::Ours,
        Some(_) => Entry::SomeoneElses,
        None => Entry::Absent,
    }
}

fn toml_entry_in(text: &str, servers_key: &str) -> Entry {
    let config = match text.parse::<DocumentMut>() {
        Ok(config) => config,
        Err(error) => return Entry::Unreadable(error.message().to_owned()),
    };
    match config
        .get(servers_key)
        .and_then(|servers| servers.get(SERVER_NAME))
    {
        Some(entry) if entry.to_string().contains(SERVER_BINARY) => Entry::Ours,
        Some(_) => Entry::SomeoneElses,
        None => Entry::Absent,
    }
}

fn yaml_entry_in(text: &str, servers_key: &str) -> Entry {
    let indentation = |line: &str| line.len() - line.trim_start().len();
    let is_ignored = |line: &str| line.trim().is_empty() || line.trim_start().starts_with('#');
    let lines_inside = |after: &[&str], outer_indentation: usize| -> Vec<String> {
        after
            .iter()
            .filter(|line| !is_ignored(line))
            .take_while(|line| indentation(line) > outer_indentation)
            .map(|line| (*line).to_owned())
            .collect()
    };
    let lines: Vec<&str> = text.lines().collect();
    let Some(start) = lines
        .iter()
        .position(|line| line.trim_end() == format!("{servers_key}:"))
    else {
        return Entry::Absent;
    };
    let servers = lines_inside(&lines[start + 1..], 0);
    let servers: Vec<&str> = servers.iter().map(String::as_str).collect();
    let Some(entry) = servers
        .iter()
        .position(|line| line.trim() == format!("{SERVER_NAME}:"))
    else {
        return Entry::Absent;
    };
    let is_ours = lines_inside(&servers[entry + 1..], indentation(servers[entry]))
        .iter()
        .any(|line| line.contains(SERVER_BINARY));
    if is_ours {
        Entry::Ours
    } else {
        Entry::SomeoneElses
    }
}

pub fn without_entry(text: &str, servers_key: &str) -> Result<String> {
    let root = parse(text).map_err(|error| anyhow!(error))?;
    umbriel_entry(&root, servers_key)
        .ok_or_else(|| anyhow!("the umbriel entry is gone"))?
        .remove();
    Ok(root.to_string())
}

fn write_in_place(path: &Path, text: &str) -> Result<()> {
    let target = std::fs::canonicalize(path)
        .with_context(|| format!("cannot resolve {}", path.display()))?;
    let staged = target.with_file_name(format!(
        ".{}.umbriel-mcp-{}",
        target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::write(&staged, text).with_context(|| format!("cannot write {}", staged.display()))?;
    let permissions = std::fs::metadata(&target)?.permissions();
    std::fs::set_permissions(&staged, permissions)?;
    std::fs::rename(&staged, &target)
        .with_context(|| format!("cannot replace {}", target.display()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum BinaryStep {
    Remove(PathBuf),
    Advise(String),
}

pub fn binary_step(invoked: &Path, resolved: &Path) -> BinaryStep {
    let shown = resolved.display();
    match package_manager_of(resolved) {
        Some(PackageManager::System) => BinaryStep::Advise(format!(
            "{shown} belongs to your system package manager; remove it there, for example \
             `sudo pacman -R umbriel-mcp-bin`."
        )),
        Some(PackageManager::Cargo) => BinaryStep::Advise(format!(
            "{shown} was installed with cargo; remove it with `cargo uninstall umbriel-mcp`."
        )),
        Some(PackageManager::Nix) => BinaryStep::Advise(format!(
            "{shown} comes from Nix; remove it from your Nix configuration."
        )),
        None => BinaryStep::Remove(invoked.to_path_buf()),
    }
}

fn found_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(name))
        .find(|candidate| candidate.is_file())
}

fn invoked_executable() -> Result<(PathBuf, PathBuf)> {
    let resolved = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .context("cannot find the running umbriel-mcp executable")?;
    let first_argument = std::env::args_os().next().map(PathBuf::from);
    let invoked = first_argument.and_then(|argument| {
        if argument.components().count() > 1 {
            std::env::current_dir()
                .ok()
                .map(|folder| folder.join(argument))
        } else {
            found_on_path(&argument.to_string_lossy())
        }
    });
    let invoked = invoked
        .filter(|path| std::fs::canonicalize(path).ok().as_deref() == Some(resolved.as_path()))
        .unwrap_or_else(|| resolved.clone());
    Ok((invoked, resolved))
}

enum Step {
    EditFile(ConfigFile),
    AskItsCli(OwnCli),
    RemovePiDialog(PathBuf),
    RemoveBinary(PathBuf),
}

impl Step {
    fn describe(&self) -> String {
        match self {
            Step::EditFile(file) => format!(
                "{}: the \"{SERVER_NAME}\" server in {}",
                file.owner,
                file.path.display()
            ),
            Step::AskItsCli(cli) => format!(
                "{}: the \"{SERVER_NAME}\" server (`{} {}`)",
                cli.owner,
                cli.program,
                cli.removal.join(" ")
            ),
            Step::RemovePiDialog(path) => format!(
                "pi: the umbriel-mcp approval dialog extension {}",
                path.display()
            ),
            Step::RemoveBinary(path) => format!("the program {}", path.display()),
        }
    }

    fn perform(&self) -> Result<String> {
        match self {
            Step::EditFile(file) => {
                let text = std::fs::read_to_string(&file.path)?;
                write_in_place(&file.path, &without_entry(&text, file.servers_key)?)?;
                Ok(format!(
                    "Removed umbriel from {} ({}).",
                    file.owner,
                    file.path.display()
                ))
            }
            Step::AskItsCli(cli) => {
                let _ = Command::new(cli.program)
                    .args(cli.removal)
                    .stdin(Stdio::null())
                    .output();
                if cli.lists_umbriel_mcp() {
                    return Err(anyhow!(
                        "{} still lists umbriel, {}",
                        cli.owner,
                        cli.advice_when_still_listed
                    ));
                }
                Ok(format!("Removed umbriel from {}.", cli.owner))
            }
            Step::RemovePiDialog(path) => std::fs::remove_file(path)
                .map(|()| {
                    format!(
                        "Removed pi's approval dialog for umbriel-mcp ({}).",
                        path.display()
                    )
                })
                .map_err(|error| anyhow!("cannot remove {}: {error}", path.display())),
            Step::RemoveBinary(path) => match std::fs::remove_file(path) {
                Ok(()) => Ok(format!("Removed {}.", path.display())),
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => Err(anyhow!(
                    "cannot remove {} because its folder is not writable by you; run `sudo rm {}`.",
                    path.display(),
                    path.display()
                )),
                Err(error) => Err(anyhow!("cannot remove {}: {error}", path.display())),
            },
        }
    }
}

struct Plan {
    steps: Vec<Step>,
    by_hand: Vec<String>,
    advice: Vec<String>,
}

fn plan_for_file(plan: &mut Plan, file: ConfigFile) {
    let Ok(text) = std::fs::read_to_string(&file.path) else {
        return;
    };
    match entry_in(&text, file.servers_key) {
        Entry::Ours => plan.steps.push(Step::EditFile(file)),
        Entry::Unreadable(error) if text.contains(SERVER_BINARY) => plan.by_hand.push(format!(
            "{}: {} mentions umbriel-mcp but could not be read ({error}); remove the \
             \"{SERVER_NAME}\" entry under \"{}\" by hand.",
            file.owner,
            file.path.display(),
            file.servers_key
        )),
        _ => {}
    }
}

fn plan_for_cli(plan: &mut Plan, cli: OwnCli, config: Option<ConfigEditedByHand>) {
    if found_on_path(cli.program).is_some() && cli.lists_umbriel_mcp() {
        plan.steps.push(Step::AskItsCli(cli));
    } else if let Some(config) = config {
        plan_for_config_edited_by_hand(plan, &config, cli.program);
    }
}

fn plan_for_config_edited_by_hand(plan: &mut Plan, config: &ConfigEditedByHand, program: &str) {
    let ConfigEditedByHand { file, format } = config;
    let Ok(text) = std::fs::read_to_string(&file.path) else {
        return;
    };
    let (entry, what_to_remove) = match format {
        ConfigFormat::Toml => (
            toml_entry_in(&text, file.servers_key),
            format!("the [{}.{SERVER_NAME}] table", file.servers_key),
        ),
        ConfigFormat::Yaml => (
            yaml_entry_in(&text, file.servers_key),
            format!("the \"{SERVER_NAME}\" entry under \"{}\"", file.servers_key),
        ),
    };
    let problem = match entry {
        Entry::Ours => {
            format!("still has umbriel, and `{program}` is not installed or does not list it")
        }
        Entry::Unreadable(error) if text.contains(SERVER_BINARY) => {
            format!("mentions umbriel-mcp but could not be read ({error})")
        }
        _ => return,
    };
    plan.by_hand.push(format!(
        "{}: {} {problem}; remove {what_to_remove} by hand.",
        file.owner,
        file.path.display()
    ));
}

fn plan(folders: &Folders, keep_binary: bool) -> Result<Plan> {
    let mut plan = Plan {
        steps: Vec::new(),
        by_hand: Vec::new(),
        advice: Vec::new(),
    };
    for harness in Harness::value_variants() {
        match harness.where_registered(folders) {
            WhereRegistered::InFiles(files) => {
                for file in files {
                    plan_for_file(&mut plan, file);
                }
            }
            WhereRegistered::InItsOwnCli { cli, config } => plan_for_cli(&mut plan, cli, config),
        }
    }
    for dialog in harness::pi_approval_dialogs() {
        if dialog.is_file() {
            plan.steps.push(Step::RemovePiDialog(dialog));
        }
    }
    if !keep_binary {
        let (invoked, resolved) = invoked_executable()?;
        match binary_step(&invoked, &resolved) {
            BinaryStep::Remove(path) => plan.steps.push(Step::RemoveBinary(path)),
            BinaryStep::Advise(advice) => plan.advice.push(advice),
        }
    }
    Ok(plan)
}

fn leftovers(config_home: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let umbriel_folder = config_home.join("umbriel");
    let backups = std::fs::read_dir(&umbriel_folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            crate::config_edit::backup_order(&entry.file_name().to_string_lossy(), "config.toml")
                .is_some()
        })
        .count();
    if backups > 0 {
        let plural = if backups == 1 { "backup" } else { "backups" };
        found.push(format!(
            "{backups} config {plural} made by umbriel-mcp: {}/config.toml.bak-*",
            umbriel_folder.display()
        ));
    }
    if let Ok(recordings) = crate::recording::recordings_location()
        && std::fs::read_dir(&recordings).is_ok_and(|mut entries| entries.next().is_some())
    {
        found.push(format!("screen recordings in {}", recordings.display()));
    }
    found
}

fn confirmed(assume_yes: bool) -> Option<bool> {
    if assume_yes {
        return Some(true);
    }
    if !std::io::stdin().is_terminal() {
        return None;
    }
    print!("Remove these? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer).ok()?;
    Some(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn uninstall(assume_yes: bool, keep_binary: bool) -> Result<bool> {
    let home = PathBuf::from(std::env::var("HOME").context("HOME is not set")?);
    let config_home = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let folders = Folders { home, config_home };
    let plan = plan(&folders, keep_binary)?;
    let registered = plan
        .steps
        .iter()
        .any(|step| !matches!(step, Step::RemoveBinary(_)));
    if !registered && plan.by_hand.is_empty() {
        println!("umbriel-mcp is not registered with any harness.");
    }
    let mut succeeded = plan.by_hand.is_empty();
    for item in &plan.by_hand {
        eprintln!("{item}");
    }
    if !plan.steps.is_empty() {
        println!("This removes:");
        for step in &plan.steps {
            println!("  - {}", step.describe());
        }
        match confirmed(assume_yes) {
            Some(true) => {
                for step in &plan.steps {
                    match step.perform() {
                        Ok(report) => println!("{report}"),
                        Err(error) => {
                            succeeded = false;
                            eprintln!("{error:#}");
                        }
                    }
                }
            }
            Some(false) => {
                println!("Nothing was changed.");
                return Ok(true);
            }
            None => {
                println!(
                    "Nothing was changed. Run `umbriel-mcp uninstall --yes` to remove them \
                     without being asked."
                );
                return Ok(false);
            }
        }
    }
    for advice in &plan.advice {
        println!("{advice}");
    }
    let kept = leftovers(&folders.config_home);
    if !kept.is_empty() {
        println!("Left in place; delete them yourself if you no longer want them:");
        for item in kept {
            println!("  - {item}");
        }
    }
    if registered {
        println!("Restart any harness that is running so it stops starting umbriel-mcp.");
    }
    Ok(succeeded)
}

pub fn run(assume_yes: bool, keep_binary: bool) -> ExitCode {
    match uninstall(assume_yes, keep_binary) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BinaryStep, Entry, binary_step, entry_in, toml_entry_in, without_entry, yaml_entry_in,
    };
    use std::path::Path;

    #[test]
    fn only_an_entry_that_runs_umbriel_mcp_counts_as_ours() {
        let ours = r#"{"mcp": {"umbriel": {"command": ["/home/u/.local/bin/umbriel-mcp"]}}}"#;
        let theirs = r#"{"mcp": {"umbriel": {"command": ["other"]}}}"#;
        assert_eq!(entry_in(ours, "mcp"), Entry::Ours);
        assert_eq!(entry_in(theirs, "mcp"), Entry::SomeoneElses);
        assert_eq!(entry_in(r#"{"mcp": {}}"#, "mcp"), Entry::Absent);
        assert_eq!(entry_in(r#"{"other": 1}"#, "mcp"), Entry::Absent);
        assert!(matches!(entry_in("{ broken", "mcp"), Entry::Unreadable(_)));
    }

    #[test]
    fn a_toml_entry_counts_as_ours_however_it_is_written() {
        for ours in [
            "[mcp_servers.umbriel]\ncommand = \"umbriel-mcp\"\n",
            "[mcp_servers.umbriel]\ncommand = \"env\"\nargs = [\"umbriel-mcp\"]\n",
            "[mcp_servers]\numbriel = { command = \"/opt/umbriel-mcp\" }\n",
        ] {
            assert_eq!(toml_entry_in(ours, "mcp_servers"), Entry::Ours, "{ours}");
        }
        let theirs = "[mcp_servers.umbriel]\ncommand = \"other\"\n";
        assert_eq!(toml_entry_in(theirs, "mcp_servers"), Entry::SomeoneElses);
        let elsewhere = "note = \"umbriel-mcp\"\n";
        assert_eq!(toml_entry_in(elsewhere, "mcp_servers"), Entry::Absent);
        assert!(matches!(
            toml_entry_in("[broken", "mcp_servers"),
            Entry::Unreadable(_)
        ));
    }

    #[test]
    fn removing_the_entry_keeps_comments_and_neighbours() {
        let text = "{\n  // keep me\n  \"mcp\": {\n    \"a\": 1,\n    \"umbriel\": { \"command\": \"umbriel-mcp\" }\n  }\n}\n";
        let edited = without_entry(text, "mcp").unwrap();
        assert!(
            edited.contains("// keep me") && edited.contains("\"a\": 1"),
            "{edited}"
        );
        assert!(!edited.contains("umbriel"), "{edited}");
    }

    #[test]
    fn package_managed_binaries_are_left_to_their_package_manager() {
        let advise = |path: &str| match binary_step(Path::new(path), Path::new(path)) {
            BinaryStep::Advise(advice) => advice,
            BinaryStep::Remove(_) => panic!("{path} should not be removed"),
        };
        assert!(advise("/usr/bin/umbriel-mcp").contains("pacman -R"));
        assert!(advise("/home/u/.cargo/bin/umbriel-mcp").contains("cargo uninstall"));
        assert!(advise("/nix/store/x/bin/umbriel-mcp").contains("Nix"));
    }

    #[test]
    fn a_symlink_is_removed_rather_than_what_it_points_to() {
        let link = Path::new("/home/u/.local/bin/umbriel-mcp");
        let target = Path::new("/home/u/src/umbriel-mcp/target/release/umbriel-mcp");
        assert_eq!(
            binary_step(link, target),
            BinaryStep::Remove(link.to_path_buf())
        );
    }

    #[test]
    fn a_yaml_entry_is_found_only_under_its_servers_key() {
        let ours = "model: x\nmcp_servers:\n  # umbriel:\n  github:\n    command: npx\n\n  umbriel:\n    command: /a/umbriel-mcp\n    args:\n    - --profile\nagent: y\n";
        assert_eq!(yaml_entry_in(ours, "mcp_servers"), Entry::Ours);
        for someone_elses in [
            "mcp_servers:\n  umbriel:\n    command: other\nnote: umbriel-mcp\n",
            "mcp_servers:\n  umbriel:\n    command: other\n  second:\n    command: umbriel-mcp\n",
        ] {
            assert_eq!(
                yaml_entry_in(someone_elses, "mcp_servers"),
                Entry::SomeoneElses
            );
        }
        for absent in [
            "notes: umbriel-mcp\n",
            "mcp_servers:\n  github:\n    command: npx\nother:\n  umbriel:\n    command: umbriel-mcp\n",
        ] {
            assert_eq!(yaml_entry_in(absent, "mcp_servers"), Entry::Absent);
        }
    }
}
