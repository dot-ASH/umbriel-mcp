use crate::desktop::Desktop;
use crate::handles::{CaptureHandles, RememberedCapture};
use crate::screen::{self, Area, Capture, Fingerprint};
use crate::text_search::{Search, TextMatch};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

pub const DEFAULT_WAIT: Duration = Duration::from_secs(10);
pub const LONGEST_WAIT: Duration = Duration::from_secs(30);
pub const DEFAULT_SETTLE: Duration = Duration::from_millis(500);
pub const LONGEST_SETTLE: Duration = Duration::from_secs(5);
const CHANGE_POLL: Duration = Duration::from_millis(150);
const TEXT_POLL: Duration = Duration::from_millis(250);

pub trait Tools {
    fn picture(&self, area: &Area, max_width: u32) -> Result<Capture>;
    fn read_text(&self, png: &[u8]) -> Result<String>;
    fn search_text(&self, png: &[u8], target: &str) -> Result<Search>;
    fn desktop(&self) -> Desktop;
    fn now(&self) -> Instant;
    fn pause(&self, longest: Duration);
}

pub struct LiveTools;

impl Tools for LiveTools {
    fn picture(&self, area: &Area, max_width: u32) -> Result<Capture> {
        screen::capture(area, max_width)
    }

    fn read_text(&self, png: &[u8]) -> Result<String> {
        screen::read_text(png)
    }

    fn search_text(&self, png: &[u8], target: &str) -> Result<Search> {
        screen::search_text(png, target)
    }

    fn desktop(&self) -> Desktop {
        Desktop::fresh()
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn pause(&self, longest: Duration) {
        std::thread::sleep(longest);
    }
}

struct LastSight {
    fingerprint: Fingerprint,
    captured_at: SystemTime,
}

#[derive(Default)]
pub struct Camera {
    last_sights: Mutex<HashMap<String, LastSight>>,
    window_titles: Mutex<HashMap<String, String>>,
    handles: Mutex<CaptureHandles>,
}

impl Camera {
    pub fn handles(&self) -> std::sync::MutexGuard<'_, CaptureHandles> {
        self.handles.lock().expect("capture handles lock")
    }
}

pub struct Sighting {
    pub shot: Capture,
    pub notes: Vec<String>,
    remembered: Option<RememberedCapture>,
}

impl Sighting {
    #[cfg(test)]
    pub fn handle(&self) -> Option<&str> {
        self.remembered.as_ref().map(|kept| kept.handle.as_str())
    }

    pub fn remembered(&self) -> Option<&RememberedCapture> {
        self.remembered.as_ref()
    }
}

fn title_change_note(window_id: &str, previous: Option<&str>, now: &str) -> Option<String> {
    let previous = previous?;
    (previous != now).then(|| {
        format!(
            "Window {window_id}'s title is now {now:?}; it was {previous:?} at the previous \
             capture, so it may be showing a different page or the user may be using it."
        )
    })
}

pub enum TextWait {
    Found {
        matches: Vec<TextMatch>,
        sighting: Sighting,
        after: Duration,
    },
    NotFound {
        attempts: u32,
        sighting: Sighting,
        closest: Vec<TextMatch>,
    },
}

pub enum ChangeWait {
    Settled {
        sighting: Sighting,
        changed_after: Duration,
        settled_after: Duration,
    },
    StillChanging {
        sighting: Sighting,
        changed_after: Duration,
    },
    Unchanged {
        since: SystemTime,
        compared_with_earlier_capture: bool,
    },
}

pub enum Place {
    NoHandle,
    WithHandle,
}

impl Camera {
    fn look(
        &self,
        tools: &impl Tools,
        area: &Area,
        max_width: u32,
        place: Place,
    ) -> Result<Sighting> {
        let shot = tools.picture(area, max_width)?;
        let notes = self.remember(area, &shot);
        let remembered = match place {
            Place::NoHandle => None,
            Place::WithHandle => Some(self.keep(area, &shot, tools)),
        };
        Ok(Sighting {
            shot,
            notes,
            remembered,
        })
    }

    pub fn keep(&self, area: &Area, shot: &Capture, tools: &impl Tools) -> RememberedCapture {
        let desktop = tools.desktop();
        let captured = crate::handles::CapturedArea::taken(
            area,
            crate::placement::Rect {
                x: shot.origin_x,
                y: shot.origin_y,
                width: i64::from(shot.screen_width),
                height: i64::from(shot.screen_height),
            },
            (shot.encoded_width, shot.encoded_height),
            desktop.windows().unwrap_or_default(),
            desktop.outputs().unwrap_or_default(),
        );
        RememberedCapture {
            handle: self.handles().remember(captured.clone()),
            captured,
        }
    }

    fn remember(&self, area: &Area, shot: &Capture) -> Vec<String> {
        self.last_sights.lock().expect("last sights lock").insert(
            area.key(),
            LastSight {
                fingerprint: shot.fingerprint.clone(),
                captured_at: shot.captured_at,
            },
        );
        let (Area::Window(id), Some(title)) = (area, &shot.window_title) else {
            return Vec::new();
        };
        let previous = self
            .window_titles
            .lock()
            .expect("window titles lock")
            .insert(id.clone(), title.clone());
        title_change_note(id, previous.as_deref(), title)
            .into_iter()
            .collect()
    }

    fn last_sight(&self, area: &Area) -> Option<(Fingerprint, SystemTime)> {
        self.last_sights
            .lock()
            .expect("last sights lock")
            .get(&area.key())
            .map(|sight| (sight.fingerprint.clone(), sight.captured_at))
    }

    pub fn capture(
        &self,
        tools: &impl Tools,
        area: &Area,
        max_width: u32,
        place: Place,
    ) -> Result<Sighting> {
        self.look(tools, area, max_width, place)
    }

    pub fn wait_for_text(
        &self,
        tools: &impl Tools,
        area: &Area,
        target: &str,
        timeout: Duration,
        max_width: u32,
    ) -> Result<TextWait> {
        let started = tools.now();
        let mut attempts = 0;
        loop {
            let sighting = self.look(tools, area, max_width, Place::NoHandle)?;
            attempts += 1;
            let found = tools.search_text(&sighting.shot.native_png, target)?;
            if !found.matches.is_empty() {
                return Ok(TextWait::Found {
                    matches: found.matches,
                    sighting,
                    after: tools.now().duration_since(started),
                });
            }
            if tools.now().duration_since(started) >= timeout {
                return Ok(TextWait::NotFound {
                    attempts,
                    sighting,
                    closest: found.closest,
                });
            }
            tools.pause(TEXT_POLL);
        }
    }

    pub fn wait_for_change(
        &self,
        tools: &impl Tools,
        area: &Area,
        timeout: Duration,
        settle: Duration,
        max_width: u32,
    ) -> Result<ChangeWait> {
        let started = tools.now();
        let (baseline, baseline_time, compared_with_earlier_capture) = match self.last_sight(area) {
            Some((fingerprint, time)) => (fingerprint, time, true),
            None => {
                let sighting = self.look(tools, area, max_width, Place::NoHandle)?;
                (
                    sighting.shot.fingerprint.clone(),
                    sighting.shot.captured_at,
                    false,
                )
            }
        };
        let mut latest = loop {
            let sighting = self.look(tools, area, max_width, Place::NoHandle)?;
            if sighting.shot.fingerprint.differs_from(&baseline) {
                break sighting;
            }
            if tools.now().duration_since(started) >= timeout {
                return Ok(ChangeWait::Unchanged {
                    since: baseline_time,
                    compared_with_earlier_capture,
                });
            }
            tools.pause(CHANGE_POLL);
        };
        let changed_after = tools.now().duration_since(started);
        let mut steady_since = tools.now();
        loop {
            if tools.now().duration_since(steady_since) >= settle {
                return Ok(ChangeWait::Settled {
                    sighting: latest,
                    changed_after,
                    settled_after: tools.now().duration_since(started),
                });
            }
            if tools.now().duration_since(started) >= timeout {
                return Ok(ChangeWait::StillChanging {
                    sighting: latest,
                    changed_after,
                });
            }
            tools.pause(CHANGE_POLL);
            let next = self.look(tools, area, max_width, Place::NoHandle)?;
            if next.shot.fingerprint.differs_from(&latest.shot.fingerprint) {
                steady_since = tools.now();
            }
            latest = next;
        }
    }
}

pub fn bounded(requested_ms: Option<u64>, default: Duration, longest: Duration) -> Duration {
    requested_ms
        .map(Duration::from_millis)
        .unwrap_or(default)
        .min(longest)
}

pub fn seconds(duration: Duration) -> String {
    format!("{:.1} s", duration.as_secs_f64())
}

pub fn capture_description(
    shot: &Capture,
    notes: &[String],
    remembered: &RememberedCapture,
) -> String {
    std::iter::once(shot.coordinate_note())
        .chain(std::iter::once(remembered.description()))
        .chain(notes.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn area_facts(area: &Area) -> serde_json::Value {
    match area {
        Area::WholeScreen => serde_json::json!({"kind": "screen"}),
        Area::Output(name) => serde_json::json!({"kind": "output", "output": name}),
        Area::Window(id) => serde_json::json!({"kind": "window", "window_id": id}),
        Area::Region(region) => serde_json::json!({
            "kind": "region", "x": region.x, "y": region.y,
            "width": region.width, "height": region.height
        }),
    }
}

pub fn capture_facts(
    area: &Area,
    shot: &Capture,
    notes: &[String],
    saved_to: Option<&std::path::Path>,
    remembered: &RememberedCapture,
) -> serde_json::Value {
    let unix_ms = shot
        .captured_at
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut facts = serde_json::json!({
        "capture": remembered.handle,
        "monitors": remembered.output_facts(),
        "area": area_facts(area),
        "image_width": shot.encoded_width,
        "image_height": shot.encoded_height,
        "covers": {
            "x": shot.origin_x, "y": shot.origin_y,
            "width": shot.screen_width, "height": shot.screen_height
        },
        "captured_pixels": {"width": shot.native_width, "height": shot.native_height},
        "screen_units_per_image_pixel": {
            "x": shot.screen_width as f64 / shot.encoded_width.max(1) as f64,
            "y": shot.screen_height as f64 / shot.encoded_height.max(1) as f64
        },
        "captured_at": screen::clock_time(shot.captured_at),
        "captured_at_unix_ms": unix_ms,
        "shown_on_screen": shot.shown_on_screen,
        "captured_by": shot.captured_by,
        "notes": shot.notes.iter().chain(notes).collect::<Vec<_>>(),
    });
    if let Some(path) = saved_to {
        facts["saved_to"] = serde_json::json!(path.display().to_string());
    }
    facts
}

struct ScreenText<'a> {
    found: &'a TextMatch,
    center: (i64, i64),
    top_left: (i64, i64),
    size: (i64, i64),
}

impl<'a> ScreenText<'a> {
    fn on(shot: &Capture, found: &'a TextMatch) -> ScreenText<'a> {
        let top_left = shot.screen_point(found.left, found.top);
        let bottom_right = shot.screen_point(found.left + found.width, found.top + found.height);
        ScreenText {
            found,
            center: shot.screen_point(found.center_x, found.center_y),
            top_left,
            size: (bottom_right.0 - top_left.0, bottom_right.1 - top_left.1),
        }
    }

    fn facts(&self) -> serde_json::Value {
        serde_json::json!({
            "text": self.found.text,
            "confidence": self.found.confidence,
            "similarity": self.found.similarity,
            "x": self.center.0, "y": self.center.1,
            "left": self.top_left.0, "top": self.top_left.1,
            "width": self.size.0, "height": self.size.1
        })
    }

    fn described_as_candidate(&self) -> String {
        format!(
            "{:?} ({:.0}% alike, confidence {:.0}) at screen ({}, {}) in the box {},{} {}x{}",
            self.found.text,
            self.found.similarity * 100.0,
            self.found.confidence,
            self.center.0,
            self.center.1,
            self.top_left.0,
            self.top_left.1,
            self.size.0,
            self.size.1
        )
    }

    fn described_as_match(&self) -> String {
        format!(
            "{:?} confidence {:.0} at screen ({}, {})",
            self.found.text, self.found.confidence, self.center.0, self.center.1
        )
    }
}

pub fn match_facts(shot: &Capture, matches: &[TextMatch]) -> serde_json::Value {
    matches
        .iter()
        .map(|found| ScreenText::on(shot, found).facts())
        .collect()
}

pub fn miss_described(target: &str, area: &Area, shot: &Capture, closest: &[TextMatch]) -> String {
    let missed = format!("no match for {target:?} in {}", area.describe());
    if closest.is_empty() {
        return format!("{missed}; no text was recognised there");
    }
    let candidates: Vec<String> = closest
        .iter()
        .map(|candidate| ScreenText::on(shot, candidate).described_as_candidate())
        .collect();
    format!("{missed}; closest: {}", candidates.join(", "))
}

pub fn matches_described(shot: &Capture, matches: &[TextMatch]) -> String {
    let mut lines: Vec<String> = matches
        .iter()
        .map(|found| ScreenText::on(shot, found).described_as_match())
        .collect();
    if !shot.shown_on_screen {
        lines.push(
            "The window is not currently shown, so these coordinates only apply after switching \
             to its workspace."
                .to_owned(),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_search::search_tsv;
    use serde_json::json;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    struct ScriptedTools {
        pictures: RefCell<VecDeque<(u8, u64, Option<&'static str>)>>,
        taken: RefCell<Vec<u8>>,
        found: RefCell<VecDeque<Option<&'static str>>>,
        clock: Rc<Cell<Instant>>,
    }

    fn at(unix_seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(unix_seconds)
    }

    fn tools(
        pictures: &[(u8, u64, Option<&'static str>)],
        found: &[Option<&'static str>],
    ) -> ScriptedTools {
        ScriptedTools {
            pictures: RefCell::new(pictures.iter().copied().collect()),
            taken: RefCell::new(Vec::new()),
            found: RefCell::new(found.iter().copied().collect()),
            clock: Rc::new(Cell::new(Instant::now())),
        }
    }

    fn png(shade: u8) -> Vec<u8> {
        let mut png = Vec::new();
        image::GrayImage::from_pixel(4, 4, image::Luma([shade]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png
    }

    fn tsv(text: &str) -> String {
        format!("header\n5\t1\t1\t1\t1\t1\t10\t10\t40\t10\t90\t{text}")
    }

    impl Tools for ScriptedTools {
        fn picture(&self, _area: &Area, _max_width: u32) -> Result<Capture> {
            let (shade, when, title) = self
                .pictures
                .borrow_mut()
                .pop_front()
                .unwrap_or((0, 1, None));
            self.taken.borrow_mut().push(shade);
            let mut capture = Capture::from_png(&png(shade), (0, 0), 1024)?;
            capture.captured_at = at(when);
            capture.window_title = title.map(str::to_owned);
            Ok(capture)
        }

        fn read_text(&self, _png: &[u8]) -> Result<String> {
            Ok("recognised".to_owned())
        }

        fn search_text(&self, _png: &[u8], target: &str) -> Result<Search> {
            let outcome = self.found.borrow_mut().pop_front().unwrap_or(None);
            Ok(match outcome {
                Some(verbatim) => search_tsv(&tsv(verbatim), target, 1.0),
                None => search_tsv(&tsv("near"), target, 1.0),
            })
        }

        fn desktop(&self) -> Desktop {
            let outputs = json!([
                {"name": "HDMI-A-1", "enabled": true, "position": {"x": 0, "y": 0},
                 "logical_size": {"width": 1920, "height": 1080}},
                {"name": "DP-1", "enabled": true, "position": {"x": 1920, "y": 0},
                 "logical_size": {"width": 1920, "height": 1080}}
            ]);
            let windows = json!([
                {"id": "editor", "app_id": "zed", "title": "main.rs", "output": "HDMI-A-1",
                 "workspace": "HDMI-A-1:1", "visible": true, "x": 0, "y": 30, "w": 1920, "h": 1050}
            ]);
            Desktop::from_listings(&[("outputs", outputs), ("windows", windows)])
        }

        fn now(&self) -> Instant {
            self.clock.get()
        }

        fn pause(&self, longest: Duration) {
            self.clock.set(self.clock.get() + longest);
        }
    }

    fn watched_window() -> Area {
        Area::Window("editor".to_owned())
    }

    #[test]
    fn a_wait_for_change_takes_no_handle_itself() {
        let camera = Camera::default();
        let tools = tools(
            &[(10, 1, None), (10, 2, None), (200, 3, None), (200, 4, None)],
            &[],
        );

        let taken = camera
            .wait_for_change(
                &tools,
                &watched_window(),
                Duration::from_secs(5),
                Duration::from_millis(150),
                1024,
            )
            .unwrap();

        let ChangeWait::Settled {
            sighting,
            changed_after,
            ..
        } = taken
        else {
            panic!("expected a settled picture")
        };
        assert_eq!(changed_after, Duration::from_millis(150));
        assert!(sighting.handle().is_none());
        assert!(camera.handles().recall("c1").is_err());
    }

    #[test]
    fn keeping_a_picture_allocates_exactly_one_handle() {
        let camera = Camera::default();
        let tools = tools(&[(10, 1, None), (10, 2, None), (200, 3, None)], &[]);
        let taken = camera
            .wait_for_change(
                &tools,
                &watched_window(),
                Duration::from_secs(5),
                Duration::ZERO,
                1024,
            )
            .unwrap();
        let ChangeWait::Settled { sighting, .. } = taken else {
            panic!("expected a settled picture")
        };

        let kept = camera.keep(&watched_window(), &sighting.shot, &tools);

        assert_eq!(kept.handle, "c1");
        assert!(camera.handles().recall("c2").is_err());
    }

    #[test]
    fn waiting_for_text_takes_no_handle_and_times_the_wait_on_the_clock() {
        let camera = Camera::default();
        let tools = tools(&[(10, 1, None), (10, 2, None)], &[None, Some("Save")]);

        let taken = camera
            .wait_for_text(
                &tools,
                &watched_window(),
                "Save",
                Duration::from_secs(5),
                1024,
            )
            .unwrap();

        let TextWait::Found {
            matches,
            sighting,
            after,
        } = taken
        else {
            panic!("expected text to be found")
        };
        assert_eq!(matches[0].text, "Save");
        assert_eq!(after, TEXT_POLL);
        assert_eq!(sighting.handle(), None);
        assert!(
            camera
                .handles()
                .recall("c1")
                .unwrap_err()
                .contains("unknown capture")
        );
    }

    #[test]
    fn a_text_wait_that_runs_out_reports_the_last_look_and_the_closest_text() {
        let camera = Camera::default();
        let tools = tools(
            &[
                (10, 1, None),
                (10, 2, None),
                (10, 3, None),
                (10, 4, None),
                (10, 5, None),
            ],
            &[None, None, None, None, None],
        );

        let taken = camera
            .wait_for_text(
                &tools,
                &watched_window(),
                "Save",
                Duration::from_secs(1),
                1024,
            )
            .unwrap();

        let TextWait::NotFound {
            attempts,
            sighting,
            closest,
        } = taken
        else {
            panic!("expected no match")
        };
        assert_eq!(attempts, 5);
        assert_eq!(sighting.shot.captured_at, at(5));
        assert!(!closest.is_empty());
    }

    #[test]
    fn an_unchanged_wait_says_what_it_compared_with() {
        let camera = Camera::default();
        let tools = tools(&[(10, 1, None), (10, 1, None)], &[]);

        let taken = camera
            .wait_for_change(
                &tools,
                &watched_window(),
                Duration::from_secs(1),
                Duration::ZERO,
                1024,
            )
            .unwrap();

        let ChangeWait::Unchanged {
            since,
            compared_with_earlier_capture,
        } = taken
        else {
            panic!("expected no change")
        };
        assert_eq!(since, at(1));
        assert!(!compared_with_earlier_capture);
    }

    #[test]
    fn a_still_changing_wait_returns_its_latest_picture() {
        let camera = Camera::default();
        let tools = tools(
            &[
                (10, 1, None),
                (200, 1, None),
                (100, 1, None),
                (220, 1, None),
            ],
            &[],
        );

        let taken = camera
            .wait_for_change(
                &tools,
                &watched_window(),
                Duration::from_millis(300),
                Duration::from_secs(5),
                1024,
            )
            .unwrap();

        let ChangeWait::StillChanging { sighting, .. } = taken else {
            panic!("expected a still changing picture")
        };
        assert!(sighting.handle().is_none());
    }

    #[test]
    fn a_window_title_change_is_noted_on_the_next_picture_and_not_before() {
        let camera = Camera::default();
        let tools = tools(
            &[
                (10, 1, Some("HRMS")),
                (10, 2, Some("HRMS")),
                (10, 3, Some("WhatsApp")),
            ],
            &[],
        );

        let first = camera
            .capture(&tools, &watched_window(), 1024, Place::NoHandle)
            .unwrap();
        let same = camera
            .capture(&tools, &watched_window(), 1024, Place::NoHandle)
            .unwrap();
        let renamed = camera
            .capture(&tools, &watched_window(), 1024, Place::NoHandle)
            .unwrap();

        assert!(first.notes.is_empty());
        assert!(same.notes.is_empty());
        assert!(renamed.notes[0].contains("\"WhatsApp\""));
    }

    #[test]
    fn a_capture_with_a_handle_records_the_area_it_came_from() {
        let camera = Camera::default();
        let tools = tools(&[(10, 1, None), (10, 2, None)], &[]);

        let sighting = camera
            .capture(&tools, &watched_window(), 1024, Place::WithHandle)
            .unwrap();
        let region = camera
            .capture(
                &tools,
                &Area::Region(crate::screen::Region {
                    x: 100,
                    y: 100,
                    width: 10,
                    height: 10,
                }),
                1024,
                Place::WithHandle,
            )
            .unwrap();

        let kept = sighting.remembered().unwrap();
        assert_eq!(kept.handle, "c1");
        assert_eq!(kept.output_facts().as_array().unwrap().len(), 1);
        assert_eq!(region.handle(), Some("c2"));
    }
}
