use crate::actions::{file_name_of, quoted_for_the_shell, split_words};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const DEEPEST_ENTRY_FOLDER: usize = 5;
const WEB_PAGE_HANDLER: &str = "x-scheme-handler/https";
const PROGRAMS_THAT_START_OTHERS: &[&str] = &[
    "exo-open",
    "flatpak",
    "gtk-launch",
    "java",
    "snap",
    "wine",
    "xdg-open",
];

const PROGRAMS_THAT_RUN_CODE_IN_THEIR_ARGUMENTS: &[&str] = &[
    "bash", "dash", "env", "fish", "ksh", "node", "perl", "python", "python3", "ruby", "sh", "zsh",
];
const PROGRAMS_THAT_GIVE_A_COMMAND_LINE: &[&str] = &[
    "bemenu-run",
    "dmenu_run",
    "krunner",
    "rofi",
    "wofi",
    "x-terminal-emulator",
    "xdg-terminal-exec",
    "xfce4-appfinder",
];

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledApp {
    pub id: String,
    pub name: String,
    pub runs_in_terminal: bool,
    pub is_browser: bool,
    pub gives_a_command_line: bool,
    translated_names: Vec<String>,
    command_words: Vec<String>,
    icon: Option<String>,
    working_folder: Option<String>,
    window_class: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Lookup<'a> {
    Found(&'a InstalledApp),
    Several(Vec<&'a InstalledApp>),
    NotFound,
}

pub struct InstalledApps {
    apps: Vec<InstalledApp>,
    default_browser_id: Option<String>,
}

fn settings_in_section<'a>(
    text: &'a str,
    wanted_heading: &'a str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let mut in_wanted_section = false;
    text.lines().map(str::trim).filter_map(move |line| {
        if line.starts_with('[') {
            in_wanted_section = line == wanted_heading;
            return None;
        }
        if !in_wanted_section || line.starts_with('#') {
            return None;
        }
        let (key, value) = line.split_once('=')?;
        Some((key.trim(), value.trim()))
    })
}

struct Entry {
    fields: HashMap<String, String>,
}

impl Entry {
    fn read(text: &str) -> Entry {
        let mut fields = HashMap::new();
        for (key, value) in settings_in_section(text, "[Desktop Entry]") {
            fields
                .entry(key.to_owned())
                .or_insert_with(|| unescaped(value));
        }
        Entry { fields }
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.fields
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    fn is_true(&self, key: &str) -> bool {
        self.text(key) == Some("true")
    }

    fn lists(&self, key: &str, wanted: &str) -> bool {
        self.text(key).is_some_and(|value| {
            value
                .split(';')
                .any(|listed| listed.trim().eq_ignore_ascii_case(wanted))
        })
    }

    fn is_a_terminal(&self) -> bool {
        self.lists("Categories", "TerminalEmulator")
            || ["Name", "GenericName", "Comment"].iter().any(|key| {
                self.text(key)
                    .is_some_and(|text| text.to_lowercase().contains("terminal emulator"))
            })
    }

    fn command_words(&self) -> Option<Vec<String>> {
        split_words(self.text("Exec")?)
            .ok()
            .filter(|words| !words.is_empty())
    }

    fn translated_names(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|(key, _)| key.starts_with("Name["))
            .map(|(_, name)| name.clone())
            .collect()
    }

    fn belongs_in_the_menu_of(&self, desktop_names: &[String]) -> bool {
        let names_this_desktop = |key: &str| desktop_names.iter().any(|name| self.lists(key, name));
        !self.is_true("Hidden")
            && !self.is_true("NoDisplay")
            && self.text("Type").is_none_or(|kind| kind == "Application")
            && (self.text("OnlyShowIn").is_none() || names_this_desktop("OnlyShowIn"))
            && !names_this_desktop("NotShowIn")
    }
}

fn unescaped(value: &str) -> String {
    let mut plain = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            plain.push(character);
            continue;
        }
        match characters.next() {
            Some('s') => plain.push(' '),
            Some('n') => plain.push('\n'),
            Some('t') => plain.push('\t'),
            Some('r') => plain.push('\r'),
            Some('\\') => plain.push('\\'),
            Some(other) => plain.extend(['\\', other]),
            None => plain.push('\\'),
        }
    }
    plain
}

fn holds_an_address(word: &str) -> bool {
    word.contains("%u") || word.contains("%U")
}

fn program_started_by(command_words: &[String]) -> Option<&str> {
    let program = command_words
        .iter()
        .filter(|word| !word.contains('='))
        .map(|word| file_name_of(word))
        .find(|word| *word != "env")?;
    let only_starts_another = PROGRAMS_THAT_START_OTHERS.contains(&program)
        || PROGRAMS_THAT_RUN_CODE_IN_THEIR_ARGUMENTS.contains(&program);
    (!only_starts_another).then_some(program)
}

fn mentions_any_program(command_words: &[String], is_wanted: impl Fn(&str) -> bool) -> bool {
    command_words
        .iter()
        .flat_map(|word| {
            word.split(|character: char| {
                character.is_whitespace() || ";&|()'\"`".contains(character)
            })
        })
        .any(|part| is_wanted(file_name_of(part)))
}

fn passes_an_address_as_plain_text(command_words: &[String]) -> bool {
    let mut words_with_an_address = command_words
        .iter()
        .filter(|word| holds_an_address(word))
        .peekable();
    words_with_an_address.peek().is_some()
        && words_with_an_address.all(|word| word == "%u" || word == "%U")
        && !mentions_any_program(command_words, |program| {
            PROGRAMS_THAT_RUN_CODE_IN_THEIR_ARGUMENTS.contains(&program)
        })
}

fn last_part_of_reverse_domain(id: &str) -> Option<&str> {
    (id.matches('.').count() >= 2)
        .then(|| id.rsplit('.').next())
        .flatten()
}

impl InstalledApp {
    fn from_entry(
        id: &str,
        entry: &Entry,
        terminal_programs: &HashSet<String>,
    ) -> Option<InstalledApp> {
        let command_words = entry.command_words()?;
        let starts_a_command_line = mentions_any_program(&command_words, |program| {
            terminal_programs.contains(program)
                || PROGRAMS_THAT_GIVE_A_COMMAND_LINE.contains(&program)
        });
        let runs_in_terminal = entry.is_true("Terminal");
        Some(InstalledApp {
            id: id.to_owned(),
            name: entry.text("Name")?.to_owned(),
            runs_in_terminal,
            is_browser: entry.lists("MimeType", WEB_PAGE_HANDLER)
                && entry.lists("Categories", "WebBrowser")
                && passes_an_address_as_plain_text(&command_words),
            gives_a_command_line: runs_in_terminal
                || starts_a_command_line
                || entry.is_a_terminal(),
            translated_names: entry.translated_names(),
            command_words,
            icon: entry.text("Icon").map(str::to_owned),
            working_folder: entry.text("Path").map(str::to_owned),
            window_class: entry.text("StartupWMClass").map(str::to_owned),
        })
    }

    fn program(&self) -> Option<&str> {
        program_started_by(&self.command_words)
    }

    pub fn names_its_windows_may_use(&self) -> Vec<String> {
        [
            Some(self.id.as_str()),
            Some(self.name.as_str()),
            self.window_class.as_deref(),
            self.program(),
            last_part_of_reverse_domain(&self.id),
        ]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect()
    }

    fn with_field_codes_filled(&self, word: &str, address: Option<&str>) -> Vec<String> {
        if word == "%i" {
            return self
                .icon
                .iter()
                .flat_map(|icon| ["--icon".to_owned(), icon.clone()])
                .collect();
        }
        let mut filled = String::new();
        let mut characters = word.chars();
        while let Some(character) = characters.next() {
            if character != '%' {
                filled.push(character);
                continue;
            }
            match characters.next() {
                Some('%') | None => filled.push('%'),
                Some('u' | 'U') => filled.push_str(address.unwrap_or_default()),
                Some('c') => filled.push_str(&self.name),
                Some(_) => {}
            }
        }
        let was_only_a_field_code = word.len() == 2 && word.starts_with('%');
        if filled.is_empty() && was_only_a_field_code {
            Vec::new()
        } else {
            vec![filled]
        }
    }

    pub fn command(&self, address: Option<&str>) -> String {
        let mut words: Vec<String> = self
            .command_words
            .iter()
            .flat_map(|word| self.with_field_codes_filled(word, address))
            .collect();
        let entry_takes_an_address = self.command_words.iter().any(|word| holds_an_address(word));
        if let Some(address) = address.filter(|_| !entry_takes_an_address) {
            words.push(address.to_owned());
        }
        let command = words
            .iter()
            .map(|word| quoted_for_the_shell(word))
            .collect::<Vec<_>>()
            .join(" ");
        match &self.working_folder {
            Some(folder) => format!("cd {} && {command}", quoted_for_the_shell(folder)),
            None => command,
        }
    }

    pub fn describe(&self) -> String {
        format!("{} ({})", self.name, self.id)
    }
}

struct Places {
    data_folders: Vec<PathBuf>,
    config_folders: Vec<PathBuf>,
    desktop_names: Vec<String>,
}

fn folders_in(variable: &str) -> Option<Vec<PathBuf>> {
    let folders: Vec<PathBuf> = std::env::split_paths(&std::env::var_os(variable)?)
        .filter(|folder| folder.is_absolute())
        .collect();
    (!folders.is_empty()).then_some(folders)
}

impl Places {
    fn of_this_session() -> Places {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let own_folder = |variable: &str, inside_home: &str| {
            folders_in(variable)
                .and_then(|folders| folders.into_iter().next())
                .or_else(|| home.as_ref().map(|home| home.join(inside_home)))
        };
        let own_data = own_folder("XDG_DATA_HOME", ".local/share");
        let shared_data = folders_in("XDG_DATA_DIRS").unwrap_or_else(|| {
            ["/usr/local/share", "/usr/share"]
                .map(PathBuf::from)
                .to_vec()
        });
        let flatpak_and_snap_data = own_data
            .iter()
            .map(|data| data.join("flatpak/exports/share"))
            .chain(["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"].map(PathBuf::from))
            .collect::<Vec<_>>();
        let shared_config =
            folders_in("XDG_CONFIG_DIRS").unwrap_or_else(|| vec![PathBuf::from("/etc/xdg")]);
        Places {
            data_folders: own_data
                .into_iter()
                .chain(shared_data)
                .chain(flatpak_and_snap_data)
                .collect(),
            config_folders: own_folder("XDG_CONFIG_HOME", ".config")
                .into_iter()
                .chain(shared_config)
                .collect(),
            desktop_names: std::env::var("XDG_CURRENT_DESKTOP")
                .ok()
                .filter(|names| !names.is_empty())
                .unwrap_or_else(|| "umbriel".to_owned())
                .split(':')
                .map(str::to_owned)
                .collect(),
        }
    }

    fn default_app_lists(&self) -> Vec<PathBuf> {
        let applications = self
            .data_folders
            .iter()
            .map(|folder| folder.join("applications"));
        self.config_folders
            .iter()
            .cloned()
            .chain(applications)
            .flat_map(|folder| {
                self.desktop_names
                    .iter()
                    .map(|name| format!("{}-mimeapps.list", name.to_lowercase()))
                    .chain(["mimeapps.list".to_owned()])
                    .map(|file| folder.join(file))
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

fn collect_entry_files(folder: &Path, id_prefix: &str, depth: usize, found: &mut Vec<EntryFile>) {
    if depth > DEEPEST_ENTRY_FOLDER {
        return;
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if let Some(id) = file_name.strip_suffix(".desktop") {
            found.push(EntryFile {
                id: format!("{id_prefix}{id}"),
                path,
            });
        } else if path.is_dir() {
            let id_prefix = format!("{id_prefix}{file_name}-");
            collect_entry_files(&path, &id_prefix, depth + 1, found);
        }
    }
}

struct EntryFile {
    id: String,
    path: PathBuf,
}

fn default_browsers_in(list: &str) -> Vec<String> {
    settings_in_section(list, "[Default Applications]")
        .find(|(handler, _)| *handler == WEB_PAGE_HANDLER)
        .into_iter()
        .flat_map(|(_, apps)| apps.split(';'))
        .map(|app| app.trim().trim_end_matches(".desktop").to_owned())
        .filter(|app| !app.is_empty())
        .collect()
}

fn normalized(name: &str) -> String {
    name.trim().to_lowercase()
}

impl InstalledApps {
    pub fn in_the_app_menu() -> InstalledApps {
        let places = Places::of_this_session();
        let mut files = Vec::new();
        for folder in &places.data_folders {
            collect_entry_files(&folder.join("applications"), "", 0, &mut files);
        }
        let entries: Vec<(String, String)> = files
            .into_iter()
            .filter_map(|EntryFile { id, path }| Some((id, std::fs::read_to_string(path).ok()?)))
            .collect();
        let default_browser_ids: Vec<String> = places
            .default_app_lists()
            .iter()
            .filter_map(|list| std::fs::read_to_string(list).ok())
            .flat_map(|list| default_browsers_in(&list))
            .collect();
        InstalledApps::from_entries(&entries, &default_browser_ids, &places.desktop_names)
    }

    pub fn from_entries(
        entries: &[(String, String)],
        default_browser_ids: &[String],
        desktop_names: &[String],
    ) -> InstalledApps {
        let mut ids_seen = HashSet::new();
        let entries: Vec<(&String, Entry)> = entries
            .iter()
            .filter(|(id, _)| ids_seen.insert(id))
            .map(|(id, text)| (id, Entry::read(text)))
            .collect();
        let terminal_programs: HashSet<String> = entries
            .iter()
            .filter(|(_, entry)| entry.is_a_terminal())
            .filter_map(|(_, entry)| program_started_by(&entry.command_words()?).map(str::to_owned))
            .collect();
        let apps: Vec<InstalledApp> = entries
            .iter()
            .filter(|(_, entry)| entry.belongs_in_the_menu_of(desktop_names))
            .filter_map(|(id, entry)| InstalledApp::from_entry(id, entry, &terminal_programs))
            .collect();
        let default_browser_id = default_browser_ids
            .iter()
            .find(|id| apps.iter().any(|app| app.is_browser && &app.id == *id))
            .cloned();
        InstalledApps {
            apps,
            default_browser_id,
        }
    }

    pub fn named(&self, name: &str) -> Lookup<'_> {
        let wanted = normalized(name);
        let wanted = wanted.trim_end_matches(".desktop");
        if wanted.is_empty() {
            return Lookup::NotFound;
        }
        let is_wanted =
            |candidate: Option<&str>| candidate.map(normalized).as_deref() == Some(wanted);
        let ways_to_match: [&dyn Fn(&InstalledApp) -> bool; 4] = [
            &|app| is_wanted(Some(&app.id)) || is_wanted(Some(&app.name)),
            &|app| is_wanted(app.program()),
            &|app| is_wanted(last_part_of_reverse_domain(&app.id)),
            &|app| {
                app.translated_names
                    .iter()
                    .any(|name| is_wanted(Some(name)))
            },
        ];
        ways_to_match
            .iter()
            .map(|matches| self.apps.iter().filter(|app| matches(app)).collect())
            .find(|matching: &Vec<&InstalledApp>| !matching.is_empty())
            .map_or(Lookup::NotFound, one_or_several)
    }

    pub fn default_browser(&self) -> Lookup<'_> {
        let browsers: Vec<&InstalledApp> = match &self.default_browser_id {
            Some(id) => self.apps.iter().filter(|app| &app.id == id).collect(),
            None => self.apps.iter().filter(|app| app.is_browser).collect(),
        };
        one_or_several(browsers)
    }
}

fn one_or_several(apps: Vec<&InstalledApp>) -> Lookup<'_> {
    match apps.as_slice() {
        [] => Lookup::NotFound,
        [only] => Lookup::Found(only),
        _ => Lookup::Several(apps),
    }
}

#[cfg(test)]
mod tests {
    use super::{InstalledApps, Lookup, default_browsers_in};
    use crate::actions::quoted_for_the_shell;

    fn entry(name: &str, exec: &str, more: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n{more}\n")
    }

    fn installed(entries: &[(&str, String)]) -> InstalledApps {
        with_default_browsers(entries, &[])
    }

    fn with_default_browsers(entries: &[(&str, String)], browsers: &[&str]) -> InstalledApps {
        let entries: Vec<(String, String)> = entries
            .iter()
            .map(|(id, text)| ((*id).to_owned(), text.clone()))
            .collect();
        let browsers: Vec<String> = browsers.iter().map(|id| (*id).to_owned()).collect();
        InstalledApps::from_entries(&entries, &browsers, &["umbriel".to_owned()])
    }

    fn id_of(lookup: Lookup) -> String {
        match lookup {
            Lookup::Found(app) => app.id.clone(),
            Lookup::Several(apps) => apps
                .iter()
                .map(|app| app.id.as_str())
                .collect::<Vec<_>>()
                .join(" or "),
            Lookup::NotFound => "none".to_owned(),
        }
    }

    const BROWSER: &str =
        "Categories=Network;WebBrowser;\nMimeType=text/html;x-scheme-handler/https;";

    #[test]
    fn an_app_is_found_by_its_menu_name_id_or_program_in_any_case() {
        let apps = installed(&[
            (
                "firefox",
                entry("Firefox", "/usr/lib/firefox/firefox %u", ""),
            ),
            (
                "org.gnome.Nautilus",
                entry("Files", "/usr/bin/file-manager --new-window %U", ""),
            ),
        ]);

        for (asked, expected) in [
            ("FireFox", "firefox"),
            ("firefox.desktop", "firefox"),
            ("files", "org.gnome.Nautilus"),
            ("org.gnome.nautilus", "org.gnome.Nautilus"),
            ("nautilus", "org.gnome.Nautilus"),
            ("file-manager", "org.gnome.Nautilus"),
            ("firefox --private-window", "none"),
            ("fire", "none"),
            ("", "none"),
        ] {
            assert_eq!(id_of(apps.named(asked)), expected, "{asked:?}");
        }
    }

    #[test]
    fn a_program_that_only_starts_others_is_not_an_apps_name() {
        let apps = installed(&[
            (
                "org.ladybird.Ladybird",
                entry("Ladybird", "/usr/bin/flatpak run org.ladybird.Ladybird", ""),
            ),
            (
                "snap_chat",
                entry("Chat", "env HINT=/x/chat.desktop /snap/bin/chatter %U", ""),
            ),
        ]);

        assert_eq!(id_of(apps.named("flatpak")), "none");
        assert_eq!(id_of(apps.named("env")), "none");
        assert_eq!(id_of(apps.named("ladybird")), "org.ladybird.Ladybird");
        assert_eq!(id_of(apps.named("chatter")), "snap_chat");
    }

    #[test]
    fn two_apps_with_the_same_name_are_both_offered() {
        let apps = installed(&[
            ("one", entry("Notes", "one", "")),
            ("two", entry("Notes", "two", "")),
        ]);

        let id_of_one_is_the_name_of_the_other = installed(&[
            ("notes", entry("Jotter", "one", "")),
            ("two", entry("Notes", "two", "")),
        ]);

        assert_eq!(id_of(apps.named("notes")), "one or two");
        assert_eq!(
            id_of(id_of_one_is_the_name_of_the_other.named("notes")),
            "notes or two"
        );
        assert_eq!(id_of(apps.named("two")), "two");
    }

    #[test]
    fn a_translated_menu_name_finds_the_app() {
        let apps = installed(&[("files", entry("Folders", "f", "Name[de]=Ordner"))]);

        assert_eq!(id_of(apps.named("ordner")), "files");
    }

    #[test]
    fn only_a_browser_that_gets_the_address_as_plain_text_counts_as_one() {
        let is_browser = |exec: &str, more: &str| {
            let apps = installed(&[("web", entry("Web", exec, more))]);
            id_of(apps.default_browser()) == "web"
        };

        assert!(is_browser("firefox %u", BROWSER));
        assert!(is_browser("flatpak run org.Web @@u %U @@", BROWSER));
        for exec in [
            r#"sh -c "firefox --private-window %u""#,
            "sh -c 'firefox $0' %u",
            "env -S firefox %u",
            "firefox --url=%u",
            "firefox",
        ] {
            assert!(!is_browser(exec, BROWSER), "{exec}");
        }
        assert!(!is_browser(
            "downloader %u",
            "MimeType=x-scheme-handler/https;"
        ));
    }

    #[test]
    fn apps_the_menu_would_hide_are_left_out() {
        let apps = installed(&[
            ("hidden", entry("A", "a", "Hidden=true")),
            ("nodisplay", entry("B", "b", "NoDisplay=true")),
            ("other-desktop", entry("C", "c", "OnlyShowIn=XFCE;KDE;")),
            ("not-here", entry("D", "d", "NotShowIn=Umbriel;")),
            ("here", entry("E", "e", "OnlyShowIn=GNOME;umbriel;")),
            ("hidden", entry("A", "a", "")),
        ]);

        for name in ["a", "b", "c", "d", "hidden"] {
            assert_eq!(id_of(apps.named(name)), "none", "{name}");
        }
        assert_eq!(id_of(apps.named("e")), "here");
    }

    #[test]
    fn terminals_and_apps_inside_one_give_a_command_line() {
        let apps = installed(&[
            (
                "kitty",
                entry("kitty", "kitty", "Categories=System;TerminalEmulator;"),
            ),
            ("btop", entry("btop++", "btop", "Terminal=true")),
            ("files", entry("Yazi window", "/usr/bin/kitty yazi", "")),
            (
                "zed",
                entry("Zed", "zed %U", "Comment=Editor with a terminal"),
            ),
            ("wrapped", entry("Wrapped", "sh -c \"exec kitty yazi\"", "")),
            (
                "terax",
                entry("Terax", "terax", "Comment=AI-native Terminal Emulator"),
            ),
            (
                "foot-hidden",
                entry(
                    "Foot",
                    "foot",
                    "NoDisplay=true\nCategories=TerminalEmulator;",
                ),
            ),
            ("monitor", entry("Monitor", "/usr/bin/foot htop", "")),
            ("rofi", entry("Rofi", "rofi -show", "")),
        ]);

        for (name, expected) in [
            ("kitty", true),
            ("btop", true),
            ("yazi window", true),
            ("zed", false),
            ("wrapped", true),
            ("terax", true),
            ("monitor", true),
            ("rofi", true),
        ] {
            let Lookup::Found(app) = apps.named(name) else {
                panic!("{name} should be one app");
            };
            assert_eq!(app.gives_a_command_line, expected, "{name}");
        }
    }

    #[test]
    fn the_command_comes_from_the_menu_entry_with_the_address_as_one_word() {
        let apps = installed(&[
            ("zen", entry("Zen", "/opt/zen/zen-bin %u", BROWSER)),
            (
                "bee",
                entry("Bee", r#""/opt/Bee Keeper/bee" --name=%c 100%% %F"#, ""),
            ),
            (
                "ladybird",
                entry(
                    "Ladybird",
                    "flatpak run --file-forwarding org.Ladybird @@u %U @@",
                    BROWSER,
                ),
            ),
            ("game", entry("Game", "./game", "Path=/opt/my game")),
        ]);
        let command = |name: &str, address: Option<&str>| match apps.named(name) {
            Lookup::Found(app) => app.command(address),
            other => panic!("{name}: {other:?}"),
        };

        assert_eq!(command("zen", None), "/opt/zen/zen-bin");
        assert_eq!(
            command("zen", Some("https://x.org/?a=1&b='$(id)';reboot")),
            r"/opt/zen/zen-bin 'https://x.org/?a=1&b='\''$(id)'\'';reboot'"
        );
        assert_eq!(
            command("bee", None),
            "'/opt/Bee Keeper/bee' --name=Bee 100%"
        );
        assert_eq!(
            command("ladybird", Some("https://x.org")),
            "flatpak run --file-forwarding org.Ladybird @@u https://x.org @@"
        );
        assert_eq!(command("game", None), "cd '/opt/my game' && ./game");
    }

    #[test]
    fn the_shell_reads_a_quoted_word_back_unchanged() {
        for word in [
            "plain",
            "",
            "it's",
            "$(id) `id` \\ \"x\"",
            "a;b&c|d>e",
            "~/x *",
            "two\nlines",
        ] {
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", &format!("printf %s {}", quoted_for_the_shell(word))])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&output.stdout), word);
        }
    }

    #[test]
    fn the_default_browser_is_the_first_configured_one_that_is_installed() {
        let browsers = [
            ("zen", entry("Zen", "zen %u", BROWSER)),
            ("firefox", entry("Firefox", "firefox %u", BROWSER)),
            ("mpv", entry("mpv", "mpv %U", "")),
        ];

        let configured = with_default_browsers(&browsers, &["gone", "mpv", "firefox", "zen"]);
        assert_eq!(id_of(configured.default_browser()), "firefox");
        assert_eq!(
            id_of(installed(&browsers).default_browser()),
            "zen or firefox"
        );
        assert_eq!(
            id_of(installed(&browsers[1..]).default_browser()),
            "firefox"
        );
        assert_eq!(id_of(installed(&browsers[2..]).default_browser()), "none");
    }

    #[test]
    fn only_the_default_applications_section_names_the_default_browser() {
        let list = "[Added Associations]\nx-scheme-handler/https=vlc.desktop;\n\n\
                    [Default Applications]\ntext/html=kate.desktop\n\
                    x-scheme-handler/https=zen.desktop;firefox.desktop;\n";

        assert_eq!(default_browsers_in(list), ["zen", "firefox"]);
    }
}
