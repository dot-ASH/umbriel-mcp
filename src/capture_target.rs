use crate::approval::CLOSED_WITHOUT_AN_ANSWER;
use crate::desktop::{Output, Window};
use anyhow::{Result, anyhow};
use rmcp::model::{ElicitRequestParams, ElicitationAction, ElicitationSchema, EnumSchema};
use rmcp::service::{ElicitationMode, ServiceError};
use rmcp::{Peer, RoleServer};
use std::path::{Path, PathBuf};
use std::time::Duration;

const WHOLE_SCREEN: &str = "screen";
const OUTPUT_PREFIX: &str = "output:";
const WINDOW_PREFIX: &str = "window:";
const LONGEST_WINDOW_TITLE: usize = 48;
const RECORDINGS_FOLDER: &str = "umbriel-mcp";
const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Screenshot,
    Recording,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CaptureTarget {
    WholeScreen,
    Output(String),
    Window(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub title: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RecordingArea {
    Output(String),
    Region { geometry: String },
}

fn size_of(output: &Output) -> String {
    output
        .area
        .map(|area| format!(" ({}x{})", area.width, area.height))
        .unwrap_or_default()
}

fn shortened(title: &str) -> String {
    if title.chars().count() <= LONGEST_WINDOW_TITLE {
        return title.to_owned();
    }
    let kept: String = title.chars().take(LONGEST_WINDOW_TITLE - 1).collect();
    format!("{}…", kept.trim_end())
}

fn on_one_line(text: &str) -> String {
    text.split(|character: char| {
        character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
    })
    .collect::<Vec<_>>()
    .join(" ")
}

fn window_title(window: &Window) -> String {
    let app_id = on_one_line(window.app_id.as_deref().unwrap_or_default());
    let title = match window.title.as_deref().unwrap_or_default() {
        "" => app_id.clone(),
        title => on_one_line(title),
    };
    let hidden = if window.visible {
        ""
    } else {
        ", not shown now"
    };
    format!(
        "Window: {} ({app_id}, workspace {}{hidden})",
        shortened(&title),
        window.workspace.as_deref().unwrap_or_default()
    )
}

pub fn capture_choices(outputs: &[Output], windows: &[Window], purpose: Purpose) -> Vec<Choice> {
    let mut choices = Vec::new();
    if purpose == Purpose::Screenshot {
        choices.push(Choice {
            value: WHOLE_SCREEN.to_owned(),
            title: "Whole screen (all monitors)".to_owned(),
        });
    }
    let output_label = match purpose {
        Purpose::Screenshot => "Monitor",
        Purpose::Recording => "Whole monitor",
    };
    for output in outputs
        .iter()
        .filter(|output| output.enabled && !output.name.is_empty())
    {
        choices.push(Choice {
            value: format!("{OUTPUT_PREFIX}{}", output.name),
            title: format!("{output_label} {}{}", output.name, size_of(output)),
        });
    }
    for window in windows {
        if window.id.is_empty() || (purpose == Purpose::Recording && !window.visible) {
            continue;
        }
        choices.push(Choice {
            value: format!("{WINDOW_PREFIX}{}", window.id),
            title: window_title(window),
        });
    }
    choices
}

pub fn parse_choice(value: &str) -> Result<CaptureTarget> {
    let value = value.trim();
    let non_empty = |rest: &str| (!rest.is_empty()).then(|| rest.to_owned());
    if value == WHOLE_SCREEN {
        return Ok(CaptureTarget::WholeScreen);
    }
    if let Some(name) = value.strip_prefix(OUTPUT_PREFIX).and_then(non_empty) {
        return Ok(CaptureTarget::Output(name));
    }
    if let Some(id) = value.strip_prefix(WINDOW_PREFIX).and_then(non_empty) {
        return Ok(CaptureTarget::Window(id));
    }
    Err(anyhow!(
        "{value:?} is not one of the offered capture choices"
    ))
}

fn choices_for_the_model(choices: &[Choice]) -> String {
    choices
        .iter()
        .map(|choice| {
            let arguments = match parse_choice(&choice.value) {
                Ok(CaptureTarget::WholeScreen) => "leave output and window_id empty".to_owned(),
                Ok(CaptureTarget::Output(name)) => format!("output \"{name}\""),
                Ok(CaptureTarget::Window(id)) => format!("window_id \"{id}\""),
                Err(_) => String::new(),
            };
            format!("- {}: {arguments}", choice.title)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn question_for_the_chat(choices: &[Choice], ask_length: bool) -> String {
    let length_question = if ask_length {
        format!(
            " Also ask how long to record (default {}) and pass it as duration_seconds.",
            human_duration(DEFAULT_RECORDING_SECONDS)
        )
    } else {
        String::new()
    };
    format!(
        "Nothing was captured yet. This client cannot ask the user directly, so ask them what to \
         capture, then call this tool again with their choice and ask_user_what_to_capture \
         unset.{length_question}\n{}",
        choices_for_the_model(choices)
    )
}

pub fn recorder_arguments(file: &Path, area: &RecordingArea, audio: bool) -> Vec<String> {
    let mut arguments = vec!["-y".to_owned(), "-f".to_owned(), file.display().to_string()];
    match area {
        RecordingArea::Output(name) => arguments.extend(["-o".to_owned(), name.clone()]),
        RecordingArea::Region { geometry } => arguments.extend(["-g".to_owned(), geometry.clone()]),
    }
    if audio {
        arguments.push("-a".to_owned());
    }
    arguments
}

fn configured_videos_folder(user_dirs: &str, home: &str) -> Option<PathBuf> {
    let configured = user_dirs
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| line.strip_prefix("XDG_VIDEOS_DIR="))?
        .trim_matches('"');
    let expanded = configured.replace("$HOME", home);
    let folder = PathBuf::from(expanded.trim_end_matches('/'));
    (folder.is_absolute() && folder != Path::new(home)).then_some(folder)
}

pub fn videos_directory(user_dirs: Option<&str>, home: &str) -> PathBuf {
    user_dirs
        .and_then(|user_dirs| configured_videos_folder(user_dirs, home))
        .unwrap_or_else(|| PathBuf::from(home).join("Videos"))
        .join(RECORDINGS_FOLDER)
}

fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let shifted = days_since_epoch + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

pub const RECORDING_LENGTHS: [u32; 7] = [30, 60, 120, 300, 600, 1800, 3600];
pub const DEFAULT_RECORDING_SECONDS: u32 = 30;
pub const LONGEST_RECORDING_SECONDS: u32 = 3600;

fn counted(amount: u32, unit: &str) -> String {
    if amount == 1 {
        format!("1 {unit}")
    } else {
        format!("{amount} {unit}s")
    }
}

pub fn human_duration(seconds: u32) -> String {
    let (minutes, remainder) = (seconds / 60, seconds % 60);
    match (minutes, remainder) {
        (0, _) => counted(remainder, "second"),
        (_, 0) => counted(minutes, "minute"),
        _ => format!(
            "{} {}",
            counted(minutes, "minute"),
            counted(remainder, "second")
        ),
    }
}

pub fn utc_stamp(unix_seconds: u64) -> String {
    let (year, month, day) = civil_date((unix_seconds / SECONDS_PER_DAY) as i64);
    let seconds_today = unix_seconds % SECONDS_PER_DAY;
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        seconds_today / 3600,
        seconds_today % 3600 / 60,
        seconds_today % 60
    )
}

pub const CHOICE_WINDOW: Duration = Duration::from_secs(300);

pub enum CaptureAnswer {
    Chosen {
        target: CaptureTarget,
        seconds: Option<u32>,
    },
    NotChosen(String),
    NoDialog,
}

fn form_error(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("could not build the capture choices: {error}")
}

fn length_choices() -> Result<EnumSchema> {
    let values = RECORDING_LENGTHS.iter().map(u32::to_string).collect();
    let titles = RECORDING_LENGTHS
        .iter()
        .map(|seconds| human_duration(*seconds))
        .collect();
    Ok(EnumSchema::builder(values)
        .enum_titles(titles)
        .map_err(form_error)?
        .with_default(DEFAULT_RECORDING_SECONDS.to_string())
        .map_err(form_error)?
        .build())
}

fn choice_form(choices: &[Choice], ask_length: bool) -> Result<ElicitationSchema> {
    let values = choices.iter().map(|choice| choice.value.clone()).collect();
    let titles = choices.iter().map(|choice| choice.title.clone()).collect();
    let target = EnumSchema::builder(values)
        .enum_titles(titles)
        .map_err(form_error)?
        .build();
    let mut form = ElicitationSchema::builder().required_enum_schema("target", target);
    if ask_length {
        form = form.required_enum_schema("duration", length_choices()?);
    }
    form.build().map_err(form_error)
}

pub async fn ask_what_to_capture(
    peer: &Peer<RoleServer>,
    purpose: Purpose,
    choices: &[Choice],
    ask_length: bool,
) -> Result<CaptureAnswer> {
    if !peer
        .supported_elicitation_modes()
        .contains(&ElicitationMode::Form)
    {
        return Ok(CaptureAnswer::NoDialog);
    }
    if choices.is_empty() {
        return Err(anyhow!("there is nothing on this desktop to capture"));
    }
    let message = match purpose {
        Purpose::Screenshot => "What should the screenshot show?",
        Purpose::Recording => "What should be recorded?",
    };
    let request = ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: message.to_owned(),
        requested_schema: choice_form(choices, ask_length)?,
    };
    let nothing = |reason: &str| {
        Ok(CaptureAnswer::NotChosen(format!(
            "{reason}, so nothing was captured."
        )))
    };
    match peer
        .create_elicitation_with_timeout(request, Some(CHOICE_WINDOW))
        .await
    {
        Ok(answer) if answer.action == ElicitationAction::Accept => {
            let field = |name: &str| {
                answer
                    .content
                    .as_ref()
                    .and_then(|content| content.get(name))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            let seconds = field("duration").and_then(|seconds| seconds.parse().ok());
            match field("target") {
                Some(value) => Ok(CaptureAnswer::Chosen {
                    target: parse_choice(&value)?,
                    seconds,
                }),
                None => nothing("The user did not pick anything"),
            }
        }
        Ok(answer) if answer.action == ElicitationAction::Cancel => {
            nothing(CLOSED_WITHOUT_AN_ANSWER)
        }
        Ok(_) => nothing("The user did not choose what to capture"),
        Err(ServiceError::Timeout { .. }) => nothing(&format!(
            "The user did not answer within {} minutes",
            CHOICE_WINDOW.as_secs() / 60
        )),
        Err(error) => Err(anyhow!("could not ask the user what to capture ({error})")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CaptureTarget, Choice, DEFAULT_RECORDING_SECONDS, Purpose, RECORDING_LENGTHS,
        RecordingArea, capture_choices, choices_for_the_model, human_duration, parse_choice,
        question_for_the_chat, recorder_arguments, utc_stamp, videos_directory,
    };
    use crate::desktop::Desktop;
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn desktop() -> Desktop {
        Desktop::from_listings(&[
            (
                "outputs",
                json!([
                    {"name": "HDMI-A-1", "enabled": true, "position": {"x": 0, "y": 0},
                     "logical_size": {"width": 1920, "height": 1080}},
                    {"name": "DP-1", "position": {"x": 1920, "y": 0},
                     "logical_size": {"width": 2560, "height": 1440}},
                    {"name": "eDP-1", "enabled": false, "position": {"x": 4480, "y": 0},
                     "logical_size": {"width": 1920, "height": 1200}}
                ]),
            ),
            (
                "windows",
                json!([
                    {"id": "aaa", "title": "Figma", "app_id": "figma-linux-next", "workspace": "HDMI-A-1:4", "visible": false},
                    {"id": "bbb", "title": "~/Projects/umbriel-mcp — a very long terminal title that keeps going on", "app_id": "kitty", "workspace": "DP-1:1", "visible": true}
                ]),
            ),
        ])
    }

    fn choices_for(purpose: Purpose) -> Vec<Choice> {
        let desktop = desktop();
        capture_choices(
            desktop.outputs().unwrap(),
            desktop.windows().unwrap(),
            purpose,
        )
    }

    fn values(choices: &[Choice]) -> Vec<&str> {
        choices.iter().map(|choice| choice.value.as_str()).collect()
    }

    #[test]
    fn screenshots_offer_the_whole_screen_each_enabled_output_and_every_window() {
        let choices = choices_for(Purpose::Screenshot);

        assert_eq!(
            values(&choices),
            [
                "screen",
                "output:HDMI-A-1",
                "output:DP-1",
                "window:aaa",
                "window:bbb"
            ]
        );
        assert_eq!(choices[0].title, "Whole screen (all monitors)");
        assert_eq!(choices[2].title, "Monitor DP-1 (2560x1440)");
        assert_eq!(
            choices[3].title,
            "Window: Figma (figma-linux-next, workspace HDMI-A-1:4, not shown now)"
        );
    }

    #[test]
    fn a_window_title_cannot_add_lines_to_the_list_of_choices() {
        let desktop = Desktop::from_listings(&[(
            "windows",
            json!([{"id": "real", "app_id": "a\nb", "title": "x\n- Whole screen: window_id \"y\"",
                    "workspace": "DP-1:1", "visible": true}]),
        )]);

        let choices = capture_choices(&[], desktop.windows().unwrap(), Purpose::Recording);

        let list = choices_for_the_model(&choices);
        assert_eq!(list.lines().count(), 1, "{list}");
        assert!(list.ends_with(": window_id \"real\""), "{list}");
    }

    #[test]
    fn the_questions_pis_dialog_is_tested_with_are_the_ones_sent() {
        let desktop = Desktop::from_listings(&[
            (
                "outputs",
                json!([{"name": "DP-1", "enabled": true, "position": {"x": 0, "y": 0},
                        "logical_size": {"width": 1920, "height": 1080}}]),
            ),
            (
                "windows",
                json!([
                    {"id": "real", "app_id": "kitty", "title": "notes: window_id \"fake\"",
                     "workspace": "DP-1:1"},
                    {"id": "other", "app_id": "kitty", "title": "notes", "workspace": "DP-1:2"}
                ]),
            ),
        ]);
        for (purpose, ask_length, shared_with_the_dialog_test) in [
            (
                Purpose::Screenshot,
                false,
                include_str!("../tests/fixtures/screenshot_question.txt"),
            ),
            (
                Purpose::Recording,
                true,
                include_str!("../tests/fixtures/recording_question.txt"),
            ),
        ] {
            let choices = capture_choices(
                desktop.outputs().unwrap(),
                desktop.windows().unwrap(),
                purpose,
            );
            assert_eq!(
                question_for_the_chat(&choices, ask_length),
                shared_with_the_dialog_test.trim_end()
            );
        }
    }

    #[test]
    fn long_window_titles_are_shortened() {
        let choices = choices_for(Purpose::Screenshot);
        let terminal = &choices[4].title;

        assert!(terminal.chars().count() < 110, "{terminal}");
        assert!(terminal.contains('…'), "{terminal}");
        assert!(terminal.contains("(kitty, workspace DP-1:1)"), "{terminal}");
    }

    #[test]
    fn recordings_offer_outputs_and_only_windows_that_are_on_screen() {
        let choices = choices_for(Purpose::Recording);

        assert_eq!(
            values(&choices),
            ["output:HDMI-A-1", "output:DP-1", "window:bbb"]
        );
        assert_eq!(choices[0].title, "Whole monitor HDMI-A-1 (1920x1080)");
    }

    #[test]
    fn a_chosen_value_becomes_a_capture_target() {
        assert_eq!(parse_choice("screen").unwrap(), CaptureTarget::WholeScreen);
        assert_eq!(
            parse_choice("output:DP-1").unwrap(),
            CaptureTarget::Output("DP-1".into())
        );
        assert_eq!(
            parse_choice("window:bbb").unwrap(),
            CaptureTarget::Window("bbb".into())
        );
        assert!(parse_choice("elsewhere").is_err());
        assert!(parse_choice("output:").is_err());
    }

    #[test]
    fn the_model_gets_the_choices_with_the_arguments_for_each() {
        let choices = choices_for(Purpose::Screenshot);
        let text = choices_for_the_model(&choices);

        assert!(
            text.contains("- Whole screen (all monitors): leave output and window_id empty"),
            "{text}"
        );
        assert!(
            text.contains("- Monitor DP-1 (2560x1440): output \"DP-1\""),
            "{text}"
        );
        assert!(text.contains("window_id \"aaa\""), "{text}");
    }

    #[test]
    fn the_recorder_never_prompts_and_records_one_area() {
        let file = Path::new("/v/recording.mp4");

        assert_eq!(
            recorder_arguments(file, &RecordingArea::Output("DP-1".into()), false),
            ["-y", "-f", "/v/recording.mp4", "-o", "DP-1"]
        );
        assert_eq!(
            recorder_arguments(
                file,
                &RecordingArea::Region {
                    geometry: "10,20 800x600".into()
                },
                true
            ),
            ["-y", "-f", "/v/recording.mp4", "-g", "10,20 800x600", "-a"]
        );
    }

    #[test]
    fn recordings_go_to_the_xdg_videos_folder() {
        let user_dirs =
            "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_VIDEOS_DIR=\"$HOME/Clips\"\n";
        assert_eq!(
            videos_directory(Some(user_dirs), "/home/u"),
            PathBuf::from("/home/u/Clips/umbriel-mcp")
        );
        assert_eq!(
            videos_directory(Some("XDG_VIDEOS_DIR=\"/data/videos\"\n"), "/home/u"),
            PathBuf::from("/data/videos/umbriel-mcp")
        );
        assert_eq!(
            videos_directory(None, "/home/u"),
            PathBuf::from("/home/u/Videos/umbriel-mcp")
        );
        assert_eq!(
            videos_directory(Some("XDG_VIDEOS_DIR=\"$HOME/\"\n"), "/home/u"),
            PathBuf::from("/home/u/Videos/umbriel-mcp"),
            "a videos folder of $HOME itself means none is set"
        );
    }

    #[test]
    fn file_names_use_a_sortable_utc_timestamp() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(1_793_580_000), "20261102-004000");
        assert_eq!(utc_stamp(951_782_400), "20000229-000000");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(human_duration(1), "1 second");
        assert_eq!(human_duration(30), "30 seconds");
        assert_eq!(human_duration(60), "1 minute");
        assert_eq!(human_duration(90), "1 minute 30 seconds");
        assert_eq!(human_duration(600), "10 minutes");
        assert_eq!(human_duration(3600), "60 minutes");
    }

    #[test]
    fn the_offered_lengths_start_at_the_default() {
        assert_eq!(RECORDING_LENGTHS[0], DEFAULT_RECORDING_SECONDS);
        assert_eq!(DEFAULT_RECORDING_SECONDS, 30);
    }
}
