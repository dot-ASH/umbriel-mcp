use crate::desktop::{Desktop, LayerSurface, Output, Window};
use anyhow::{Result, anyhow};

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

fn output_area(outputs: &[Output], name: Option<&str>) -> Option<Rect> {
    let name = name?;
    outputs
        .iter()
        .find(|output| output.name == name)
        .and_then(|output| output.area)
}

pub fn on_screen(window: &Window, outputs: &[Output]) -> OnScreen {
    if !window.visible || window.minimized {
        return OnScreen::Hidden;
    }
    let (Some(rect), Some(output)) = (window.area, output_area(outputs, window.output.as_deref()))
    else {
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

fn is_tiled(window: &Window) -> bool {
    !window.floating && !window.fullscreen
}

pub fn things_drawn_over(
    window: &Window,
    windows: &[Window],
    layers: &[LayerSurface],
) -> Vec<Covering> {
    let Some(rect) = window.area else {
        return Vec::new();
    };
    let mut found: Vec<Covering> = layers
        .iter()
        .filter_map(drawn_above_windows)
        .filter(|drawn| rect.overlap(&drawn.area) > 0)
        .map(|drawn| covering(drawn.description, drawn.area, &rect, drawn.modal))
        .collect();
    for other in windows {
        let drawn_above = other.fullscreen || (other.floating && !window.floating);
        let tiles_overlap = is_tiled(window) && is_tiled(other);
        if other.id == window.id
            || other.workspace != window.workspace
            || !(drawn_above || tiles_overlap)
            || !other.visible
            || other.minimized
        {
            continue;
        }
        let Some(other_rect) = other.area else {
            continue;
        };
        if rect.overlap(&other_rect) == 0 {
            continue;
        }
        let name = other.app_id.as_deref().unwrap_or("?");
        let other_id = if other.id.is_empty() { "?" } else { &other.id };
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

fn drawn_above_windows(layer: &LayerSurface) -> Option<DrawnLayer> {
    if !layer.mapped {
        return None;
    }
    let level = match layer.level.as_deref() {
        Some("overlay") => "overlay",
        Some("top") => "top",
        _ => return None,
    };
    let name = layer.namespace.as_deref().unwrap_or("unnamed");
    Some(DrawnLayer {
        level,
        description: format!("the {level}-layer surface \"{name}\""),
        area: layer.area?,
        modal: layer.takes_keyboard_exclusively,
    })
}

fn layer_under(x: i64, y: i64, layers: &[LayerSurface], level: &str) -> Option<String> {
    layers
        .iter()
        .filter_map(drawn_above_windows)
        .find(|drawn| drawn.level == level && drawn.area.contains_point(x, y))
        .map(|drawn| drawn.description)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Under {
    Surface(String),
    Several(Vec<String>),
    Nothing,
}

fn windows_under<'a>(x: i64, y: i64, windows: &'a [Window], outputs: &[Output]) -> Vec<&'a Window> {
    windows
        .iter()
        .filter(|window| {
            let on_its_output = output_area(outputs, window.output.as_deref())
                .is_none_or(|output| output.contains_point(x, y));
            on_screen(window, outputs).any_part_shown()
                && on_its_output
                && window.area.is_some_and(|area| area.contains_point(x, y))
        })
        .collect()
}

fn one_or_several(windows: Vec<&Window>) -> Under {
    match windows.as_slice() {
        [] => Under::Nothing,
        [window] => Under::Surface(window.describe()),
        several => Under::Several(several.iter().map(|window| window.describe()).collect()),
    }
}

pub fn surface_under(
    x: i64,
    y: i64,
    windows: &[Window],
    outputs: &[Output],
    layers: &[LayerSurface],
    overview_open: bool,
) -> Under {
    if overview_open {
        return Under::Surface("the workspace overview".to_owned());
    }
    if let Some(overlay) = layer_under(x, y, layers, "overlay") {
        return Under::Surface(overlay);
    }
    let candidates = windows_under(x, y, windows, outputs);
    let fullscreen: Vec<&Window> = candidates
        .iter()
        .copied()
        .filter(|window| window.fullscreen)
        .collect();
    if !fullscreen.is_empty() {
        return one_or_several(fullscreen);
    }
    if let Some(top) = layer_under(x, y, layers, "top") {
        return Under::Surface(top);
    }
    let floating: Vec<&Window> = candidates
        .iter()
        .copied()
        .filter(|window| window.floating && !window.fullscreen)
        .collect();
    if !floating.is_empty() {
        return one_or_several(floating);
    }
    one_or_several(candidates)
}

pub struct WindowPlacement {
    pub area: Rect,
    pub shown_on_screen: bool,
    pub on_screen: OnScreen,
    pub output_area: Option<Rect>,
    pub output: Option<String>,
    pub workspace_layout: Option<String>,
    pub drawn_over: Vec<Covering>,
    pub title: Option<String>,
}

impl WindowPlacement {
    pub fn geometry(&self) -> String {
        format!(
            "{},{} {}x{}",
            self.area.x, self.area.y, self.area.width, self.area.height
        )
    }
}

pub fn window_placement(desktop: &Desktop, window_id: &str) -> Result<WindowPlacement> {
    let window = desktop
        .window(window_id)?
        .ok_or_else(|| anyhow!("no window with id {window_id}"))?;
    let area = window
        .area
        .ok_or_else(|| anyhow!("window {window_id} has no position or size"))?;
    let outputs = desktop.outputs()?;
    let on_screen = on_screen(window, outputs);
    let workspace_layout = match window.workspace.as_deref() {
        Some(workspace_id) => desktop.workspace_layout(workspace_id)?,
        None => None,
    };
    Ok(WindowPlacement {
        area,
        shown_on_screen: on_screen.any_part_shown(),
        on_screen,
        output_area: output_area(outputs, window.output.as_deref()),
        output: window.output.clone(),
        workspace_layout,
        drawn_over: things_drawn_over(window, desktop.windows()?, desktop.layers()?),
        title: window.title.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::{OnScreen, Under, on_screen, surface_under, things_drawn_over};
    use crate::desktop::{Desktop, LayerSurface, Output, Window};
    use serde_json::{Value, json};

    fn typed_windows(windows: &[Value]) -> Vec<Window> {
        Desktop::from_listings(&[("windows", json!(windows))])
            .windows()
            .unwrap()
            .to_vec()
    }

    fn typed_window(window: &Value) -> Window {
        typed_windows(std::slice::from_ref(window)).remove(0)
    }

    fn typed_layers(layers: &[Value]) -> Vec<LayerSurface> {
        Desktop::from_listings(&[("layers", json!(layers))])
            .layers()
            .unwrap()
            .to_vec()
    }

    fn typed_outputs(outputs: &[Value]) -> Vec<Output> {
        Desktop::from_listings(&[("outputs", json!(outputs))])
            .outputs()
            .unwrap()
            .to_vec()
    }

    fn placed(id: &str, x: i64, width: i64, floating: bool) -> serde_json::Value {
        json!({"id": id, "app_id": "kitty", "title": format!("{id} title"), "output": "DP-1",
               "workspace": "DP-1:1", "visible": true, "floating": floating,
               "x": x, "y": 40, "w": width, "h": 600})
    }

    fn under(x: i64, windows: &[serde_json::Value], layers: &[serde_json::Value]) -> Under {
        surface_under(
            x,
            100,
            &typed_windows(windows),
            &typed_outputs(&outputs()),
            &typed_layers(layers),
            false,
        )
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
            surface_under(
                2100,
                100,
                &typed_windows(&windows),
                &typed_outputs(&outputs()),
                &[],
                true
            ),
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
            on_screen(
                &typed_window(&window(2000, true)),
                &typed_outputs(&outputs())
            ),
            OnScreen::FullyInView
        );
        assert_eq!(
            on_screen(
                &typed_window(&window(3500, true)),
                &typed_outputs(&outputs())
            ),
            OnScreen::PartlyInView
        );
        assert_eq!(
            on_screen(
                &typed_window(&window(4200, true)),
                &typed_outputs(&outputs())
            ),
            OnScreen::ScrolledOutOfView
        );
        assert_eq!(
            on_screen(
                &typed_window(&window(2000, false)),
                &typed_outputs(&outputs())
            ),
            OnScreen::Hidden
        );
        let minimized = json!({"visible": true, "minimized": true});
        assert_eq!(
            on_screen(&typed_window(&minimized), &typed_outputs(&outputs())),
            OnScreen::Hidden
        );
    }

    #[test]
    fn without_output_details_umbriels_visible_flag_decides() {
        assert_eq!(
            on_screen(&typed_window(&window(9000, true)), &[]),
            OnScreen::FullyInView
        );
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

        let found = things_drawn_over(
            &typed_window(&target),
            &[],
            &typed_layers(&[session_menu, toast, wallpaper]),
        );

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

        let found = things_drawn_over(
            &typed_window(&target),
            &typed_windows(&[target.clone(), neighbour, side_by_side]),
            &[],
        );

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

        let found = things_drawn_over(
            &typed_window(&target),
            &typed_windows(&[target.clone(), floating, elsewhere]),
            &[],
        );

        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].hides_most_of_it && found[0].description.contains("pavucontrol"));
    }
}
