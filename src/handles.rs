use crate::placement::{Rect, window_by_id};
use crate::screen::Area;
use serde_json::Value;
use std::collections::VecDeque;

pub const KEPT_CAPTURES: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorGeometry {
    pub name: String,
    pub area: Rect,
    pub scale: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Covered {
    Window {
        window_id: String,
        area: Rect,
        monitor: Option<MonitorGeometry>,
    },
    Monitors(Vec<MonitorGeometry>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapturedArea {
    pub covered: Covered,
    pub image_width: u32,
    pub image_height: u32,
    pub screen: Rect,
}

impl CapturedArea {
    pub fn taken(
        area: &Area,
        screen: Rect,
        image: (u32, u32),
        windows: &[Value],
        outputs: &[Value],
    ) -> CapturedArea {
        let known = monitors(outputs);
        let covered = match area {
            Area::Window(window_id) => Covered::Window {
                window_id: window_id.clone(),
                area: screen,
                monitor: window_by_id(windows, window_id)
                    .and_then(|window| window.get("output")?.as_str())
                    .and_then(|output| known.iter().find(|monitor| monitor.name == output))
                    .cloned(),
            },
            _ => Covered::Monitors(
                known
                    .into_iter()
                    .filter(|monitor| monitor.area.overlap(&screen) > 0)
                    .collect(),
            ),
        };
        CapturedArea {
            covered,
            image_width: image.0,
            image_height: image.1,
            screen,
        }
    }

    pub fn screen_point(&self, image_x: i32, image_y: i32) -> Result<(i64, i64), String> {
        let inside = |value: i32, limit: u32| value >= 0 && (value as u32) < limit;
        if !inside(image_x, self.image_width) || !inside(image_y, self.image_height) {
            return Err(format!(
                "({image_x}, {image_y}) is outside the image, which is {}x{} pixels",
                self.image_width, self.image_height
            ));
        }
        let pixel_centre_onto_screen = |value: i32, screen: i64, image: u32| {
            ((f64::from(value) + 0.5) * screen as f64 / f64::from(image.max(1))).floor() as i64
        };
        Ok((
            self.screen.x + pixel_centre_onto_screen(image_x, self.screen.width, self.image_width),
            self.screen.y
                + pixel_centre_onto_screen(image_y, self.screen.height, self.image_height),
        ))
    }

    pub fn monitors(&self) -> Vec<&MonitorGeometry> {
        match &self.covered {
            Covered::Window { monitor, .. } => monitor.iter().collect(),
            Covered::Monitors(monitors) => monitors.iter().collect(),
        }
    }

    pub fn stale_because(&self, windows: &[Value], outputs: &[Value]) -> Option<String> {
        let now = monitors(outputs);
        match &self.covered {
            Covered::Window {
                window_id,
                area,
                monitor,
            } => {
                let Some(window) = window_by_id(windows, window_id) else {
                    return Some(format!("window {window_id} has closed"));
                };
                let Some(monitor) = monitor else {
                    return Some(
                        "umbriel-mcp could not read the window's monitor when it was taken"
                            .to_owned(),
                    );
                };
                let now_on = window.get("output").and_then(Value::as_str);
                if now_on != Some(monitor.name.as_str()) {
                    return Some(format!(
                        "window {window_id} moved from {} to {}",
                        monitor.name,
                        now_on.unwrap_or("no monitor")
                    ));
                }
                let now_at = crate::placement::window_rect(window);
                if now_at != Some(*area) {
                    return Some(format!(
                        "window {window_id} moved or resized: it was {} when captured and is now {}",
                        geometry(area),
                        now_at.as_ref().map_or("unknown".to_owned(), geometry)
                    ));
                }
                monitor_change(monitor, &now)
            }
            Covered::Monitors(captured) if captured.is_empty() => Some(
                "umbriel-mcp could not read the monitors it covers when it was taken".to_owned(),
            ),
            Covered::Monitors(captured) => captured
                .iter()
                .find_map(|monitor| monitor_change(monitor, &now)),
        }
    }
}

pub struct RememberedCapture {
    pub handle: String,
    pub captured: CapturedArea,
}

impl RememberedCapture {
    pub fn monitor_facts(&self) -> Value {
        self.captured
            .monitors()
            .iter()
            .map(|monitor| {
                serde_json::json!({
                    "name": monitor.name,
                    "scale": monitor.scale,
                    "logical": {
                        "x": monitor.area.x, "y": monitor.area.y,
                        "width": monitor.area.width, "height": monitor.area.height
                    }
                })
            })
            .collect()
    }

    pub fn description(&self) -> String {
        let scaled: String = self
            .captured
            .monitors()
            .iter()
            .filter(|monitor| monitor.scale != 1.0)
            .map(|monitor| {
                format!(
                    " {} is scaled {}x; every coordinate here is in logical pixels.",
                    monitor.name, monitor.scale
                )
            })
            .collect();
        format!(
            "capture: {} (pass it as capture with x, y in this image's pixels to mouse_click, \
             mouse_move, mouse_drag or mouse_scroll; the last {KEPT_CAPTURES} are kept).{scaled}",
            self.handle
        )
    }
}

#[derive(Debug, Default)]
pub struct CaptureHandles {
    taken: u64,
    kept: VecDeque<(String, CapturedArea)>,
}

impl CaptureHandles {
    pub fn remember(&mut self, captured: CapturedArea) -> String {
        self.taken += 1;
        let handle = format!("c{}", self.taken);
        self.kept.push_back((handle.clone(), captured));
        while self.kept.len() > KEPT_CAPTURES {
            self.kept.pop_front();
        }
        handle
    }

    pub fn recall(&self, handle: &str) -> Result<CapturedArea, String> {
        let handle = handle.trim();
        if let Some((_, captured)) = self.kept.iter().find(|(kept, _)| kept == handle) {
            return Ok(captured.clone());
        }
        let kept_now = match (self.kept.front(), self.kept.back()) {
            (Some((oldest, _)), Some((newest, _))) => format!("now {oldest} to {newest}"),
            _ => "none yet".to_owned(),
        };
        Err(format!(
            "unknown capture {handle:?}: only the last {KEPT_CAPTURES} screenshots' handles are \
             kept ({kept_now}); take a new screenshot"
        ))
    }
}

fn geometry(area: &Rect) -> String {
    format!("{},{} {}x{}", area.x, area.y, area.width, area.height)
}

fn monitor_change(captured: &MonitorGeometry, now: &[MonitorGeometry]) -> Option<String> {
    let Some(current) = now.iter().find(|monitor| monitor.name == captured.name) else {
        return Some(format!("monitor {} is gone", captured.name));
    };
    if current.area != captured.area {
        return Some(format!(
            "monitor {} changed from {} to {}",
            captured.name,
            geometry(&captured.area),
            geometry(&current.area)
        ));
    }
    (current.scale != captured.scale).then(|| {
        format!(
            "monitor {}'s scale changed from {} to {}",
            captured.name, captured.scale, current.scale
        )
    })
}

pub fn monitors(outputs: &[Value]) -> Vec<MonitorGeometry> {
    outputs
        .iter()
        .filter_map(|output| {
            let name = output.get("name")?.as_str()?;
            Some(MonitorGeometry {
                name: name.to_owned(),
                area: crate::placement::output_rect(outputs, name)?,
                scale: output.get("scale").and_then(Value::as_f64).unwrap_or(1.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{CaptureHandles, CapturedArea, Covered, MonitorGeometry};
    use crate::placement::Rect;
    use serde_json::{Value, json};

    fn rect(x: i64, y: i64, width: i64, height: i64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn monitor(name: &str, area: Rect, scale: f64) -> MonitorGeometry {
        MonitorGeometry {
            name: name.to_owned(),
            area,
            scale,
        }
    }

    fn window_capture(area: Rect, image: (u32, u32)) -> CapturedArea {
        CapturedArea {
            covered: Covered::Window {
                window_id: "editor".to_owned(),
                area,
                monitor: Some(monitor("HDMI-A-1", rect(0, 0, 1920, 1080), 1.0)),
            },
            image_width: image.0,
            image_height: image.1,
            screen: area,
        }
    }

    #[test]
    fn a_downscaled_window_capture_maps_image_pixels_back_to_the_window_on_screen() {
        let capture = window_capture(rect(7, 35, 1906, 1038), (1024, 558));

        assert_eq!(capture.screen_point(512, 279), Ok((960, 554)));
        assert_eq!(capture.screen_point(0, 0), Ok((7, 35)));
    }

    #[test]
    fn a_full_size_capture_maps_one_to_one_from_its_origin() {
        let capture = window_capture(rect(1932, 46, 900, 500), (900, 500));

        assert_eq!(capture.screen_point(10, 20), Ok((1942, 66)));
    }

    #[test]
    fn a_region_capture_maps_from_the_region_and_refuses_points_outside_the_image() {
        let capture = CapturedArea {
            covered: Covered::Monitors(vec![monitor("HDMI-A-1", rect(0, 0, 1920, 1080), 1.0)]),
            image_width: 300,
            image_height: 150,
            screen: rect(100, 200, 300, 150),
        };

        assert_eq!(capture.screen_point(299, 149), Ok((399, 349)));
        assert_eq!(
            capture.screen_point(300, 10),
            Err("(300, 10) is outside the image, which is 300x150 pixels".to_owned())
        );
        assert!(capture.screen_point(-1, 10).is_err());
    }

    #[test]
    fn a_capture_of_a_scaled_monitor_maps_image_pixels_to_logical_screen_pixels() {
        let dp1 = rect(1920, 0, 1920, 1080);
        let capture = CapturedArea {
            covered: Covered::Monitors(vec![monitor("DP-1", dp1, 2.0)]),
            image_width: 1024,
            image_height: 576,
            screen: dp1,
        };

        assert_eq!(capture.screen_point(512, 288), Ok((2880, 540)));
    }

    fn outputs(hdmi_scale: f64) -> Vec<Value> {
        vec![
            json!({"name": "HDMI-A-1", "position": {"x": 0, "y": 0},
                   "logical_size": {"width": 1920, "height": 1080}, "scale": hdmi_scale}),
            json!({"name": "DP-1", "position": {"x": 1920, "y": 0},
                   "logical_size": {"width": 1920, "height": 1080}, "scale": 1.0}),
        ]
    }

    fn editor(output: &str, x: i64, w: i64) -> Value {
        json!({"id": "editor", "app_id": "zed", "output": output, "x": x, "y": 35, "w": w, "h": 1038})
    }

    #[test]
    fn a_window_capture_is_fresh_until_the_window_moves_resizes_closes_or_changes_monitor() {
        let capture = window_capture(rect(7, 35, 1906, 1038), (1024, 558));
        let unscaled = outputs(1.0);

        assert_eq!(
            capture.stale_because(&[editor("HDMI-A-1", 7, 1906)], &unscaled),
            None
        );
        assert_eq!(
            capture
                .stale_because(&[editor("HDMI-A-1", 7, 950)], &unscaled)
                .as_deref(),
            Some(
                "window editor moved or resized: it was 7,35 1906x1038 when captured and is now 7,35 950x1038"
            )
        );
        assert_eq!(
            capture.stale_because(&[], &unscaled).as_deref(),
            Some("window editor has closed")
        );
        assert_eq!(
            capture
                .stale_because(&[editor("DP-1", 7, 1906)], &unscaled)
                .as_deref(),
            Some("window editor moved from HDMI-A-1 to DP-1")
        );
    }

    #[test]
    fn a_window_capture_is_stale_when_its_monitors_scale_changes() {
        let capture = window_capture(rect(7, 35, 1906, 1038), (1024, 558));

        assert_eq!(
            capture
                .stale_because(&[editor("HDMI-A-1", 7, 1906)], &outputs(2.0))
                .as_deref(),
            Some("monitor HDMI-A-1's scale changed from 1 to 2")
        );
    }

    #[test]
    fn a_monitor_or_region_capture_is_stale_when_its_monitor_changes_geometry_or_scale_or_goes() {
        let capture = CapturedArea {
            covered: Covered::Monitors(super::monitors(&outputs(1.0))[..1].to_vec()),
            image_width: 300,
            image_height: 150,
            screen: rect(100, 200, 300, 150),
        };
        let mut moved = outputs(1.0);
        moved[0]["position"]["x"] = json!(1920);

        assert_eq!(capture.stale_because(&[], &outputs(1.0)), None);
        assert_eq!(
            capture.stale_because(&[], &outputs(1.0)[1..]).as_deref(),
            Some("monitor HDMI-A-1 is gone")
        );
        assert_eq!(
            capture.stale_because(&[], &moved).as_deref(),
            Some("monitor HDMI-A-1 changed from 0,0 1920x1080 to 1920,0 1920x1080")
        );
        assert_eq!(
            capture.stale_because(&[], &outputs(1.5)).as_deref(),
            Some("monitor HDMI-A-1's scale changed from 1 to 1.5")
        );
    }

    #[test]
    fn the_last_twenty_captures_are_kept_and_older_handles_are_refused_as_unknown() {
        let mut handles = CaptureHandles::default();
        let taken: Vec<String> = (0..21)
            .map(|_| handles.remember(window_capture(rect(0, 0, 10, 10), (10, 10))))
            .collect();

        assert_eq!(taken[0], "c1");
        assert_eq!(taken[20], "c21");
        assert!(handles.recall("c21").is_ok());
        assert!(handles.recall("c2").is_ok());
        assert_eq!(
            handles.recall("c1").unwrap_err(),
            "unknown capture \"c1\": only the last 20 screenshots' handles are kept (now c2 to \
             c21); take a new screenshot"
        );
        assert!(handles.recall("nonsense").is_err());
    }

    #[test]
    fn the_last_pixel_of_a_capture_larger_than_its_area_stays_inside_it() {
        let capture = CapturedArea {
            covered: Covered::Monitors(vec![monitor("DP-1", rect(1920, 0, 1920, 1080), 2.0)]),
            image_width: 200,
            image_height: 100,
            screen: rect(2000, 100, 100, 50),
        };

        assert_eq!(capture.screen_point(199, 99), Ok((2099, 149)));
        assert_eq!(capture.screen_point(0, 0), Ok((2000, 100)));
    }

    #[test]
    fn a_capture_whose_monitors_could_not_be_read_is_never_trusted() {
        let window = CapturedArea {
            covered: Covered::Window {
                window_id: "editor".to_owned(),
                area: rect(7, 35, 1906, 1038),
                monitor: None,
            },
            image_width: 1024,
            image_height: 558,
            screen: rect(7, 35, 1906, 1038),
        };
        let region = CapturedArea {
            covered: Covered::Monitors(vec![]),
            image_width: 10,
            image_height: 10,
            screen: rect(0, 0, 10, 10),
        };

        assert_eq!(
            window
                .stale_because(&[editor("HDMI-A-1", 7, 1906)], &outputs(1.0))
                .as_deref(),
            Some("umbriel-mcp could not read the window's monitor when it was taken")
        );
        assert_eq!(
            region.stale_because(&[], &outputs(1.0)).as_deref(),
            Some("umbriel-mcp could not read the monitors it covers when it was taken")
        );
    }

    #[test]
    fn a_taken_capture_records_the_window_with_its_monitor_or_the_monitors_a_region_overlaps() {
        let windows = [editor("HDMI-A-1", 7, 1906)];
        let window = CapturedArea::taken(
            &crate::screen::Area::Window("editor".to_owned()),
            rect(7, 35, 1906, 1038),
            (1024, 558),
            &windows,
            &outputs(1.0),
        );
        let across_both = CapturedArea::taken(
            &crate::screen::Area::WholeScreen,
            rect(1800, 0, 300, 100),
            (300, 100),
            &windows,
            &outputs(1.0),
        );

        assert_eq!(
            window.covered,
            Covered::Window {
                window_id: "editor".to_owned(),
                area: rect(7, 35, 1906, 1038),
                monitor: Some(monitor("HDMI-A-1", rect(0, 0, 1920, 1080), 1.0)),
            }
        );
        assert_eq!(
            across_both
                .monitors()
                .iter()
                .map(|monitor| monitor.name.as_str())
                .collect::<Vec<_>>(),
            ["HDMI-A-1", "DP-1"]
        );
    }
}
