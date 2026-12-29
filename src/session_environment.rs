use std::env;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const DISPLAY_VARIABLE: &str = "WAYLAND_DISPLAY";
const RUNTIME_FOLDER_VARIABLE: &str = "XDG_RUNTIME_DIR";
const PARENT_OF_RUNTIME_FOLDERS: &str = "/run/user";
const DEFAULT_DISPLAY: &str = "wayland-0";
const COMPOSITOR_SOCKET_PREFIX: &str = "umbriel-";
const COMPOSITOR_SOCKET_SUFFIX: &str = ".sock";

pub fn resolve_display_name(
    configured_display: Option<&str>,
    runtime_folder_file_names: &[String],
) -> String {
    if let Some(display) = configured_display.filter(|display| !display.is_empty()) {
        return display.to_string();
    }
    let mut advertised_displays: Vec<&str> = runtime_folder_file_names
        .iter()
        .filter_map(|name| name.strip_prefix(COMPOSITOR_SOCKET_PREFIX))
        .filter_map(|name| name.strip_suffix(COMPOSITOR_SOCKET_SUFFIX))
        .filter(|display| !display.is_empty())
        .collect();
    advertised_displays.sort_unstable();
    advertised_displays
        .first()
        .copied()
        .unwrap_or(DEFAULT_DISPLAY)
        .to_string()
}

fn is_configured(variable: &str) -> bool {
    env::var_os(variable).is_some_and(|value| !value.is_empty())
}

fn runtime_folder_owned_by(user_id: u32, parent: &Path) -> Option<PathBuf> {
    let folder = parent.join(user_id.to_string());
    let details = fs::symlink_metadata(&folder).ok()?;
    (details.is_dir() && details.uid() == user_id).then_some(folder)
}

pub fn export_what_is_missing() {
    export_runtime_folder_when_missing();
    export_display_when_missing();
}

fn export_runtime_folder_when_missing() {
    if is_configured(RUNTIME_FOLDER_VARIABLE) {
        return;
    }
    let user_id = rustix::process::getuid().as_raw();
    if let Some(folder) = runtime_folder_owned_by(user_id, Path::new(PARENT_OF_RUNTIME_FOLDERS)) {
        unsafe {
            env::set_var(RUNTIME_FOLDER_VARIABLE, folder);
        }
    }
}

fn export_display_when_missing() {
    if is_configured(DISPLAY_VARIABLE) {
        return;
    }
    let Ok(runtime_folder) = env::var(RUNTIME_FOLDER_VARIABLE) else {
        return;
    };
    let file_names = list_file_names(&runtime_folder);
    let display = resolve_display_name(None, &file_names);
    unsafe {
        env::set_var(DISPLAY_VARIABLE, display);
    }
}

fn list_file_names(directory: &str) -> Vec<String> {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{resolve_display_name, runtime_folder_owned_by};
    use std::path::PathBuf;

    fn empty_parent(name: &str) -> PathBuf {
        let parent = std::env::temp_dir().join(format!(
            "umbriel-mcp-runtime-folder-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&parent);
        std::fs::create_dir_all(&parent).expect("create the parent folder");
        parent
    }

    #[test]
    fn the_users_own_runtime_folder_is_found_by_their_id() {
        let user_id = rustix::process::getuid().as_raw();
        let parent = empty_parent("own");
        assert_eq!(runtime_folder_owned_by(user_id, &parent), None);

        let folder = parent.join(user_id.to_string());
        std::fs::create_dir(&folder).expect("create the runtime folder");
        assert_eq!(runtime_folder_owned_by(user_id, &parent), Some(folder));
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn a_runtime_folder_that_someone_else_owns_or_that_is_a_link_is_not_used() {
        let user_id = rustix::process::getuid().as_raw();
        let parent = empty_parent("foreign");
        let someone_else = user_id + 1;
        std::fs::create_dir(parent.join(someone_else.to_string())).expect("create a folder");
        assert_eq!(runtime_folder_owned_by(someone_else, &parent), None);

        std::os::unix::fs::symlink(&parent, parent.join(user_id.to_string())).expect("link");
        assert_eq!(runtime_folder_owned_by(user_id, &parent), None);
        let _ = std::fs::remove_dir_all(&parent);
    }

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn a_configured_display_wins_over_anything_in_the_runtime_dir() {
        let files = names(&["umbriel-wayland-1.sock"]);
        assert_eq!(resolve_display_name(Some("wayland-7"), &files), "wayland-7");
    }

    #[test]
    fn the_display_is_read_from_the_compositor_socket_when_not_configured() {
        let files = names(&["bus", "umbriel-wayland-1.sock", "wayland-1"]);
        assert_eq!(resolve_display_name(None, &files), "wayland-1");
    }

    #[test]
    fn an_empty_configured_display_counts_as_missing() {
        let files = names(&["umbriel-wayland-1.sock"]);
        assert_eq!(resolve_display_name(Some(""), &files), "wayland-1");
    }

    #[test]
    fn the_first_display_alphabetically_is_chosen_when_several_sockets_exist() {
        let files = names(&["umbriel-wayland-2.sock", "umbriel-wayland-1.sock"]);
        assert_eq!(resolve_display_name(None, &files), "wayland-1");
    }

    #[test]
    fn it_falls_back_to_wayland_0_without_any_compositor_socket() {
        let files = names(&["bus", "pipewire-0"]);
        assert_eq!(resolve_display_name(None, &files), "wayland-0");
    }

    #[test]
    fn unrelated_files_with_the_umbriel_prefix_are_ignored() {
        let files = names(&["umbriel-mcp.lock", "umbriel-.sock"]);
        assert_eq!(resolve_display_name(None, &files), "wayland-0");
    }
}
