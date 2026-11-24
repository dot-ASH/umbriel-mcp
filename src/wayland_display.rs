use std::env;
use std::fs;

const DISPLAY_VARIABLE: &str = "WAYLAND_DISPLAY";
const DEFAULT_DISPLAY: &str = "wayland-0";
const COMPOSITOR_SOCKET_PREFIX: &str = "umbriel-";
const COMPOSITOR_SOCKET_SUFFIX: &str = ".sock";

pub fn resolve_display_name(
    configured_display: Option<&str>,
    runtime_dir_file_names: &[String],
) -> String {
    if let Some(display) = configured_display.filter(|display| !display.is_empty()) {
        return display.to_string();
    }
    let mut advertised_displays: Vec<&str> = runtime_dir_file_names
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

pub fn export_display_when_missing() {
    let configured_display = env::var(DISPLAY_VARIABLE).ok();
    if configured_display
        .as_deref()
        .is_some_and(|display| !display.is_empty())
    {
        return;
    }
    let Ok(runtime_dir) = env::var("XDG_RUNTIME_DIR") else {
        return;
    };
    let file_names = list_file_names(&runtime_dir);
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
    use super::resolve_display_name;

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
