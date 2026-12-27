use crate::placement::Rect;
use crate::workspaces::Workspace;
use anyhow::{Result, anyhow};
use serde_json::Value;
use std::cell::OnceCell;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub pid: Option<i64>,
    pub output: Option<String>,
    pub workspace: Option<String>,
    pub area: Option<Rect>,
    pub visible: bool,
    pub minimized: bool,
    pub floating: bool,
    pub fullscreen: bool,
    pub active: Option<bool>,
    pub raw: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub area: Option<Rect>,
    pub scale: f64,
    pub enabled: bool,
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerSurface {
    pub namespace: Option<String>,
    pub level: Option<String>,
    pub output: Option<String>,
    pub area: Option<Rect>,
    pub mapped: bool,
    pub focused: bool,
    pub takes_keyboard_exclusively: bool,
}

pub struct Listed<T> {
    pub raw: Vec<Value>,
    pub parsed: Vec<T>,
}

type Source = Box<dyn Fn(&str) -> Result<Value>>;
type Family<T> = OnceCell<std::result::Result<Listed<T>, String>>;

pub struct Desktop {
    read: Source,
    windows: Family<Window>,
    outputs: Family<Output>,
    layers: Family<LayerSurface>,
    workspaces: Family<Workspace>,
    overview_open: OnceCell<Option<bool>>,
    focused_window: OnceCell<std::result::Result<Value, String>>,
}

impl Window {
    pub fn read(entry: &Value) -> Window {
        window_from(entry)
    }

    pub fn describe(&self) -> String {
        let id = if self.id.is_empty() { "?" } else { &self.id };
        format!(
            "window {id} ({}, {:?})",
            self.app_id.as_deref().unwrap_or("?"),
            self.title.as_deref().unwrap_or("?")
        )
    }
}

fn text(entry: &Value, key: &str) -> Option<String> {
    entry.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn flag(entry: &Value, key: &str) -> Option<bool> {
    entry.get(key).and_then(Value::as_bool)
}

fn number(entry: &Value, key: &str) -> Option<i64> {
    entry.get(key).and_then(Value::as_i64)
}

fn placed_area(entry: &Value) -> Option<Rect> {
    Some(Rect {
        x: number(entry, "x")?,
        y: number(entry, "y")?,
        width: number(entry, "w")?,
        height: number(entry, "h")?,
    })
}

fn window_from(entry: &Value) -> Window {
    Window {
        id: text(entry, "id").unwrap_or_default(),
        app_id: text(entry, "app_id"),
        title: text(entry, "title"),
        pid: number(entry, "pid"),
        output: text(entry, "output"),
        workspace: text(entry, "workspace"),
        area: placed_area(entry),
        visible: flag(entry, "visible").unwrap_or(true),
        minimized: flag(entry, "minimized").unwrap_or(false),
        floating: flag(entry, "floating").unwrap_or(false),
        fullscreen: flag(entry, "fullscreen").unwrap_or(false),
        active: flag(entry, "active"),
        raw: entry.clone(),
    }
}

fn logical_area(entry: &Value) -> Option<Rect> {
    let position = entry.get("position")?;
    let size = entry.get("logical_size")?;
    Some(Rect {
        x: number(position, "x")?,
        y: number(position, "y")?,
        width: number(size, "width")?,
        height: number(size, "height")?,
    })
}

fn output_from(entry: &Value) -> Option<Output> {
    Some(Output {
        name: text(entry, "name")?,
        area: logical_area(entry),
        scale: entry.get("scale").and_then(Value::as_f64).unwrap_or(1.0),
        enabled: flag(entry, "enabled").unwrap_or(true),
        focused: flag(entry, "focused").unwrap_or(false),
    })
}

fn layer_from(entry: &Value) -> LayerSurface {
    LayerSurface {
        namespace: text(entry, "namespace"),
        level: text(entry, "layer"),
        output: text(entry, "output"),
        area: placed_area(entry),
        mapped: flag(entry, "mapped").unwrap_or(true),
        focused: flag(entry, "focused").unwrap_or(false),
        takes_keyboard_exclusively: entry.get("keyboard_interactivity").and_then(Value::as_str)
            == Some("exclusive"),
    }
}

fn workspace_from(entry: &Value) -> Option<Workspace> {
    Some(Workspace {
        id: text(entry, "id")?,
        name: text(entry, "name").unwrap_or_default(),
        index: entry.get("index")?.as_u64()?,
        output: text(entry, "output").unwrap_or_default(),
        layout: text(entry, "layout").unwrap_or_default(),
        active: flag(entry, "active").unwrap_or(false),
        focused: flag(entry, "focused").unwrap_or(false),
    })
}

fn bounding_box(areas: impl Iterator<Item = Rect>) -> Option<Rect> {
    let mut areas = areas.peekable();
    areas.peek()?;
    let (left, top, right, bottom) = areas.fold(
        (i64::MAX, i64::MAX, i64::MIN, i64::MIN),
        |(left, top, right, bottom), area| {
            (
                left.min(area.x),
                top.min(area.y),
                right.max(area.x + area.width),
                bottom.max(area.y + area.height),
            )
        },
    );
    Some(Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

const NO_FOCUSED_WINDOW: &str = "no focused window";

fn umbriel_reply(command: &str, follow_the_event_stream: bool) -> Result<Value> {
    match command {
        "overview" => crate::live_state::cached_overview_open()
            .or_else(crate::live_state::overview_asked_once)
            .map(|open| serde_json::json!({"open": open}))
            .ok_or_else(|| anyhow!("Umbriel did not report whether the overview is open")),
        "focused-window" => match crate::ipc::query(command) {
            Err(error) if format!("{error:#}").contains(NO_FOCUSED_WINDOW) => Ok(Value::Null),
            other => other,
        },
        _ if follow_the_event_stream => crate::live_state::cached_reply(command)
            .map(Ok)
            .unwrap_or_else(|| crate::ipc::query(command)),
        _ => crate::ipc::query(command),
    }
}

impl Desktop {
    pub fn fresh() -> Desktop {
        Desktop::reading_with(Box::new(|command: &str| umbriel_reply(command, false)))
    }

    pub fn cache_every_listing(&self) {
        let _ = self.windows();
        let _ = self.outputs();
        let _ = self.layers();
        let _ = self.workspaces();
        self.overview_open();
    }

    pub fn followed() -> Desktop {
        Desktop::reading_with(Box::new(|command: &str| umbriel_reply(command, true)))
    }

    #[cfg(test)]
    pub fn from_listings(listings: &[(&str, Value)]) -> Desktop {
        let listings: std::collections::HashMap<String, Value> = listings
            .iter()
            .map(|(family, listing)| ((*family).to_owned(), listing.clone()))
            .collect();
        Desktop::reading_with(Box::new(move |command: &str| {
            match (listings.get(command), command) {
                (Some(listing), _) => Ok(listing.clone()),
                (None, "overview") => Err(anyhow!("the overview is not in this desktop")),
                (None, "focused-window") => Ok(Value::Null),
                (None, _) => Ok(Value::Array(Vec::new())),
            }
        }))
    }

    fn reading_with(read: Source) -> Desktop {
        Desktop {
            read,
            windows: OnceCell::new(),
            outputs: OnceCell::new(),
            layers: OnceCell::new(),
            workspaces: OnceCell::new(),
            overview_open: OnceCell::new(),
            focused_window: OnceCell::new(),
        }
    }

    fn listed<'a, T>(
        &self,
        family: &'a Family<T>,
        command: &str,
        parse: impl Fn(&Value) -> Option<T>,
    ) -> Result<&'a Listed<T>> {
        family
            .get_or_init(|| {
                let reply = (self.read)(command)
                    .map_err(|error| format!("could not read Umbriel's {command}: {error:#}"))?;
                let raw = reply
                    .as_array()
                    .cloned()
                    .ok_or_else(|| format!("Umbriel's {command} reply is not a list: {reply}"))?;
                let parsed = raw.iter().filter_map(&parse).collect();
                Ok(Listed { raw, parsed })
            })
            .as_ref()
            .map_err(|reason| anyhow!("{reason}"))
    }

    fn windows_listed(&self) -> Result<&Listed<Window>> {
        self.listed(&self.windows, "windows", |entry| Some(window_from(entry)))
    }

    fn outputs_listed(&self) -> Result<&Listed<Output>> {
        self.listed(&self.outputs, "outputs", output_from)
    }

    fn layers_listed(&self) -> Result<&Listed<LayerSurface>> {
        self.listed(&self.layers, "layers", |entry| Some(layer_from(entry)))
    }

    fn workspaces_listed(&self) -> Result<&Listed<Workspace>> {
        self.listed(&self.workspaces, "workspaces", workspace_from)
    }

    pub fn windows(&self) -> Result<&[Window]> {
        Ok(&self.windows_listed()?.parsed)
    }

    pub fn outputs(&self) -> Result<&[Output]> {
        Ok(&self.outputs_listed()?.parsed)
    }

    pub fn layers(&self) -> Result<&[LayerSurface]> {
        Ok(&self.layers_listed()?.parsed)
    }

    pub fn workspaces(&self) -> Result<&[Workspace]> {
        Ok(&self.workspaces_listed()?.parsed)
    }

    pub fn window_listing(&self) -> Result<&[Value]> {
        Ok(&self.windows_listed()?.raw)
    }

    pub fn output_listing(&self) -> Result<&[Value]> {
        Ok(&self.outputs_listed()?.raw)
    }

    pub fn layer_listing(&self) -> Result<&[Value]> {
        Ok(&self.layers_listed()?.raw)
    }

    pub fn workspace_listing(&self) -> Result<&[Value]> {
        Ok(&self.workspaces_listed()?.raw)
    }

    pub fn window(&self, window_id: &str) -> Result<Option<&Window>> {
        Ok(self.windows()?.iter().find(|window| window.id == window_id))
    }

    pub fn output(&self, name: &str) -> Result<Option<&Output>> {
        Ok(self.outputs()?.iter().find(|output| output.name == name))
    }

    pub fn enabled_outputs(&self) -> Result<Vec<&Output>> {
        Ok(self
            .outputs()?
            .iter()
            .filter(|output| output.enabled)
            .collect())
    }

    pub fn enabled_output_names(&self) -> Result<Vec<String>> {
        Ok(self
            .enabled_outputs()?
            .into_iter()
            .map(|output| output.name.clone())
            .collect())
    }

    pub fn extent(&self) -> Result<Rect> {
        bounding_box(
            self.enabled_outputs()?
                .into_iter()
                .filter_map(|output| output.area),
        )
        .ok_or_else(|| anyhow!("Umbriel reports no enabled output"))
    }

    pub fn workspace_layout(&self, workspace_id: &str) -> Result<Option<String>> {
        Ok(self
            .workspace_listing()?
            .iter()
            .find(|entry| text(entry, "id").as_deref() == Some(workspace_id))
            .and_then(|entry| text(entry, "layout")))
    }

    pub fn overview_open(&self) -> Option<bool> {
        *self.overview_open.get_or_init(|| {
            (self.read)("overview")
                .ok()
                .and_then(|reply| flag(&reply, "open"))
        })
    }

    pub fn focused_window_reply(&self) -> Result<&Value> {
        self.focused_window
            .get_or_init(|| {
                (self.read)("focused-window")
                    .map_err(|error| format!("could not read Umbriel's focused window: {error:#}"))
            })
            .as_ref()
            .map_err(|reason| anyhow!("{reason}"))
    }

    pub fn focused_window(&self) -> Result<Option<Window>> {
        let reply = self.focused_window_reply()?;
        Ok(text(reply, "id").map(|_| window_from(reply)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Desktop, Output};
    use crate::placement::Rect;
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn rect(x: i64, y: i64, width: i64, height: i64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn current_umbriel() -> Vec<(&'static str, Value)> {
        vec![
            (
                "windows",
                json!([{"active": true, "app_id": "kitty", "border_effect": null, "column": 0,
                        "content_type": "none", "floating": false, "focused": true,
                        "fullscreen": false, "h": 1038, "id": "w1", "maximized": false,
                        "maximized_to_edges": false, "minimizable": true, "minimized": false,
                        "output": "HDMI-A-1", "parent": null, "pid": 4242, "pinned": false,
                        "row": 0, "scratchpad": false, "snap": null, "tab_hidden": false,
                        "tab_index": 0, "tabbed": false, "title": "shell", "title_bar": true,
                        "urgent": false, "visible": true, "w": 1906, "window_effect": null,
                        "workspace": "HDMI-A-1:1", "x": 7, "xdg_tag": null, "xwayland": false,
                        "y": 35}]),
            ),
            (
                "outputs",
                json!([
                    {"active_workspace": "HDMI-A-1:1", "adaptive_sync": false,
                     "config_name": "HDMI-A-1", "description": "LG", "direct_scanout": false,
                     "enabled": true, "focused": true, "hdr_active": false,
                     "logical_size": {"width": 1920, "height": 1080}, "make": "LG",
                     "model": "FULL HD", "modes": [], "name": "HDMI-A-1",
                     "physical_size": {"width": 480, "height": 270},
                     "position": {"x": 0, "y": 0}, "powered": true, "scale": 1.0,
                     "serial": "1", "transform": "normal",
                     "usable_area": {"x": 0, "y": 30, "width": 1920, "height": 1050}},
                    {"name": "DP-1", "enabled": true, "powered": false, "scale": 2.0,
                     "logical_size": {"width": 1920, "height": 1080},
                     "position": {"x": 1920, "y": 0}},
                    {"name": "eDP-1", "enabled": false, "scale": 1.0,
                     "logical_size": {"width": 1280, "height": 800},
                     "position": {"x": 3840, "y": 0}}
                ]),
            ),
            (
                "layers",
                json!([{"anchor": ["top"], "exclusive_zone": 30, "focused": false, "h": 30,
                        "keyboard_interactivity": "exclusive", "layer": "top", "mapped": true,
                        "margin": [0, 0, 0, 0], "namespace": "bar", "output": "HDMI-A-1",
                        "pid": 99, "w": 1920, "x": 0, "y": 0}]),
            ),
            (
                "workspaces",
                json!([{"active": true, "focused": true, "focused_window": "w1",
                        "id": "HDMI-A-1:1", "index": 1, "layout": "scrolling",
                        "layout_override": null, "name": "1", "named": false, "occupied": true,
                        "output": "HDMI-A-1", "urgent": false, "window_count": 1}]),
            ),
        ]
    }

    #[test]
    fn the_fields_current_umbriel_sends_are_read_into_typed_values() {
        let desktop = Desktop::from_listings(&current_umbriel());

        let window = &desktop.windows().unwrap()[0];
        assert_eq!(window.id, "w1");
        assert_eq!(window.app_id.as_deref(), Some("kitty"));
        assert_eq!(window.title.as_deref(), Some("shell"));
        assert_eq!(window.pid, Some(4242));
        assert_eq!(window.output.as_deref(), Some("HDMI-A-1"));
        assert_eq!(window.workspace.as_deref(), Some("HDMI-A-1:1"));
        assert_eq!(window.area, Some(rect(7, 35, 1906, 1038)));
        assert!(window.visible && !window.minimized && !window.floating && !window.fullscreen);
        assert_eq!(window.active, Some(true));
        assert_eq!(window.raw["tab_hidden"], false);

        let outputs = desktop.outputs().unwrap();
        assert_eq!(
            outputs[0],
            Output {
                name: "HDMI-A-1".to_owned(),
                area: Some(rect(0, 0, 1920, 1080)),
                scale: 1.0,
                enabled: true,
                focused: true,
            }
        );
        assert!(!outputs[2].enabled);

        let bar = &desktop.layers().unwrap()[0];
        assert_eq!(bar.namespace.as_deref(), Some("bar"));
        assert_eq!(bar.level.as_deref(), Some("top"));
        assert_eq!(bar.area, Some(rect(0, 0, 1920, 30)));
        assert!(bar.mapped && !bar.focused && bar.takes_keyboard_exclusively);

        let workspace = &desktop.workspaces().unwrap()[0];
        assert_eq!(
            (
                workspace.id.as_str(),
                workspace.index,
                workspace.layout.as_str()
            ),
            ("HDMI-A-1:1", 1, "scrolling")
        );
    }

    #[test]
    fn fields_an_older_umbriel_leaves_out_mean_the_normal_case() {
        let desktop = Desktop::from_listings(&[
            (
                "windows",
                json!([{"id": "w1", "x": 0, "y": 0, "w": 10, "h": 10}]),
            ),
            (
                "outputs",
                json!([{"name": "DP-1", "logical_size": {"width": 1920, "height": 1080},
                        "position": {"x": 0, "y": 0}}]),
            ),
            ("layers", json!([{"namespace": "bar", "layer": "top"}])),
        ]);

        let window = &desktop.windows().unwrap()[0];
        assert!(window.visible && !window.minimized && window.active.is_none());
        let output = &desktop.outputs().unwrap()[0];
        assert!(output.enabled);
        assert_eq!(output.scale, 1.0);
        assert!(desktop.layers().unwrap()[0].mapped);
    }

    #[test]
    fn the_desktop_extent_spans_the_enabled_outputs_including_ones_switched_off_to_save_power() {
        let desktop = Desktop::from_listings(&current_umbriel());

        assert_eq!(desktop.extent().unwrap(), rect(0, 0, 3840, 1080));
    }

    #[test]
    fn a_desktop_with_no_enabled_output_has_no_extent() {
        let desktop = Desktop::from_listings(&[(
            "outputs",
            json!([{"name": "eDP-1", "enabled": false, "position": {"x": 0, "y": 0},
                    "logical_size": {"width": 1280, "height": 800}}]),
        )]);

        let error = format!("{:#}", desktop.extent().unwrap_err());
        assert!(error.contains("no enabled output"), "{error}");
    }

    #[test]
    fn each_family_is_read_at_most_once_and_only_when_needed() {
        let reads = Rc::new(RefCell::new(Vec::<String>::new()));
        let seen = Rc::clone(&reads);
        let desktop = Desktop::reading_with(Box::new(move |command: &str| {
            seen.borrow_mut().push(command.to_owned());
            Ok(json!([]))
        }));

        desktop.windows().unwrap();
        desktop.windows().unwrap();
        desktop.outputs().unwrap();

        assert_eq!(*reads.borrow(), ["windows", "outputs"]);
    }

    #[test]
    fn a_family_that_cannot_be_read_is_an_error_naming_it_not_an_empty_list() {
        let desktop = Desktop::reading_with(Box::new(|command: &str| {
            if command == "workspaces" {
                Err(anyhow::anyhow!("connection refused"))
            } else {
                Ok(json!({"not": "a list"}))
            }
        }));

        let unreadable = format!("{:#}", desktop.workspaces().unwrap_err());
        let malformed = format!("{:#}", desktop.windows().unwrap_err());

        assert!(
            unreadable.contains("could not read Umbriel's workspaces"),
            "{unreadable}"
        );
        assert!(unreadable.contains("connection refused"), "{unreadable}");
        assert!(
            malformed.contains("Umbriel's windows reply is not a list"),
            "{malformed}"
        );
    }
}
