use crate::desktop::Desktop;
use crate::handles::{CaptureHandles, CapturedArea, RememberedCapture};
use crate::screen::{self, Area, Capture, Fingerprint};
use crate::text_search::{Search, TextMatch};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

const DEFAULT_WAIT: Duration = Duration::from_secs(10);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const DEFAULT_SETTLE: Duration = Duration::from_millis(500);
const LONGEST_SETTLE: Duration = Duration::from_secs(5);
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

struct Sighting {
    shot: Capture,
    notes: Vec<String>,
}

#[derive(Debug)]
pub struct Answer {
    pub picture: Option<Vec<u8>>,
    pub text: String,
    pub facts: Value,
}

pub struct CaptureOrder<'a> {
    pub area: &'a Area,
    pub max_width: Option<u32>,
    pub save_to: Option<&'a str>,
}

#[derive(Debug)]
pub struct NothingToClick {
    pub reason: String,
    pub facts: Option<Value>,
}

impl From<anyhow::Error> for NothingToClick {
    fn from(error: anyhow::Error) -> Self {
        Self {
            reason: format!("{error:#}"),
            facts: None,
        }
    }
}

impl CaptureOrder<'_> {
    fn max_width(&self) -> u32 {
        self.max_width.unwrap_or(screen::DEFAULT_MAX_WIDTH)
    }

    fn save(&self, shot: &Capture) -> Result<Option<std::path::PathBuf>> {
        self.save_to
            .map(|path| crate::saving::save_png(path, &shot.native_png))
            .transpose()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct TextOnScreen {
    pub text: String,
    pub center: (i64, i64),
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

pub struct TextWait {
    area: Area,
    target: String,
    timeout: Duration,
    sighting: Sighting,
    ended: TextWaitEnd,
}

enum TextWaitEnd {
    Found {
        matches: Vec<TextMatch>,
        after: Duration,
    },
    NotFound {
        attempts: u32,
        closest: Vec<TextMatch>,
    },
}

impl TextWait {
    pub fn answer(self, why_nothing_changed: impl FnOnce(&Area) -> String) -> Answer {
        let shot = &self.sighting.shot;
        let area = &self.area;
        match &self.ended {
            TextWaitEnd::Found { matches, after } => {
                let mut lines = vec![
                    format!("{:?} appeared after {}.", self.target, seconds(*after)),
                    matches_described(shot, matches),
                ];
                lines.extend(self.sighting.notes.iter().cloned());
                Answer {
                    picture: None,
                    text: lines.join("\n"),
                    facts: json!({
                        "found": true,
                        "after_ms": after.as_millis() as u64,
                        "area": area_facts(area),
                        "matches": match_facts(shot, matches),
                    }),
                }
            }
            TextWaitEnd::NotFound { attempts, closest } => {
                let why = why_nothing_changed(area);
                Answer {
                    picture: None,
                    text: format!(
                        "{} within {} ({attempts} looks). Why: {why}.",
                        miss_described(&self.target, area, shot, closest),
                        seconds(self.timeout)
                    ),
                    facts: json!({
                        "found": false,
                        "area": area_facts(area),
                        "matches": [],
                        "closest": match_facts(shot, closest),
                        "why": why,
                    }),
                }
            }
        }
    }
}

pub struct ChangeWait {
    area: Area,
    timeout: Duration,
    ended: ChangeWaitEnd,
}

enum ChangeWaitEnd {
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

fn where_it_was_taken(area: &Area, shot: &Capture, tools: &impl Tools) -> CapturedArea {
    let desktop = tools.desktop();
    CapturedArea::taken(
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
    )
}

impl Camera {
    fn look(&self, tools: &impl Tools, area: &Area, max_width: u32) -> Result<Sighting> {
        let shot = tools.picture(area, max_width)?;
        let notes = self.remember(area, &shot);
        Ok(Sighting { shot, notes })
    }

    fn keep(&self, captured: CapturedArea) -> RememberedCapture {
        RememberedCapture {
            handle: self.handles().remember(captured.clone()),
            captured,
        }
    }

    pub fn screenshot(&self, tools: &impl Tools, order: &CaptureOrder) -> Result<Answer> {
        self.answer_with_picture(tools, order, |_| Ok(None))
    }

    pub fn screenshot_with_text(&self, tools: &impl Tools, order: &CaptureOrder) -> Result<Answer> {
        self.answer_with_picture(tools, order, |shot| {
            tools.read_text(&shot.native_png).map(Some)
        })
    }

    fn answer_with_picture(
        &self,
        tools: &impl Tools,
        order: &CaptureOrder,
        read: impl FnOnce(&Capture) -> Result<Option<String>>,
    ) -> Result<Answer> {
        let Sighting { shot, notes } = self.look(tools, order.area, order.max_width())?;
        let captured = where_it_was_taken(order.area, &shot, tools);
        let recognised = read(&shot)?;
        let picture = shot.jpeg()?;
        let saved_to = order.save(&shot)?;
        let remembered = self.keep(captured);
        let mut text = capture_description(&shot, &notes, &remembered);
        let mut facts = capture_facts(order.area, &shot, &notes, &remembered);
        if let Some(path) = saved_to {
            text.push_str(&format!(
                "\nSaved the full-resolution capture to {}.",
                path.display()
            ));
            facts["saved_to"] = json!(path.display().to_string());
        }
        if let Some(recognised) = recognised {
            text.push_str(&format!("\n\nOCR text:\n{recognised}"));
            facts["text"] = json!(recognised);
        }
        Ok(Answer {
            picture: Some(picture),
            text,
            facts,
        })
    }

    pub fn find_text(&self, tools: &impl Tools, area: &Area, target: &str) -> Result<Answer> {
        let shot = self.look(tools, area, screen::DEFAULT_MAX_WIDTH)?.shot;
        let found = tools.search_text(&shot.native_png, target)?;
        Ok(Answer {
            picture: None,
            text: if found.matches.is_empty() {
                miss_described(target, area, &shot, &found.closest)
            } else {
                matches_described(&shot, &found.matches)
            },
            facts: json!({
                "area": area_facts(area),
                "matches": match_facts(&shot, &found.matches),
                "closest": match_facts(&shot, &found.closest),
            }),
        })
    }

    pub fn text_to_click(
        &self,
        tools: &impl Tools,
        area: &Area,
        target: &str,
    ) -> Result<TextOnScreen, NothingToClick> {
        let shot = self.look(tools, area, screen::DEFAULT_MAX_WIDTH)?.shot;
        if !shot.shown_on_screen {
            return Err(NothingToClick {
                reason: format!(
                    "{} is not on screen, so a click would land on whatever covers it; switch to \
                     its workspace or call focus_window first",
                    area.describe()
                ),
                facts: None,
            });
        }
        let found = tools.search_text(&shot.native_png, target)?;
        let best = found.matches.first().ok_or_else(|| NothingToClick {
            reason: miss_described(target, area, &shot, &found.closest),
            facts: Some(json!({
                "area": area_facts(area),
                "closest": match_facts(&shot, &found.closest),
            })),
        })?;
        let equally_good = &found.matches[..found.equally_good_count];
        if equally_good.len() > 1 {
            return Err(NothingToClick {
                reason: several_described(target, area, &shot, equally_good),
                facts: Some(json!({
                    "area": area_facts(area),
                    "matches": match_facts(&shot, equally_good),
                })),
            });
        }
        Ok(TextOnScreen {
            text: best.text.clone(),
            center: shot.screen_point(best.center_x, best.center_y),
        })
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

    pub fn wait_for_text(
        &self,
        tools: &impl Tools,
        area: &Area,
        target: &str,
        timeout_ms: Option<u64>,
    ) -> Result<TextWait> {
        let timeout = bounded(timeout_ms, DEFAULT_WAIT, LONGEST_WAIT);
        let started = tools.now();
        let mut attempts = 0;
        loop {
            let sighting = self.look(tools, area, screen::DEFAULT_MAX_WIDTH)?;
            attempts += 1;
            let found = tools.search_text(&sighting.shot.native_png, target)?;
            let waited = tools.now().duration_since(started);
            let ended = if !found.matches.is_empty() {
                TextWaitEnd::Found {
                    matches: found.matches,
                    after: waited,
                }
            } else if waited >= timeout {
                TextWaitEnd::NotFound {
                    attempts,
                    closest: found.closest,
                }
            } else {
                tools.pause(TEXT_POLL);
                continue;
            };
            return Ok(TextWait {
                area: area.clone(),
                target: target.to_owned(),
                timeout,
                sighting,
                ended,
            });
        }
    }

    pub fn wait_for_change(
        &self,
        tools: &impl Tools,
        area: &Area,
        timeout_ms: Option<u64>,
        settle_ms: Option<u64>,
    ) -> Result<ChangeWait> {
        let timeout = bounded(timeout_ms, DEFAULT_WAIT, LONGEST_WAIT);
        let settle = bounded(settle_ms, DEFAULT_SETTLE, LONGEST_SETTLE);
        Ok(ChangeWait {
            area: area.clone(),
            timeout,
            ended: self.watch_until_settled(tools, area, timeout, settle)?,
        })
    }

    fn watch_until_settled(
        &self,
        tools: &impl Tools,
        area: &Area,
        timeout: Duration,
        settle: Duration,
    ) -> Result<ChangeWaitEnd> {
        let started = tools.now();
        let (baseline, baseline_time, compared_with_earlier_capture) = match self.last_sight(area) {
            Some((fingerprint, time)) => (fingerprint, time, true),
            None => {
                let sighting = self.look(tools, area, screen::DEFAULT_MAX_WIDTH)?;
                (
                    sighting.shot.fingerprint.clone(),
                    sighting.shot.captured_at,
                    false,
                )
            }
        };
        let mut latest = loop {
            let sighting = self.look(tools, area, screen::DEFAULT_MAX_WIDTH)?;
            if sighting.shot.fingerprint.differs_from(&baseline) {
                break sighting;
            }
            if tools.now().duration_since(started) >= timeout {
                return Ok(ChangeWaitEnd::Unchanged {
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
                return Ok(ChangeWaitEnd::Settled {
                    sighting: latest,
                    changed_after,
                    settled_after: tools.now().duration_since(started),
                });
            }
            if tools.now().duration_since(started) >= timeout {
                return Ok(ChangeWaitEnd::StillChanging {
                    sighting: latest,
                    changed_after,
                });
            }
            tools.pause(CHANGE_POLL);
            let next = self.look(tools, area, screen::DEFAULT_MAX_WIDTH)?;
            if next.shot.fingerprint.differs_from(&latest.shot.fingerprint) {
                steady_since = tools.now();
            }
            latest = next;
        }
    }

    pub fn answer_to_change(
        &self,
        tools: &impl Tools,
        wait: ChangeWait,
        why_nothing_changed: impl FnOnce(&Area) -> String,
    ) -> Result<Answer> {
        let area = &wait.area;
        let (Sighting { shot, notes }, summary, change) = match wait.ended {
            ChangeWaitEnd::Settled {
                sighting,
                changed_after,
                settled_after,
            } => (
                sighting,
                format!(
                    "{} changed after {} and settled after {}.",
                    area.describe(),
                    seconds(changed_after),
                    seconds(settled_after)
                ),
                json!({
                    "changed": true, "settled": true,
                    "changed_after_ms": changed_after.as_millis() as u64,
                    "settled_after_ms": settled_after.as_millis() as u64,
                }),
            ),
            ChangeWaitEnd::StillChanging {
                sighting,
                changed_after,
            } => (
                sighting,
                format!(
                    "{} changed after {} but was still changing at the {} timeout (an animation \
                     or a loading indicator); this is the latest picture.",
                    area.describe(),
                    seconds(changed_after),
                    seconds(wait.timeout)
                ),
                json!({
                    "changed": true, "settled": false,
                    "changed_after_ms": changed_after.as_millis() as u64,
                }),
            ),
            ChangeWaitEnd::Unchanged {
                since,
                compared_with_earlier_capture,
            } => {
                let compared_with = if compared_with_earlier_capture {
                    "your previous capture"
                } else {
                    "the first look (there was no earlier capture of it to compare with)"
                };
                let why = why_nothing_changed(area);
                return Ok(Answer {
                    picture: None,
                    text: format!(
                        "{} did not change within {}; it still matches {compared_with} from {}. \
                         Why: {why}.",
                        area.describe(),
                        seconds(wait.timeout),
                        screen::clock_time(since)
                    ),
                    facts: json!({"changed": false, "area": area_facts(area), "why": why}),
                });
            }
        };
        let picture = shot.jpeg()?;
        let remembered = self.keep(where_it_was_taken(area, &shot, tools));
        let mut facts = capture_facts(area, &shot, &notes, &remembered);
        facts["change"] = change;
        Ok(Answer {
            picture: Some(picture),
            text: format!(
                "{summary}\n{}",
                capture_description(&shot, &notes, &remembered)
            ),
            facts,
        })
    }
}

fn bounded(requested_ms: Option<u64>, default: Duration, longest: Duration) -> Duration {
    requested_ms
        .map(Duration::from_millis)
        .unwrap_or(default)
        .min(longest)
}

fn seconds(duration: Duration) -> String {
    format!("{:.1} s", duration.as_secs_f64())
}

fn capture_description(shot: &Capture, notes: &[String], remembered: &RememberedCapture) -> String {
    std::iter::once(shot.coordinate_note())
        .chain(std::iter::once(remembered.description()))
        .chain(notes.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn area_facts(area: &Area) -> Value {
    match area {
        Area::WholeScreen => json!({"kind": "screen"}),
        Area::Output(name) => json!({"kind": "output", "output": name}),
        Area::Window(id) => json!({"kind": "window", "window_id": id}),
        Area::Region(region) => json!({
            "kind": "region", "x": region.x, "y": region.y,
            "width": region.width, "height": region.height
        }),
    }
}

fn capture_facts(
    area: &Area,
    shot: &Capture,
    notes: &[String],
    remembered: &RememberedCapture,
) -> Value {
    let unix_ms = shot
        .captured_at
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    json!({
        "capture": remembered.handle,
        "outputs": remembered.output_facts(),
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
    })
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

    fn facts(&self) -> Value {
        json!({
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

fn match_facts(shot: &Capture, matches: &[TextMatch]) -> Value {
    matches
        .iter()
        .map(|found| ScreenText::on(shot, found).facts())
        .collect()
}

fn miss_described(target: &str, area: &Area, shot: &Capture, closest: &[TextMatch]) -> String {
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

fn several_described(
    target: &str,
    area: &Area,
    shot: &Capture,
    equally_good: &[TextMatch],
) -> String {
    let choices: Vec<String> = equally_good
        .iter()
        .map(|found| ScreenText::on(shot, found).described_as_candidate())
        .collect();
    format!(
        "{} places in {} match {target:?} equally well, so nothing was clicked: {}. Look at a \
         screenshot to see which one you want, then use mouse_click at its position, or pass a \
         longer target or a region that holds only that one",
        equally_good.len(),
        area.describe(),
        choices.join("; ")
    )
}

fn matches_described(shot: &Capture, matches: &[TextMatch]) -> String {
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

    fn order(area: &Area) -> CaptureOrder<'_> {
        CaptureOrder {
            area,
            max_width: None,
            save_to: None,
        }
    }

    fn never_asked(_: &Area) -> String {
        panic!("a wait that saw something should not ask why nothing changed")
    }

    fn nothing_happened(_: &Area) -> String {
        "nothing happened".to_owned()
    }

    #[test]
    fn a_settled_change_is_worded_with_its_times_and_takes_a_handle_only_when_answered() {
        let camera = Camera::default();
        let tools = tools(
            &[(10, 1, None), (10, 2, None), (200, 3, None), (200, 4, None)],
            &[],
        );

        let wait = camera
            .wait_for_change(&tools, &watched_window(), Some(5000), Some(150))
            .unwrap();
        assert!(camera.handles().recall("c1").is_err());
        let answer = camera.answer_to_change(&tools, wait, never_asked).unwrap();

        assert!(
            answer
                .text
                .starts_with("window editor changed after 0.1 s and settled after 0.3 s.\n"),
            "{}",
            answer.text
        );
        assert_eq!(answer.facts["capture"], "c1");
        assert_eq!(
            answer.facts["change"],
            json!({"changed": true, "settled": true, "changed_after_ms": 150,
                   "settled_after_ms": 300})
        );
        assert!(answer.picture.is_some());
        assert!(camera.handles().recall("c1").is_ok());
        assert!(camera.handles().recall("c2").is_err());
    }

    #[test]
    fn found_text_is_worded_with_its_wait_and_takes_no_handle() {
        let camera = Camera::default();
        let tools = tools(&[(10, 1, None), (10, 2, None)], &[None, Some("Save")]);

        let answer = camera
            .wait_for_text(&tools, &watched_window(), "Save", Some(5000))
            .unwrap()
            .answer(never_asked);

        assert!(
            answer
                .text
                .starts_with("\"Save\" appeared after 0.2 s.\n\"Save\" confidence 90 at screen"),
            "{}",
            answer.text
        );
        assert_eq!(answer.facts["found"], true);
        assert_eq!(answer.facts["after_ms"], 250);
        assert_eq!(answer.facts["matches"][0]["text"], "Save");
        assert!(camera.handles().recall("c1").is_err());
    }

    #[test]
    fn a_text_wait_that_runs_out_gives_its_looks_the_closest_text_and_the_reason() {
        let camera = Camera::default();
        let tools = tools(&[], &[]);

        let answer = camera
            .wait_for_text(&tools, &watched_window(), "Save", Some(1000))
            .unwrap()
            .answer(nothing_happened);

        assert!(
            answer
                .text
                .starts_with("no match for \"Save\" in window editor; closest: \"near\""),
            "{}",
            answer.text
        );
        assert!(
            answer
                .text
                .ends_with("within 1.0 s (5 looks). Why: nothing happened."),
            "{}",
            answer.text
        );
        assert_eq!(answer.facts["found"], false);
        assert_eq!(answer.facts["closest"][0]["text"], "near");
        assert_eq!(answer.facts["why"], "nothing happened");
    }

    #[test]
    fn an_unchanged_wait_says_what_it_compared_with_and_why() {
        let camera = Camera::default();
        let tools = tools(&[], &[]);
        let unchanged = || {
            let wait = camera
                .wait_for_change(&tools, &watched_window(), Some(1000), Some(0))
                .unwrap();
            camera
                .answer_to_change(&tools, wait, nothing_happened)
                .unwrap()
        };

        let first = unchanged();
        let second = unchanged();

        assert!(
            first.text.starts_with(
                "window editor did not change within 1.0 s; it still matches the first look"
            ),
            "{}",
            first.text
        );
        assert!(second.text.contains("still matches your previous capture"));
        assert!(second.text.ends_with("Why: nothing happened."));
        assert_eq!(second.facts["changed"], false);
        assert!(second.picture.is_none());
        assert!(camera.handles().recall("c1").is_err());
    }

    #[test]
    fn a_still_changing_wait_answers_with_its_latest_picture() {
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

        let wait = camera
            .wait_for_change(&tools, &watched_window(), Some(300), Some(5000))
            .unwrap();
        let answer = camera.answer_to_change(&tools, wait, never_asked).unwrap();

        assert!(
            answer.text.contains("still changing at the 0.3 s timeout"),
            "{}",
            answer.text
        );
        assert_eq!(answer.facts["change"]["settled"], false);
        assert_eq!(answer.facts["capture"], "c1");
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
        let area = watched_window();
        let text_of_next = || camera.screenshot(&tools, &order(&area)).unwrap().text;

        assert!(!text_of_next().contains("title is now"));
        assert!(!text_of_next().contains("title is now"));
        assert!(text_of_next().contains("title is now \"WhatsApp\"; it was \"HRMS\""));
    }

    #[test]
    fn a_screenshot_with_text_answers_with_the_text_the_picture_and_a_handle() {
        let camera = Camera::default();
        let tools = tools(&[], &[]);
        let area = watched_window();

        let plain = camera.screenshot(&tools, &order(&area)).unwrap();
        let read = camera.screenshot_with_text(&tools, &order(&area)).unwrap();

        assert_eq!(plain.facts["capture"], "c1");
        assert_eq!(plain.facts["outputs"].as_array().unwrap().len(), 1);
        assert_eq!(plain.facts["area"]["window_id"], "editor");
        assert!(plain.facts.get("text").is_none());
        assert_eq!(read.facts["capture"], "c2");
        assert_eq!(read.facts["text"], "recognised");
        assert!(read.text.ends_with("\n\nOCR text:\nrecognised"));
        assert!(plain.picture.is_some() && read.picture.is_some());
    }

    #[test]
    fn a_capture_that_could_not_be_saved_takes_no_handle() {
        let camera = Camera::default();
        let tools = tools(&[], &[]);
        let area = watched_window();

        let refusal = camera
            .screenshot(
                &tools,
                &CaptureOrder {
                    save_to: Some("not-absolute.png"),
                    ..order(&area)
                },
            )
            .unwrap_err();

        assert!(refusal.to_string().contains("absolute path"), "{refusal}");
        assert!(camera.handles().recall("c1").is_err());
    }

    #[test]
    fn a_click_is_refused_with_every_position_when_matches_are_equally_good() {
        let two_buttons = "Save\n5\t1\t1\t1\t1\t1\t200\t10\t40\t10\t90\tSave";
        let tools = tools(&[], &[Some(two_buttons)]);

        let refusal = Camera::default()
            .text_to_click(&tools, &watched_window(), "Save")
            .unwrap_err();

        assert!(
            refusal.reason.starts_with(
                "2 places in window editor match \"Save\" equally well, so nothing was clicked: \
                 \"Save\" (100% alike, confidence 90) at screen (30, 15) in the box 10,10 40x10; \
                 \"Save\" (100% alike, confidence 90) at screen (220, 15) in the box 200,10 40x10."
            ),
            "{}",
            refusal.reason
        );
        assert_eq!(
            refusal.facts.unwrap()["matches"].as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn a_click_gets_the_best_match_or_the_closest_text() {
        let camera = Camera::default();
        let tools = tools(&[], &[Some("Save"), None]);
        let area = watched_window();

        let found = camera.text_to_click(&tools, &area, "Save").unwrap();
        let missed = camera.text_to_click(&tools, &area, "Save").unwrap_err();

        assert_eq!(found.text, "Save");
        assert!(
            missed
                .reason
                .starts_with("no match for \"Save\" in window editor; closest: \"near\""),
            "{}",
            missed.reason
        );
        assert_eq!(missed.facts.unwrap()["closest"][0]["text"], "near");
    }

    #[test]
    fn finding_text_gives_the_same_matches_in_words_and_in_facts() {
        let camera = Camera::default();
        let tools = tools(&[], &[Some("Save")]);

        let answer = camera.find_text(&tools, &watched_window(), "Save").unwrap();

        assert!(answer.text.starts_with("\"Save\" confidence 90"));
        assert_eq!(answer.facts["matches"][0]["text"], "Save");
        assert!(answer.picture.is_none());
    }
}
