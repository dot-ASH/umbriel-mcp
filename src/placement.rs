use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

impl Rect {
    fn right(&self) -> i64 {
        self.x + self.width
    }

    fn bottom(&self) -> i64 {
        self.y + self.height
    }

    fn area(&self) -> i64 {
        self.width.max(0) * self.height.max(0)
    }

    pub fn overlap(&self, other: &Rect) -> i64 {
        let width = self.right().min(other.right()) - self.x.max(other.x);
        let height = self.bottom().min(other.bottom()) - self.y.max(other.y);
        width.max(0) * height.max(0)
    }

    pub fn contains_rect(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = self.right().min(other.right()) - x;
        let height = self.bottom().min(other.bottom()) - y;
        (width > 0 && height > 0).then_some(Rect {
            x,
            y,
            width,
            height,
        })
    }

    pub fn contains_point(&self, x: i64, y: i64) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
}

fn number(entry: &Value, key: &str) -> Option<i64> {
    entry.get(key)?.as_i64()
}

pub fn window_by_id<'a>(windows: &'a [Value], window_id: &str) -> Option<&'a Value> {
    windows
        .iter()
        .find(|window| window.get("id").and_then(Value::as_str) == Some(window_id))
}

pub fn window_rect(window: &Value) -> Option<Rect> {
    Some(Rect {
        x: number(window, "x")?,
        y: number(window, "y")?,
        width: number(window, "w")?,
        height: number(window, "h")?,
    })
}

pub fn output_rect(outputs: &[Value], name: &str) -> Option<Rect> {
    let output = outputs
        .iter()
        .find(|output| output.get("name").and_then(Value::as_str) == Some(name))?;
    let position = output.get("position")?;
    let size = output.get("logical_size")?;
    Some(Rect {
        x: number(position, "x")?,
        y: number(position, "y")?,
        width: number(size, "width")?,
        height: number(size, "height")?,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnScreen {
    Hidden,
    ScrolledOutOfView,
    PartlyInView,
    FullyInView,
}

impl OnScreen {
    pub fn any_part_shown(self) -> bool {
        matches!(self, OnScreen::PartlyInView | OnScreen::FullyInView)
    }
}

fn flag(window: &Value, key: &str) -> Option<bool> {
    window.get(key).and_then(Value::as_bool)
}

pub fn on_screen(window: &Value, outputs: &[Value]) -> OnScreen {
    let on_active_workspace = flag(window, "visible").unwrap_or(true);
    if !on_active_workspace || flag(window, "minimized") == Some(true) {
        return OnScreen::Hidden;
    }
    let output = window
        .get("output")
        .and_then(Value::as_str)
        .and_then(|name| output_rect(outputs, name));
    let (Some(rect), Some(output)) = (window_rect(window), output) else {
        return OnScreen::FullyInView;
    };
    if output.contains_rect(&rect) {
        OnScreen::FullyInView
    } else if output.overlap(&rect) > 0 {
        OnScreen::PartlyInView
    } else {
        OnScreen::ScrolledOutOfView
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Covering {
    pub description: String,
    pub hides_most_of_it: bool,
    pub area: Rect,
}

const MOSTLY_HIDDEN_SHARE: f64 = 0.5;

fn covering(description: String, area: Rect, of: &Rect, modal: bool) -> Covering {
    let share = of.overlap(&area) as f64 / of.area().max(1) as f64;
    Covering {
        description,
        hides_most_of_it: modal || share >= MOSTLY_HIDDEN_SHARE,
        area,
    }
}

pub fn things_drawn_over(window: &Value, windows: &[Value], layers: &[Value]) -> Vec<Covering> {
    let Some(rect) = window_rect(window) else {
        return Vec::new();
    };
    let mut found: Vec<Covering> = layers
        .iter()
        .filter_map(drawn_above_windows)
        .filter(|drawn| rect.overlap(&drawn.area) > 0)
        .map(|drawn| covering(drawn.description, drawn.area, &rect, drawn.modal))
        .collect();
    let id = window.get("id").and_then(Value::as_str);
    let is_tiled = |entry: &Value| {
        flag(entry, "floating") != Some(true) && flag(entry, "fullscreen") != Some(true)
    };
    let target_floats = flag(window, "floating") == Some(true);
    for other in windows {
        let same_workspace = other.get("workspace") == window.get("workspace");
        let drawn_above = flag(other, "fullscreen") == Some(true)
            || (flag(other, "floating") == Some(true) && !target_floats);
        let tiles_overlap = is_tiled(window) && is_tiled(other);
        if other.get("id").and_then(Value::as_str) == id
            || !same_workspace
            || !(drawn_above || tiles_overlap)
            || flag(other, "visible") == Some(false)
            || flag(other, "minimized") == Some(true)
        {
            continue;
        }
        let Some(other_rect) = window_rect(other) else {
            continue;
        };
        if rect.overlap(&other_rect) == 0 {
            continue;
        }
        let name = other.get("app_id").and_then(Value::as_str).unwrap_or("?");
        let other_id = other.get("id").and_then(Value::as_str).unwrap_or("?");
        let description = if drawn_above {
            format!("window {other_id} ({name})")
        } else {
            format!(
                "window {other_id} ({name}), whose tile overlaps this window's reported size; \
                 Umbriel clips each window to its own tile"
            )
        };
        found.push(covering(description, other_rect, &rect, false));
    }
    found
}

struct DrawnLayer {
    level: &'static str,
    description: String,
    area: Rect,
    modal: bool,
}

fn drawn_above_windows(layer: &Value) -> Option<DrawnLayer> {
    if !flag(layer, "mapped").unwrap_or(true) {
        return None;
    }
    let level = match layer.get("layer").and_then(Value::as_str) {
        Some("overlay") => "overlay",
        Some("top") => "top",
        _ => return None,
    };
    let name = layer
        .get("namespace")
        .and_then(Value::as_str)
        .unwrap_or("unnamed");
    Some(DrawnLayer {
        level,
        description: format!("the {level}-layer surface \"{name}\""),
        area: window_rect(layer)?,
        modal: layer.get("keyboard_interactivity").and_then(Value::as_str) == Some("exclusive"),
    })
}

fn layer_under(x: i64, y: i64, layers: &[Value], level: &str) -> Option<String> {
    layers
        .iter()
        .filter_map(drawn_above_windows)
        .find(|drawn| drawn.level == level && drawn.area.contains_point(x, y))
        .map(|drawn| drawn.description)
}

pub fn describe_window(window: &Value) -> String {
    let text = |key: &str| window.get(key).and_then(Value::as_str).unwrap_or("?");
    format!(
        "window {} ({}, {:?})",
        text("id"),
        text("app_id"),
        text("title")
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum Under {
    Surface(String),
    Several(Vec<String>),
    Nothing,
}

fn windows_under<'a>(x: i64, y: i64, windows: &'a [Value], outputs: &[Value]) -> Vec<&'a Value> {
    windows
        .iter()
        .filter(|window| {
            let on_its_output = window
                .get("output")
                .and_then(Value::as_str)
                .and_then(|name| output_rect(outputs, name))
                .is_none_or(|output| output.contains_point(x, y));
            on_screen(window, outputs).any_part_shown()
                && on_its_output
                && window_rect(window).is_some_and(|area| area.contains_point(x, y))
        })
        .collect()
}

fn one_or_several(windows: Vec<&Value>) -> Under {
    match windows.as_slice() {
        [] => Under::Nothing,
        [window] => Under::Surface(describe_window(window)),
        several => Under::Several(
            several
                .iter()
                .map(|window| describe_window(window))
                .collect(),
        ),
    }
}

pub fn surface_under(
    x: i64,
    y: i64,
    windows: &[Value],
    outputs: &[Value],
    layers: &[Value],
    overview_open: bool,
) -> Under {
    if overview_open {
        return Under::Surface("the workspace overview".to_owned());
    }
    if let Some(overlay) = layer_under(x, y, layers, "overlay") {
        return Under::Surface(overlay);
    }
    let candidates = windows_under(x, y, windows, outputs);
    let kind = |wanted: Option<bool>, key: &str| {
        candidates
            .iter()
            .copied()
            .filter(|window| flag(window, key) == wanted)
            .collect::<Vec<_>>()
    };
    let fullscreen = kind(Some(true), "fullscreen");
    if !fullscreen.is_empty() {
        return one_or_several(fullscreen);
    }
    if let Some(top) = layer_under(x, y, layers, "top") {
        return Under::Surface(top);
    }
    let floating = kind(Some(true), "floating");
    if !floating.is_empty() {
        return one_or_several(floating);
    }
    one_or_several(candidates)
}

#[cfg(test)]
mod tests {
    use super::{OnScreen, Under, on_screen, surface_under, things_drawn_over};
    use serde_json::json;

    fn placed(id: &str, x: i64, width: i64, floating: bool) -> serde_json::Value {
        json!({"id": id, "app_id": "kitty", "title": format!("{id} title"), "output": "DP-1",
               "workspace": "DP-1:1", "visible": true, "floating": floating,
               "x": x, "y": 40, "w": width, "h": 600})
    }

    fn under(x: i64, windows: &[serde_json::Value], layers: &[serde_json::Value]) -> Under {
        surface_under(x, 100, windows, &outputs(), layers, false)
    }

    fn layer(namespace: &str, level: &str) -> serde_json::Value {
        json!({"namespace": namespace, "layer": level, "mapped": true,
               "x": 2000, "y": 0, "w": 600, "h": 400})
    }

    #[test]
    fn the_surface_under_a_point_is_the_window_drawn_there() {
        let windows = [
            placed("left", 1920, 900, false),
            placed("right", 2830, 900, false),
        ];

        assert_eq!(
            under(2000, &windows, &[]),
            Under::Surface("window left (kitty, \"left title\")".to_owned())
        );
        assert_eq!(
            under(3000, &windows, &[]),
            Under::Surface("window right (kitty, \"right title\")".to_owned())
        );
    }

    #[test]
    fn a_floating_window_is_under_the_point_rather_than_the_tile_beneath_it() {
        let windows = [
            placed("tiled", 1920, 1800, false),
            placed("dialog", 2200, 400, true),
        ];

        assert_eq!(
            under(2300, &windows, &[]),
            Under::Surface("window dialog (kitty, \"dialog title\")".to_owned())
        );
    }

    #[test]
    fn a_top_layer_is_drawn_over_windows_but_under_a_fullscreen_one() {
        let tiled = [placed("tiled", 1920, 1800, false)];
        assert_eq!(
            under(2100, &tiled, &[layer("bar", "top")]),
            Under::Surface("the top-layer surface \"bar\"".to_owned())
        );

        let mut fullscreen = placed("video", 1920, 1920, false);
        fullscreen["fullscreen"] = json!(true);
        assert_eq!(
            under(2100, &[fullscreen.clone()], &[layer("bar", "top")]),
            Under::Surface("window video (kitty, \"video title\")".to_owned())
        );
        assert_eq!(
            under(2100, &[fullscreen], &[layer("launcher", "overlay")]),
            Under::Surface("the overlay-layer surface \"launcher\"".to_owned())
        );
    }

    #[test]
    fn overlapping_windows_of_the_same_kind_are_named_as_several() {
        let windows = [
            placed("one", 2000, 400, true),
            placed("two", 2100, 400, true),
        ];

        assert_eq!(
            under(2200, &windows, &[]),
            Under::Several(vec![
                "window one (kitty, \"one title\")".to_owned(),
                "window two (kitty, \"two title\")".to_owned(),
            ])
        );
    }

    #[test]
    fn the_open_overview_is_under_every_point() {
        let windows = [placed("tiled", 1920, 1800, false)];

        assert_eq!(
            surface_under(2100, 100, &windows, &outputs(), &[], true),
            Under::Surface("the workspace overview".to_owned())
        );
    }

    #[test]
    fn nothing_is_named_over_empty_desktop_or_hidden_windows() {
        let mut hidden = placed("hidden", 1920, 900, false);
        hidden["visible"] = json!(false);

        assert_eq!(under(3700, &[hidden], &[]), Under::Nothing);
    }

    fn outputs() -> Vec<serde_json::Value> {
        vec![json!({"name": "DP-1", "position": {"x": 1920, "y": 0},
                    "logical_size": {"width": 1920, "height": 1080}})]
    }

    fn window(x: i64, visible: bool) -> serde_json::Value {
        json!({"id": "w", "output": "DP-1", "workspace": "DP-1:1", "visible": visible,
               "x": x, "y": 40, "w": 900, "h": 600})
    }

    #[test]
    fn a_window_on_the_active_workspace_can_still_be_scrolled_out_of_view() {
        assert_eq!(
            on_screen(&window(2000, true), &outputs()),
            OnScreen::FullyInView
        );
        assert_eq!(
            on_screen(&window(3500, true), &outputs()),
            OnScreen::PartlyInView
        );
        assert_eq!(
            on_screen(&window(4200, true), &outputs()),
            OnScreen::ScrolledOutOfView
        );
        assert_eq!(
            on_screen(&window(2000, false), &outputs()),
            OnScreen::Hidden
        );
        let minimized = json!({"visible": true, "minimized": true});
        assert_eq!(on_screen(&minimized, &outputs()), OnScreen::Hidden);
    }

    #[test]
    fn without_output_details_umbriels_visible_flag_decides() {
        assert_eq!(on_screen(&window(9000, true), &[]), OnScreen::FullyInView);
    }

    #[test]
    fn a_modal_menu_or_a_large_overlay_hides_the_window_and_a_toast_only_overlaps_it() {
        let target = window(2000, true);
        let session_menu = json!({"layer": "overlay", "namespace": "session-menu", "mapped": true,
                                   "keyboard_interactivity": "exclusive",
                                   "x": 2300, "y": 300, "w": 300, "h": 200});
        let toast = json!({"layer": "overlay", "namespace": "toast", "mapped": true,
                           "keyboard_interactivity": "none",
                           "x": 2700, "y": 40, "w": 300, "h": 80});
        let wallpaper = json!({"layer": "background", "namespace": "wallpaper", "mapped": true,
                               "x": 1920, "y": 0, "w": 1920, "h": 1080});

        let found = things_drawn_over(&target, &[], &[session_menu, toast, wallpaper]);

        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].hides_most_of_it && found[0].description.contains("session-menu"));
        assert!(!found[1].hides_most_of_it && found[1].description.contains("toast"));
    }

    #[test]
    fn overlapping_tiles_are_reported_because_each_window_is_clipped_to_its_own_tile() {
        let target = window(2883, true);
        let neighbour = json!({"id": "n", "app_id": "librewolf", "workspace": "DP-1:1",
                               "visible": true, "x": 1927, "y": 40, "w": 1906, "h": 600});
        let side_by_side = json!({"id": "s", "app_id": "kitty", "workspace": "DP-1:1",
                                  "visible": true, "x": 3783, "y": 40, "w": 50, "h": 600});

        let found = things_drawn_over(&target, &[target.clone(), neighbour, side_by_side], &[]);

        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].description.contains("librewolf") && found[0].description.contains("tile")
        );
    }

    #[test]
    fn floating_windows_are_drawn_over_tiled_ones_on_the_same_workspace() {
        let target = window(2000, true);
        let floating = json!({"id": "f", "app_id": "pavucontrol", "workspace": "DP-1:1",
                              "floating": true, "visible": true,
                              "x": 2000, "y": 40, "w": 800, "h": 500});
        let elsewhere = json!({"id": "e", "workspace": "DP-1:2", "floating": true,
                               "x": 2000, "y": 40, "w": 800, "h": 500});

        let found = things_drawn_over(&target, &[target.clone(), floating, elsewhere], &[]);

        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].hides_most_of_it && found[0].description.contains("pavucontrol"));
    }
}
