use crate::desktop::Desktop;
use crate::handles::{CaptureHandles, Covered};
use crate::placement::{Rect, Under, WindowPlacement};
use crate::screen::Area;
use crate::wayland_pointer::PointerMotion;
use anyhow::{Context, Result as Fallible, anyhow};

fn as_reason(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn absolute_motion(desktop: &Desktop, x: i32, y: i32) -> Fallible<PointerMotion> {
    let extent = desktop.extent()?;
    let width = u32::try_from(extent.width)
        .context("Umbriel desktop layout width is outside the supported range")?;
    let height = u32::try_from(extent.height)
        .context("Umbriel desktop layout height is outside the supported range")?;
    if width == 0 || height == 0 {
        return Err(anyhow!("Umbriel reports an empty desktop layout"));
    }
    let relative_x = i64::from(x) - extent.x;
    let relative_y = i64::from(y) - extent.y;
    if relative_x < 0
        || relative_y < 0
        || relative_x >= i64::from(width)
        || relative_y >= i64::from(height)
    {
        return Err(anyhow!(
            "pointer position ({x},{y}) is outside Umbriel's desktop layout"
        ));
    }
    Ok(PointerMotion {
        x: relative_x as u32,
        y: relative_y as u32,
        width,
        height,
    })
}

fn surface_under_point(desktop: &Desktop, (x, y): (i32, i32)) -> Result<Under, String> {
    Ok(crate::placement::surface_under(
        i64::from(x),
        i64::from(y),
        desktop.windows().map_err(as_reason)?,
        desktop.outputs().map_err(as_reason)?,
        desktop.layers().map_err(as_reason)?,
        desktop.overview_open() == Some(true),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointSpace<'a> {
    Screen,
    Window(&'a str),
    Capture(&'a str),
}

impl<'a> PointSpace<'a> {
    pub fn chosen(window_id: Option<&'a str>, capture: Option<&'a str>) -> Result<Self, String> {
        match (window_id, capture) {
            (Some(_), Some(_)) => Err(
                "pass capture or window_id, not both: capture takes the screenshot image's \
                 pixels, window_id the window's own"
                    .to_owned(),
            ),
            (Some(window_id), None) => Ok(PointSpace::Window(window_id)),
            (None, Some(capture)) => Ok(PointSpace::Capture(capture)),
            (None, None) => Ok(PointSpace::Screen),
        }
    }
}

pub struct Aim {
    pub point: (i32, i32),
    under: Result<Under, String>,
    motion: Result<PointerMotion, String>,
}

impl Aim {
    fn at(point: (i64, i64), desktop: &Desktop) -> Aim {
        let point = (point.0 as i32, point.1 as i32);
        Aim {
            point,
            under: surface_under_point(desktop, point),
            motion: absolute_motion(desktop, point.0, point.1).map_err(as_reason),
        }
    }

    pub fn motion(&self) -> Result<PointerMotion, String> {
        self.motion.clone()
    }

    pub fn described(&self) -> String {
        let (x, y) = self.point;
        match &self.under {
            Ok(Under::Surface(surface)) => format!("screen ({x}, {y}), over {surface}"),
            Ok(Under::Several(surfaces)) => format!(
                "screen ({x}, {y}), over one of {}; Umbriel does not say which of them is on top",
                surfaces.join(" or ")
            ),
            Ok(Under::Nothing) => format!("screen ({x}, {y}), over no window"),
            Err(reason) => {
                format!("screen ({x}, {y}); could not ask Umbriel what is there: {reason}")
            }
        }
    }
}

pub fn describe_pointer_action(done: &str, target: Option<&Aim>) -> String {
    match target {
        Some(aimed) => format!("{done} at {}", aimed.described()),
        None => format!(
            "{done} where the pointer is; Umbriel does not report where that is, so pass x and y \
             to have the point and the window under it named"
        ),
    }
}

pub fn describe_drag(button: &str, from: &Aim, to: &Aim) -> String {
    format!(
        "dragged {button} from {}, to {}",
        from.described(),
        to.described()
    )
}

fn point_past_the_output_edge(
    window_id: &str,
    placement: &WindowPlacement,
    output_area: Rect,
    (x, y): (i64, i64),
) -> String {
    let output = placement.output.as_deref().unwrap_or("its monitor");
    match placement.workspace_layout.as_deref() {
        Some("scrolling") => format!(
            "screen point ({x}, {y}) of window {window_id} is scrolled out of view; call \
             focus_window to bring the window into view, then look again"
        ),
        layout => {
            let layout = layout
                .map(|name| format!("this {name} layout"))
                .unwrap_or_else(|| "this layout".to_owned());
            let window_area = placement.area;
            let visible_part = match window_area.intersection(&output_area) {
                Some(shown) => format!(
                    "Its visible part is x {} to {}, y {} to {} in window coordinates; pick a \
                     point inside it.",
                    shown.x - window_area.x,
                    shown.x + shown.width - 1 - window_area.x,
                    shown.y - window_area.y,
                    shown.y + shown.height - 1 - window_area.y
                ),
                None => "None of it is on the monitor.".to_owned(),
            };
            format!(
                "screen point ({x}, {y}) of window {window_id} is past the edge of {output}: in \
                 {layout} the window's reported size runs off the monitor, and nothing past the \
                 edge can receive the pointer. {visible_part}"
            )
        }
    }
}

fn refuse_unreachable_point(
    desktop: &Desktop,
    window_id: &str,
    placement: &WindowPlacement,
    (x, y): (i64, i64),
) -> Result<(), String> {
    if desktop.overview_open() == Some(true) {
        return Err(format!(
            "the workspace overview is open and is drawn over every window, so a pointer action \
             meant for window {window_id} would land on the overview; close it with \
             toggle_overview first"
        ));
    }
    if !placement.shown_on_screen {
        return Err(format!(
            "window {window_id} is not on screen, so the pointer would land on whatever is shown \
             there; switch to its workspace or call focus_window first"
        ));
    }
    if let Some(output_area) = placement.output_area
        && !output_area.contains_point(x, y)
    {
        return Err(point_past_the_output_edge(
            window_id,
            placement,
            output_area,
            (x, y),
        ));
    }
    if let Some(cover) = placement
        .drawn_over
        .iter()
        .find(|cover| cover.area.contains_point(x, y))
    {
        return Err(format!(
            "screen point ({x}, {y}) of window {window_id} is covered by {}, so the click would \
             land on that instead",
            cover.description
        ));
    }
    Ok(())
}

fn placement_of(desktop: &Desktop, window_id: &str) -> Result<WindowPlacement, String> {
    crate::placement::window_placement(desktop, window_id).map_err(as_reason)
}

fn refuse_unreachable_window_point(
    desktop: &Desktop,
    window_id: &str,
    point: (i64, i64),
) -> Result<(), String> {
    refuse_unreachable_point(
        desktop,
        window_id,
        &placement_of(desktop, window_id)?,
        point,
    )
}

fn point_in_window(
    desktop: &Desktop,
    window_id: &str,
    x: i32,
    y: i32,
) -> Result<(i64, i64), String> {
    let placement = placement_of(desktop, window_id)?;
    let (width, height) = (placement.area.width, placement.area.height);
    if x < 0 || y < 0 || i64::from(x) >= width || i64::from(y) >= height {
        return Err(format!(
            "({x}, {y}) is outside window {window_id}, which is {width}x{height}; x and y count \
             from its top-left corner"
        ));
    }
    let point = (
        placement.area.x + i64::from(x),
        placement.area.y + i64::from(y),
    );
    refuse_unreachable_point(desktop, window_id, &placement, point)?;
    Ok(point)
}

fn point_in_capture(
    desktop: &Desktop,
    handles: &CaptureHandles,
    handle: &str,
    x: i32,
    y: i32,
) -> Result<(i64, i64), String> {
    let captured = handles.recall(handle)?;
    let stale = captured.stale_because(
        desktop.windows().map_err(as_reason)?,
        desktop.outputs().map_err(as_reason)?,
    );
    if let Some(reason) = stale {
        return Err(format!(
            "capture {} is stale: {reason}; take a new screenshot",
            handle.trim()
        ));
    }
    let point = captured.screen_point(x, y)?;
    if let Covered::Window { window_id, .. } = &captured.covered {
        refuse_unreachable_window_point(desktop, window_id, point)?;
    }
    Ok(point)
}

pub fn aim(
    space: PointSpace,
    x: i32,
    y: i32,
    desktop: &Desktop,
    handles: &CaptureHandles,
) -> Result<Aim, String> {
    let point = match space {
        PointSpace::Screen => (i64::from(x), i64::from(y)),
        PointSpace::Window(window_id) => point_in_window(desktop, window_id, x, y)?,
        PointSpace::Capture(handle) => point_in_capture(desktop, handles, handle, x, y)?,
    };
    Ok(Aim::at(point, desktop))
}

pub fn aim_if_given(
    window_id: Option<&str>,
    capture: Option<&str>,
    (x, y): (Option<i32>, Option<i32>),
    desktop: &Desktop,
    handles: &CaptureHandles,
) -> Result<Option<Aim>, String> {
    match (x, y) {
        (Some(x), Some(y)) => aim(
            PointSpace::chosen(window_id, capture)?,
            x,
            y,
            desktop,
            handles,
        )
        .map(Some),
        (None, None) if window_id.is_none() && capture.is_none() => Ok(None),
        _ => Err(
            "give both x and y (with window_id or capture to make them relative to a window or a \
             screenshot), or none of them to act where the pointer is"
                .to_owned(),
        ),
    }
}

pub fn aim_at_text_found_in(
    area: &Area,
    point: (i64, i64),
    desktop: &Desktop,
) -> Result<Aim, String> {
    if let Area::Window(window_id) = area {
        refuse_unreachable_window_point(desktop, window_id, point)?;
    }
    Ok(Aim::at(point, desktop))
}

#[cfg(test)]
mod tests {
    use super::{PointSpace, aim, aim_at_text_found_in, aim_if_given};
    use crate::desktop::Desktop;
    use crate::handles::{CaptureHandles, CapturedArea};
    use crate::placement::Rect;
    use crate::placement::Under;
    use crate::screen::Area;
    use serde_json::{Value, json};

    fn outputs() -> Value {
        json!([
            {"name": "HDMI-A-1", "enabled": true, "position": {"x": 0, "y": 0},
             "logical_size": {"width": 1920, "height": 1080}},
            {"name": "DP-1", "enabled": true, "position": {"x": 1920, "y": 0},
             "logical_size": {"width": 1920, "height": 1080}}
        ])
    }

    fn window(id: &str, workspace: &str, x: i64, w: i64) -> Value {
        let output = if x >= 1920 { "DP-1" } else { "HDMI-A-1" };
        json!({"id": id, "app_id": id, "title": format!("{id} title"), "output": output,
               "workspace": workspace, "visible": true, "floating": false,
               "x": x, "y": 46, "w": w, "h": 500})
    }

    fn workspaces() -> Value {
        json!([
            {"id": "HDMI-A-1:1", "name": "1", "index": 1, "output": "HDMI-A-1",
             "layout": "dwindle", "active": true, "focused": false},
            {"id": "DP-1:1", "name": "1", "index": 1, "output": "DP-1",
             "layout": "scrolling", "active": true, "focused": true}
        ])
    }

    fn desktop(windows: Vec<Value>, layers: Value, overview_open: bool) -> Desktop {
        Desktop::from_listings(&[
            ("outputs", outputs()),
            ("windows", json!(windows)),
            ("workspaces", workspaces()),
            ("layers", layers),
            ("overview", json!({"open": overview_open})),
        ])
    }

    fn editor_alone() -> Desktop {
        desktop(
            vec![window("editor", "DP-1:1", 1932, 900)],
            json!([]),
            false,
        )
    }

    fn no_captures() -> CaptureHandles {
        CaptureHandles::default()
    }

    fn refusal(space: PointSpace, x: i32, y: i32, desktop: &Desktop) -> String {
        aim(space, x, y, desktop, &no_captures())
            .err()
            .expect("the aim should be refused")
    }

    #[test]
    fn a_screen_point_is_aimed_as_given_and_names_what_is_under_it_from_the_same_desktop() {
        let aimed = aim(
            PointSpace::Screen,
            2000,
            100,
            &editor_alone(),
            &no_captures(),
        )
        .unwrap();

        assert_eq!(aimed.point, (2000, 100));
        assert_eq!(
            aimed.described(),
            "screen (2000, 100), over window editor (editor, \"editor title\")"
        );
        let motion = aimed.motion().unwrap();
        assert_eq!((motion.x, motion.y, motion.width), (2000, 100, 3840));
    }

    #[test]
    fn a_point_inside_a_window_counts_from_its_top_left_and_must_lie_within_it() {
        let editor = editor_alone();

        let aimed = aim(
            PointSpace::Window("editor"),
            10,
            20,
            &editor,
            &no_captures(),
        )
        .unwrap();

        assert_eq!(aimed.point, (1942, 66));
        assert_eq!(
            refusal(PointSpace::Window("editor"), 900, 20, &editor),
            "(900, 20) is outside window editor, which is 900x500; x and y count from its \
             top-left corner"
        );
    }

    #[test]
    fn a_window_that_is_not_on_screen_is_refused() {
        let mut hidden = window("chat", "DP-1:1", 1932, 900);
        hidden["visible"] = json!(false);

        assert_eq!(
            refusal(
                PointSpace::Window("chat"),
                10,
                10,
                &desktop(vec![hidden], json!([]), false)
            ),
            "window chat is not on screen, so the pointer would land on whatever is shown there; \
             switch to its workspace or call focus_window first"
        );
    }

    #[test]
    fn a_point_past_the_output_edge_explains_the_layout() {
        let scrolled = desktop(
            vec![window("browser", "DP-1:1", 3400, 900)],
            json!([]),
            false,
        );
        let tiled = desktop(
            vec![window("rose", "HDMI-A-1:1", 1500, 900)],
            json!([]),
            false,
        );

        assert_eq!(
            refusal(PointSpace::Window("browser"), 800, 100, &scrolled),
            "screen point (4200, 146) of window browser is scrolled out of view; call \
             focus_window to bring the window into view, then look again"
        );
        assert_eq!(
            refusal(PointSpace::Window("rose"), 500, 100, &tiled),
            "screen point (2000, 146) of window rose is past the edge of HDMI-A-1: in this \
             dwindle layout the window's reported size runs off the monitor, and nothing past the \
             edge can receive the pointer. Its visible part is x 0 to 419, y 0 to 499 in window \
             coordinates; pick a point inside it."
        );
    }

    #[test]
    fn a_point_covered_by_a_layer_or_a_floating_window_is_refused_naming_it() {
        let menu = json!([{"layer": "overlay", "namespace": "session-menu", "mapped": true,
                           "keyboard_interactivity": "exclusive",
                           "x": 2100, "y": 100, "w": 600, "h": 400}]);
        let mut picker = window("picker", "DP-1:1", 2000, 300);
        picker["floating"] = json!(true);
        let under_menu = desktop(vec![window("editor", "DP-1:1", 1932, 900)], menu, false);
        let under_picker = desktop(
            vec![window("editor", "DP-1:1", 1932, 900), picker],
            json!([]),
            false,
        );

        assert_eq!(
            refusal(PointSpace::Window("editor"), 300, 200, &under_menu),
            "screen point (2232, 246) of window editor is covered by the overlay-layer surface \
             \"session-menu\", so the click would land on that instead"
        );
        assert!(
            refusal(PointSpace::Window("editor"), 100, 100, &under_picker)
                .contains("is covered by window picker (picker)")
        );
    }

    #[test]
    fn a_point_aimed_at_a_window_while_the_overview_is_open_is_refused() {
        let overview = desktop(vec![window("editor", "DP-1:1", 1932, 900)], json!([]), true);

        assert_eq!(
            refusal(PointSpace::Window("editor"), 10, 10, &overview),
            "the workspace overview is open and is drawn over every window, so a pointer action \
             meant for window editor would land on the overview; close it with toggle_overview \
             first"
        );
        assert!(aim(PointSpace::Screen, 2000, 100, &overview, &no_captures()).is_ok());
    }

    fn handles_with_editor_captured(desktop: &Desktop) -> CaptureHandles {
        let mut handles = CaptureHandles::default();
        handles.remember(CapturedArea::taken(
            &Area::Window("editor".to_owned()),
            Rect {
                x: 1932,
                y: 46,
                width: 900,
                height: 500,
            },
            (1024, 569),
            desktop.windows().unwrap(),
            desktop.outputs().unwrap(),
        ));
        handles
    }

    #[test]
    fn a_capture_point_maps_from_image_pixels_and_is_refused_when_stale_unknown_or_covered() {
        let editor = editor_alone();
        let handles = handles_with_editor_captured(&editor);
        let resized = desktop(
            vec![window("editor", "DP-1:1", 1932, 450)],
            json!([]),
            false,
        );
        let menu = json!([{"layer": "overlay", "namespace": "session-menu", "mapped": true,
                           "x": 2100, "y": 100, "w": 600, "h": 400}]);
        let under_menu = desktop(vec![window("editor", "DP-1:1", 1932, 900)], menu, false);

        let aimed = aim(PointSpace::Capture("c1"), 0, 0, &editor, &handles).unwrap();
        let stale = aim(PointSpace::Capture("c1"), 0, 0, &resized, &handles)
            .err()
            .unwrap();
        let unknown = aim(PointSpace::Capture("c9"), 0, 0, &editor, &handles)
            .err()
            .unwrap();
        let covered = aim(PointSpace::Capture("c1"), 532, 146, &under_menu, &handles)
            .err()
            .unwrap();

        assert_eq!(aimed.point, (1932, 46));
        assert_eq!(
            stale,
            "capture c1 is stale: window editor moved or resized: it was 1932,46 900x500 when \
             captured and is now 1932,46 450x500; take a new screenshot"
        );
        assert!(unknown.starts_with("unknown capture \"c9\""), "{unknown}");
        assert!(covered.contains("session-menu"), "{covered}");
    }

    #[test]
    fn a_point_needs_both_coordinates_and_one_space_or_none_at_all() {
        let editor = editor_alone();
        let captures = no_captures();

        assert_eq!(
            PointSpace::chosen(Some("editor"), Some("c1")).unwrap_err(),
            "pass capture or window_id, not both: capture takes the screenshot image's pixels, \
             window_id the window's own"
        );
        assert_eq!(
            PointSpace::chosen(None, Some("c1")).unwrap(),
            PointSpace::Capture("c1")
        );
        let give_both = "give both x and y (with window_id or capture to make them relative to \
                         a window or a screenshot), or none of them to act where the pointer is";
        assert!(
            aim_if_given(None, None, (None, None), &editor, &captures)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            aim_if_given(Some("editor"), None, (None, None), &editor, &captures)
                .err()
                .unwrap(),
            give_both
        );
        assert_eq!(
            aim_if_given(Some("editor"), Some("c1"), (None, None), &editor, &captures)
                .err()
                .unwrap(),
            give_both
        );
        assert!(aim_if_given(None, None, (Some(1), None), &editor, &captures).is_err());
    }

    #[test]
    fn text_found_inside_a_window_is_aimed_with_the_same_refusals_as_a_window_point() {
        let menu = json!([{"layer": "overlay", "namespace": "session-menu", "mapped": true,
                           "x": 2100, "y": 100, "w": 600, "h": 400}]);
        let under_menu = desktop(vec![window("editor", "DP-1:1", 1932, 900)], menu, false);

        let covered =
            aim_at_text_found_in(&Area::Window("editor".to_owned()), (2232, 246), &under_menu)
                .err()
                .unwrap();
        let anywhere = aim_at_text_found_in(&Area::WholeScreen, (2232, 246), &under_menu).unwrap();

        assert!(covered.contains("session-menu"), "{covered}");
        assert_eq!(anywhere.point, (2232, 246));
        assert_eq!(
            anywhere.described(),
            "screen (2232, 246), over the overlay-layer surface \"session-menu\""
        );
    }

    #[test]
    fn a_point_outside_the_desktop_extent_keeps_the_reason_for_the_pointer_to_report() {
        let aimed = aim(
            PointSpace::Screen,
            5000,
            100,
            &editor_alone(),
            &no_captures(),
        )
        .unwrap();

        let reason = aimed.motion().unwrap_err();

        assert!(
            reason.contains("outside Umbriel's desktop layout"),
            "{reason}"
        );
    }

    fn aimed_over(point: (i32, i32), under: Result<Under, String>) -> super::Aim {
        super::Aim {
            point,
            under,
            motion: Err(String::new()),
        }
    }

    #[test]
    fn a_scroll_at_a_point_names_the_surface_under_it() {
        let report = super::describe_pointer_action(
            "scrolled down 3 notches",
            Some(&aimed_over(
                (10, 20),
                Ok(Under::Surface("window a (kitty, \"a\")".to_owned())),
            )),
        );

        assert_eq!(
            report,
            "scrolled down 3 notches at screen (10, 20), over window a (kitty, \"a\")"
        );
    }

    #[test]
    fn a_scroll_over_overlapping_windows_says_it_cannot_tell_which_is_on_top() {
        let report = super::describe_pointer_action(
            "scrolled down 3 notches",
            Some(&aimed_over(
                (10, 20),
                Ok(Under::Several(vec![
                    "window a".to_owned(),
                    "window b".to_owned(),
                ])),
            )),
        );

        assert!(
            report.contains("over one of window a or window b"),
            "{report}"
        );
        assert!(report.contains("which of them is on top"), "{report}");
    }

    #[test]
    fn a_scroll_whose_surroundings_could_not_be_read_says_so_instead_of_naming_nothing() {
        let report = super::describe_pointer_action(
            "scrolled down 3 notches",
            Some(&aimed_over(
                (10, 20),
                Err("cannot reach umbriel".to_owned()),
            )),
        );

        assert!(!report.contains("no window"), "{report}");
        assert!(
            report.contains("could not ask Umbriel what is there"),
            "{report}"
        );
    }

    #[test]
    fn a_scroll_where_the_pointer_is_explains_why_no_window_is_named() {
        let report = super::describe_pointer_action("scrolled down 3 notches", None);

        assert!(
            report.starts_with("scrolled down 3 notches where the pointer is"),
            "{report}"
        );
        assert!(report.contains("pass x and y"), "{report}");
    }

    #[test]
    fn a_click_or_move_at_a_point_names_the_surface_under_it_too() {
        let editor = || Ok(Under::Surface("window a (kitty, \"a\")".to_owned()));

        assert_eq!(
            super::describe_pointer_action("clicked left", Some(&aimed_over((10, 20), editor()))),
            "clicked left at screen (10, 20), over window a (kitty, \"a\")"
        );
        assert!(
            super::describe_pointer_action("clicked left", None)
                .starts_with("clicked left where the pointer is")
        );
    }

    #[test]
    fn a_drag_names_the_surfaces_under_both_ends() {
        let report = super::describe_drag(
            "left",
            &aimed_over((10, 20), Ok(Under::Surface("window a".to_owned()))),
            &aimed_over((300, 40), Ok(Under::Nothing)),
        );

        assert_eq!(
            report,
            "dragged left from screen (10, 20), over window a, to screen (300, 40), over no window"
        );
    }

    #[test]
    fn a_capture_point_outside_the_image_or_after_the_window_moved_is_refused() {
        let editor = editor_alone();
        let handles = handles_with_editor_captured(&editor);
        let moved = desktop(
            vec![window("editor", "DP-1:1", 2400, 900)],
            json!([]),
            false,
        );

        let outside = aim(PointSpace::Capture("c1"), 1024, 0, &editor, &handles)
            .err()
            .unwrap();
        let stale = aim(PointSpace::Capture("c1"), 0, 0, &moved, &handles)
            .err()
            .unwrap();

        assert_eq!(
            outside,
            "(1024, 0) is outside the image, which is 1024x569 pixels"
        );
        assert!(
            stale.contains("it was 1932,46 900x500 when captured and is now 2400,46 900x500"),
            "{stale}"
        );
    }

    #[test]
    fn a_capture_point_covered_by_a_floating_window_is_refused_naming_it() {
        let editor = editor_alone();
        let handles = handles_with_editor_captured(&editor);
        let mut picker = window("picker", "DP-1:1", 2000, 300);
        picker["floating"] = json!(true);
        let under_picker = desktop(
            vec![window("editor", "DP-1:1", 1932, 900), picker],
            json!([]),
            false,
        );

        let covered = aim(PointSpace::Capture("c1"), 191, 89, &under_picker, &handles)
            .err()
            .unwrap();

        assert!(
            covered.contains("covered by window picker (picker)"),
            "{covered}"
        );
    }

    #[test]
    fn a_window_past_its_output_edge_without_a_reported_layout_is_described_plainly() {
        let no_layout_reported = Desktop::from_listings(&[
            ("outputs", outputs()),
            ("windows", json!([window("rose", "HDMI-A-1:7", 1500, 900)])),
            ("workspaces", json!([])),
            ("layers", json!([])),
            ("overview", json!({"open": false})),
        ]);

        assert_eq!(
            refusal(PointSpace::Window("rose"), 500, 100, &no_layout_reported),
            "screen point (2000, 146) of window rose is past the edge of HDMI-A-1: in this \
             layout the window's reported size runs off the monitor, and nothing past the edge \
             can receive the pointer. Its visible part is x 0 to 419, y 0 to 499 in window \
             coordinates; pick a point inside it."
        );
    }

    #[test]
    fn a_desktop_that_cannot_be_read_is_reported_rather_than_aimed_at() {
        let unreadable = Desktop::from_listings(&[("windows", json!({"not": "a list"}))]);

        let refusal = refusal(PointSpace::Window("editor"), 10, 10, &unreadable);
        let aimed = aim(PointSpace::Screen, 10, 10, &unreadable, &no_captures()).unwrap();

        assert!(
            refusal.contains("Umbriel's windows reply is not a list"),
            "{refusal}"
        );
        assert!(
            aimed
                .described()
                .contains("could not ask Umbriel what is there"),
            "{}",
            aimed.described()
        );
    }

    fn desktop_of(outputs: serde_json::Value) -> crate::desktop::Desktop {
        crate::desktop::Desktop::from_listings(&[("outputs", outputs)])
    }

    #[test]
    fn the_pointer_follows_outputs_added_or_rescaled_after_it_connected() {
        let one_output = desktop_of(json!([
            {"name": "HDMI-A-1", "enabled": true, "position": {"x": 0, "y": 0},
             "logical_size": {"width": 1920, "height": 1080}}
        ]));
        let two_outputs = desktop_of(json!([
            {"name": "HDMI-A-1", "enabled": true, "position": {"x": 0, "y": 0},
             "logical_size": {"width": 1920, "height": 1080}},
            {"name": "DP-1", "position": {"x": 1920, "y": 0},
             "logical_size": {"width": 1280, "height": 720}}
        ]));

        let rescaled_to_two = desktop_of(json!([
            {"name": "HDMI-A-1", "enabled": true, "position": {"x": 0, "y": 0},
             "logical_size": {"width": 960, "height": 540}, "scale": 2.0}
        ]));

        assert_eq!(
            super::absolute_motion(&one_output, 1500, 100)
                .unwrap()
                .width,
            1920
        );
        assert!(super::absolute_motion(&rescaled_to_two, 1500, 100).is_err());
        assert_eq!(
            super::absolute_motion(&rescaled_to_two, 900, 100)
                .unwrap()
                .width,
            960
        );
        assert!(super::absolute_motion(&one_output, 2500, 100).is_err());
        assert_eq!(
            super::absolute_motion(&two_outputs, 2500, 100).unwrap(),
            crate::wayland_pointer::PointerMotion {
                x: 2500,
                y: 100,
                width: 3200,
                height: 1080
            }
        );
    }

    #[test]
    fn the_pointer_extent_spans_enabled_outputs_and_accounts_for_negative_origins() {
        let desktop = desktop_of(json!([
            {"name": "left", "enabled": true, "position": {"x": -1280, "y": -200},
             "logical_size": {"width": 1280, "height": 1024}},
            {"name": "main", "enabled": true, "position": {"x": 0, "y": 0},
             "logical_size": {"width": 1920, "height": 1080}},
            {"name": "off", "enabled": false, "position": {"x": 1920, "y": 0},
             "logical_size": {"width": 1920, "height": 1080}}
        ]));

        let corner = super::absolute_motion(&desktop, -1280, -200).unwrap();
        assert_eq!(
            (corner.x, corner.y, corner.width, corner.height),
            (0, 0, 3200, 1280)
        );
        assert_eq!(
            super::absolute_motion(&desktop, 0, 0).unwrap(),
            crate::wayland_pointer::PointerMotion {
                x: 1280,
                y: 200,
                width: 3200,
                height: 1280
            }
        );
        for (x, y) in [(-1281, 0), (1920, 0), (0, 1080)] {
            assert!(
                super::absolute_motion(&desktop, x, y).is_err(),
                "({x}, {y})"
            );
        }
    }
}
