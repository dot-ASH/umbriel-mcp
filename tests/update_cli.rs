mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use support::scratch_directory;

const ARCH: &str = std::env::consts::ARCH;
const SYSTEM_PATH: &str = "/usr/bin:/bin";

fn fake_binary(version: &str) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in\n  --version) echo 'umbriel-mcp {version}' ;;\n  doctor) echo 'fake doctor ran' ;;\nesac\n"
    )
}

struct FakeRelease {
    root: PathBuf,
    public_key: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Signing {
    Correct,
    Missing,
    WrongKey,
    SumsEditedAfterwards,
}

fn openssl(arguments: &[&std::ffi::OsStr]) {
    let status = Command::new("openssl")
        .args(arguments)
        .status()
        .expect("run openssl");
    assert!(status.success(), "openssl {arguments:?} failed");
}

fn new_key_pair(folder: &Path, name: &str) -> (PathBuf, PathBuf) {
    let private = folder.join(format!("{name}-private.pem"));
    let public = folder.join(format!("{name}-public.pem"));
    openssl(&[
        "genpkey".as_ref(),
        "-algorithm".as_ref(),
        "ed25519".as_ref(),
        "-out".as_ref(),
        private.as_os_str(),
    ]);
    openssl(&[
        "pkey".as_ref(),
        "-in".as_ref(),
        private.as_os_str(),
        "-pubout".as_ref(),
        "-out".as_ref(),
        public.as_os_str(),
    ]);
    (private, public)
}

fn sign(private: &Path, message: &Path, signature: &Path) {
    openssl(&[
        "pkeyutl".as_ref(),
        "-sign".as_ref(),
        "-inkey".as_ref(),
        private.as_os_str(),
        "-rawin".as_ref(),
        "-in".as_ref(),
        message.as_os_str(),
        "-out".as_ref(),
        signature.as_os_str(),
    ]);
}

impl FakeRelease {
    fn publish(version: &str, binary_text: &str, tamper_checksum: bool) -> Self {
        Self::publish_signed(version, binary_text, tamper_checksum, Signing::Correct)
    }

    fn publish_signed(
        version: &str,
        binary_text: &str,
        tamper_checksum: bool,
        signing: Signing,
    ) -> Self {
        let keys = scratch_directory("keys");
        let (trusted_private, trusted_public) = new_key_pair(&keys, "trusted");
        let root = scratch_directory("release");
        let tag = format!("v{version}");
        let folder = format!("umbriel-mcp-{tag}-{ARCH}-linux");
        let staging = scratch_directory("staging");
        std::fs::create_dir_all(staging.join(&folder)).unwrap();
        let binary = staging.join(&folder).join("umbriel-mcp");
        std::fs::write(&binary, binary_text).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let download = root.join("download").join(&tag);
        std::fs::create_dir_all(&download).unwrap();
        let asset = format!("{folder}.tar.gz");
        let packed = Command::new("tar")
            .arg("-czf")
            .arg(download.join(&asset))
            .arg("-C")
            .arg(&staging)
            .arg(&folder)
            .status()
            .unwrap();
        assert!(packed.success());
        let summed = Command::new("sha256sum")
            .arg(&asset)
            .current_dir(&download)
            .output()
            .unwrap();
        let mut sums = String::from_utf8(summed.stdout).unwrap();
        if tamper_checksum {
            sums = format!("{}{}", "0".repeat(64), &sums[64..]);
        }
        let latest = root.join("latest").join("download");
        std::fs::create_dir_all(&latest).unwrap();
        std::fs::write(latest.join("SHA256SUMS"), &sums).unwrap();
        let signature = latest.join("SHA256SUMS.sig");
        match signing {
            Signing::Missing => {}
            Signing::Correct | Signing::SumsEditedAfterwards => {
                sign(&trusted_private, &latest.join("SHA256SUMS"), &signature)
            }
            Signing::WrongKey => {
                let (other_private, _) = new_key_pair(&keys, "other");
                sign(&other_private, &latest.join("SHA256SUMS"), &signature);
            }
        }
        if signing == Signing::SumsEditedAfterwards {
            std::fs::write(
                latest.join("SHA256SUMS"),
                format!("{sums}{}  extra-file\n", "1".repeat(64)),
            )
            .unwrap();
        }
        Self {
            root,
            public_key: trusted_public,
        }
    }

    fn url(&self) -> String {
        format!("file://{}", self.root.display())
    }
}

fn installed_copy(folder: &Path) -> PathBuf {
    std::fs::create_dir_all(folder).unwrap();
    let executable = folder.join("umbriel-mcp");
    std::fs::copy(env!("CARGO_BIN_EXE_umbriel-mcp"), &executable).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    executable
}

struct WritableOnDrop(PathBuf);

impl Drop for WritableOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

fn run_update(executable: &Path, release: &FakeRelease, arguments: &[&str], path: &str) -> Output {
    run_update_for(
        &scratch_directory("update-home"),
        executable,
        release,
        arguments,
        path,
    )
}

fn run_update_for(
    home: &Path,
    executable: &Path,
    release: &FakeRelease,
    arguments: &[&str],
    path: &str,
) -> Output {
    run_update_with(home, executable, release, arguments, path, &[])
}

fn run_update_with(
    home: &Path,
    executable: &Path,
    release: &FakeRelease,
    arguments: &[&str],
    path: &str,
    variables: &[(&str, &str)],
) -> Output {
    for _ in 0..100 {
        let attempt = Command::new(executable)
            .arg("update")
            .args(arguments)
            .env("UMBRIEL_MCP_RELEASES", release.url())
            .env("UMBRIEL_MCP_RELEASE_KEY", &release.public_key)
            .env("PATH", path)
            .env("HOME", home)
            .env_remove("PI_CODING_AGENT_DIR")
            .env_remove("SUDO_USER")
            .envs(variables.iter().copied())
            .output();
        match attempt {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other.expect("run update"),
        }
    }
    panic!(
        "{} stayed busy: another test thread kept it open for writing",
        executable.display()
    )
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn is_original(executable: &Path) -> bool {
    std::fs::read(executable).unwrap() == std::fs::read(env!("CARGO_BIN_EXE_umbriel-mcp")).unwrap()
}

#[test]
fn a_newer_release_replaces_the_binary_in_place() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let executable = installed_copy(&scratch_directory("home").join(".local/bin"));

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains(&format!("from {} to 99.0.0", env!("CARGO_PKG_VERSION"))));
    assert_eq!(
        std::fs::read_to_string(&executable).unwrap(),
        fake_binary("99.0.0")
    );
    assert_eq!(
        std::fs::metadata(&executable).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let leftovers: Vec<_> = std::fs::read_dir(executable.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers.len(), 1, "{leftovers:?}");
}

#[test]
fn the_current_version_is_left_alone() {
    let version = env!("CARGO_PKG_VERSION");
    let release = FakeRelease::publish(version, &fake_binary(version), false);
    let executable = installed_copy(&scratch_directory("same"));

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(output.status.success());
    assert!(text(&output).contains("is up to date"), "{}", text(&output));
    assert!(is_original(&executable));
}

fn home_with_pi(dialog: Option<&str>) -> (PathBuf, PathBuf) {
    let home = scratch_directory("pi-update-home");
    let extensions = home.join(".pi/agent/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(
        home.join(".pi/agent/mcp.json"),
        r#"{"mcpServers": {"umbriel": {"command": "umbriel-mcp"}}}"#,
    )
    .unwrap();
    let file = extensions.join("umbriel-approval.ts");
    if let Some(dialog) = dialog {
        std::fs::write(&file, dialog).unwrap();
    }
    (home, file)
}

#[test]
fn updating_refreshes_an_installed_pi_dialog_with_the_new_binary() {
    let new_binary = "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'umbriel-mcp 99.0.0' ;;\n  'install pi --only-extension') echo 'new dialog installed' ;;\nesac\n";
    let release = FakeRelease::publish("99.0.0", new_binary, false);
    let executable = installed_copy(&scratch_directory("refresh"));
    let (home, _) = home_with_pi(Some("old dialog"));

    let output = run_update_for(&home, &executable, &release, &[], SYSTEM_PATH);

    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("new dialog installed"),
        "{}",
        text(&output)
    );
}

#[test]
fn updating_with_sudo_leaves_the_pi_dialog_and_says_how_to_refresh_it() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let (users_home, dialog) = home_with_pi(Some("old dialog"));
    let roots_home = scratch_directory("root-home");
    for home in [&users_home, &roots_home] {
        let executable = installed_copy(&scratch_directory("refresh-sudo"));

        let output = run_update_with(
            home,
            &executable,
            &release,
            &[],
            SYSTEM_PATH,
            &[("SUDO_USER", "someone")],
        );

        assert!(output.status.success(), "{}", text(&output));
        assert!(
            text(&output).contains("`umbriel-mcp install pi --only-extension` without sudo"),
            "{}",
            text(&output)
        );
    }
    assert_eq!(std::fs::read_to_string(dialog).unwrap(), "old dialog");
}

#[test]
fn an_up_to_date_binary_still_refreshes_an_old_pi_dialog_but_never_adds_a_missing_one() {
    let version = env!("CARGO_PKG_VERSION");
    let release = FakeRelease::publish(version, &fake_binary(version), false);
    let executable = installed_copy(&scratch_directory("refresh-same"));
    let (outdated_home, outdated) = home_with_pi(Some("old dialog"));
    let (missing_home, missing) = home_with_pi(None);

    let checked = run_update_for(
        &outdated_home,
        &executable,
        &release,
        &["--check"],
        SYSTEM_PATH,
    );
    assert!(checked.status.success(), "{}", text(&checked));
    assert_eq!(std::fs::read_to_string(&outdated).unwrap(), "old dialog");

    run_update_for(&outdated_home, &executable, &release, &[], SYSTEM_PATH);
    let told = run_update_for(&missing_home, &executable, &release, &[], SYSTEM_PATH);

    assert_eq!(
        std::fs::read_to_string(&outdated).unwrap(),
        include_str!("../integrations/pi/umbriel-approval.ts")
    );
    assert_eq!(
        std::fs::read_to_string(outdated.with_extension("ts.bak")).unwrap(),
        "old dialog"
    );
    assert!(!missing.exists());
    assert!(
        text(&told).contains("install pi --only-extension"),
        "{}",
        text(&told)
    );
}

#[test]
fn check_only_reports_without_changing_anything() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let executable = installed_copy(&scratch_directory("check"));

    let output = run_update(&executable, &release, &["--check"], SYSTEM_PATH);

    assert!(
        text(&output).contains("Update available: 99.0.0"),
        "{}",
        text(&output)
    );
    assert!(text(&output).contains("run `umbriel-mcp update`"));
    assert!(is_original(&executable));
}

#[test]
fn a_download_that_does_not_match_its_checksum_is_refused() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), true);
    let executable = installed_copy(&scratch_directory("tampered"));

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(!output.status.success());
    assert!(
        text(&output).contains("does not match its published checksum"),
        "{}",
        text(&output)
    );
    assert!(is_original(&executable));
}

#[test]
fn a_binary_that_reports_the_wrong_version_is_refused() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("1.2.3"), false);
    let executable = installed_copy(&scratch_directory("wrong-version"));

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(!output.status.success());
    assert!(
        text(&output).contains("instead of \"umbriel-mcp 99.0.0\""),
        "{}",
        text(&output)
    );
    assert!(is_original(&executable));
}

#[test]
fn an_unwritable_install_folder_asks_for_sudo() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let folder = scratch_directory("locked");
    let executable = installed_copy(&folder);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let _writable_again = WritableOnDrop(folder.clone());

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(!output.status.success());
    assert!(
        text(&output).contains("sudo umbriel-mcp update"),
        "{}",
        text(&output)
    );
    assert!(is_original(&executable));
}

#[test]
fn a_cargo_installation_is_pointed_at_cargo() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let executable = installed_copy(&scratch_directory("cargo").join(".cargo/bin"));

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(!output.status.success());
    assert!(
        text(&output).contains("cargo install umbriel-mcp --locked"),
        "{}",
        text(&output)
    );
    assert!(is_original(&executable));
}

#[test]
fn without_curl_the_update_explains_what_is_missing() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let executable = installed_copy(&scratch_directory("no-curl"));

    let output = run_update(
        &executable,
        &release,
        &[],
        scratch_directory("empty-path").to_str().unwrap(),
    );

    assert!(!output.status.success());
    assert!(
        text(&output).contains("updating needs curl"),
        "{}",
        text(&output)
    );
}

fn run_installer(release: &FakeRelease, home: &Path, extra_path: Option<&Path>) -> Output {
    let path = match extra_path {
        Some(extra) => format!("{}:{SYSTEM_PATH}", extra.display()),
        None => SYSTEM_PATH.to_owned(),
    };
    Command::new("sh")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"))
        .env("UMBRIEL_MCP_RELEASES", release.url())
        .env("UMBRIEL_MCP_RELEASE_KEY", &release.public_key)
        .env("HOME", home)
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("UMBRIEL_MCP_INSTALL_DIR")
        .env("PATH", path)
        .output()
        .expect("run install.sh")
}

#[test]
fn the_installer_puts_the_verified_binary_in_local_bin_and_runs_doctor() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let home = scratch_directory("installer-home");

    let output = run_installer(&release, &home, None);

    assert!(output.status.success(), "{}", text(&output));
    let installed = home.join(".local/bin/umbriel-mcp");
    assert_eq!(
        std::fs::read_to_string(&installed).unwrap(),
        fake_binary("99.0.0")
    );
    let report = text(&output);
    assert!(report.contains("Installed umbriel-mcp 99.0.0"), "{report}");
    assert!(report.contains("is not on your PATH yet"), "{report}");
    assert!(report.contains("fake doctor ran"), "{report}");
}

#[test]
fn the_installer_refuses_a_tampered_download() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), true);
    let home = scratch_directory("installer-tampered");

    let output = run_installer(&release, &home, None);

    assert!(!output.status.success());
    assert!(
        text(&output).contains("does not match its published checksum"),
        "{}",
        text(&output)
    );
    assert!(!home.join(".local/bin/umbriel-mcp").exists());
}

#[test]
fn the_installer_warns_about_an_older_copy_earlier_on_the_path() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let home = scratch_directory("installer-shadowed");
    let old_location = scratch_directory("usr-local-bin");
    std::fs::write(old_location.join("umbriel-mcp"), fake_binary("0.1.0")).unwrap();
    std::fs::set_permissions(
        old_location.join("umbriel-mcp"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let output = run_installer(&release, &home, Some(&old_location));

    let report = text(&output);
    assert!(output.status.success(), "{report}");
    assert!(report.contains("comes first on your PATH"), "{report}");
    assert!(
        report.contains(&format!(
            "sudo rm {}",
            old_location.join("umbriel-mcp").display()
        )),
        "{report}"
    );
}

fn assert_update_refused(signing: Signing, expected: &str) {
    let release = FakeRelease::publish_signed("99.0.0", &fake_binary("99.0.0"), false, signing);
    let executable = installed_copy(&scratch_directory("signing"));

    let output = run_update(&executable, &release, &[], SYSTEM_PATH);

    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains(expected), "{}", text(&output));
    assert!(is_original(&executable));
}

#[test]
fn an_unsigned_release_is_not_installed_by_update() {
    assert_update_refused(Signing::Missing, "is not signed");
}

#[test]
fn a_release_signed_with_another_key_is_not_installed_by_update() {
    assert_update_refused(Signing::WrongKey, "signature does not match");
}

#[test]
fn a_checksum_list_changed_after_signing_is_not_installed_by_update() {
    assert_update_refused(Signing::SumsEditedAfterwards, "signature does not match");
}

fn assert_installer_refused(signing: Signing, expected: &str) {
    let release = FakeRelease::publish_signed("99.0.0", &fake_binary("99.0.0"), false, signing);
    let home = scratch_directory("installer-signing");

    let output = run_installer(&release, &home, None);

    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains(expected), "{}", text(&output));
    assert!(!home.join(".local/bin/umbriel-mcp").exists());
}

#[test]
fn the_installer_refuses_unsigned_and_wrongly_signed_releases() {
    assert_installer_refused(Signing::Missing, "is not signed");
    assert_installer_refused(Signing::WrongKey, "signature does not match");
    assert_installer_refused(Signing::SumsEditedAfterwards, "signature does not match");
}

struct FlakyServer {
    base: String,
    signature_requests: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl FlakyServer {
    fn serving(release: &FakeRelease, failures_before_the_signature_arrives: u32) -> Self {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let root = release.root.clone();
        let signature_requests = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counter = std::sync::Arc::clone(&signature_requests);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                let mut header = String::new();
                while reader.read_line(&mut header).is_ok_and(|read| read > 2) {
                    header.clear();
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_owned();
                let file = root.join(path.trim_start_matches('/'));
                let gateway_timeout = path.ends_with(".sig")
                    && counter.fetch_add(1, Ordering::SeqCst)
                        < failures_before_the_signature_arrives;
                let (status, body) = match std::fs::read(&file) {
                    _ if gateway_timeout => ("504 Gateway Timeout", b"busy".to_vec()),
                    Ok(body) => ("200 OK", body),
                    Err(_) => ("404 Not Found", b"missing".to_vec()),
                };
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(&body);
            }
        });
        Self {
            base,
            signature_requests,
        }
    }
}

fn update_installing_from(
    server: &FlakyServer,
    release: &FakeRelease,
    executable: &Path,
) -> Output {
    for _ in 0..100 {
        match Command::new(executable)
            .arg("update")
            .env("UMBRIEL_MCP_RELEASES", &server.base)
            .env("UMBRIEL_MCP_RELEASE_KEY", &release.public_key)
            .env("PATH", SYSTEM_PATH)
            .env("HOME", scratch_directory("update-home"))
            .env_remove("PI_CODING_AGENT_DIR")
            .output()
        {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other.expect("run update"),
        }
    }
    panic!("{} stayed busy", executable.display())
}

#[test]
fn a_signature_that_fails_to_download_once_is_retried() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let server = FlakyServer::serving(&release, 1);
    let executable = installed_copy(&scratch_directory("flaky"));

    let output = update_installing_from(&server, &release, &executable);

    assert!(output.status.success(), "{}", text(&output));
    assert!(
        server
            .signature_requests
            .load(std::sync::atomic::Ordering::SeqCst)
            >= 2
    );
}

#[test]
fn a_signature_the_server_keeps_failing_to_send_is_not_called_unsigned() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);
    let server = FlakyServer::serving(&release, u32::MAX);
    let executable = installed_copy(&scratch_directory("flaky"));

    let output = update_installing_from(&server, &release, &executable);

    let report = text(&output);
    assert!(!output.status.success(), "{report}");
    assert!(!report.contains("not signed"), "{report}");
    assert!(report.contains("could not download"), "{report}");
    assert!(report.contains("try again"), "{report}");
    assert!(is_original(&executable));
}

#[test]
fn a_signature_missing_from_a_web_server_is_still_called_unsigned() {
    let release =
        FakeRelease::publish_signed("99.0.0", &fake_binary("99.0.0"), false, Signing::Missing);
    let server = FlakyServer::serving(&release, 0);
    let executable = installed_copy(&scratch_directory("flaky"));

    let output = update_installing_from(&server, &release, &executable);

    assert!(text(&output).contains("is not signed"), "{}", text(&output));
    assert!(is_original(&executable));
}

fn run_installer_from(server: &FlakyServer, release: &FakeRelease, home: &Path) -> Output {
    Command::new("sh")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"))
        .env("UMBRIEL_MCP_RELEASES", &server.base)
        .env("UMBRIEL_MCP_RELEASE_KEY", &release.public_key)
        .env("HOME", home)
        .env_remove("UMBRIEL_MCP_INSTALL_DIR")
        .env("PATH", SYSTEM_PATH)
        .output()
        .expect("run install.sh")
}

#[test]
fn the_installer_retries_and_does_not_call_a_failed_download_unsigned() {
    let release = FakeRelease::publish("99.0.0", &fake_binary("99.0.0"), false);

    let flaky_once = FlakyServer::serving(&release, 1);
    let home = scratch_directory("installer-flaky");
    let installed = run_installer_from(&flaky_once, &release, &home);
    assert!(installed.status.success(), "{}", text(&installed));

    let always_failing = FlakyServer::serving(&release, u32::MAX);
    let home = scratch_directory("installer-flaky");
    let failed = run_installer_from(&always_failing, &release, &home);
    let report = text(&failed);
    assert!(!failed.status.success(), "{report}");
    assert!(!report.contains("not signed"), "{report}");
    assert!(report.contains("try again"), "{report}");
}
