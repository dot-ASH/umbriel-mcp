use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub index: u64,
    pub output: String,
    pub layout: String,
    pub active: bool,
    pub focused: bool,
}

impl Workspace {
    pub fn position(&self) -> String {
        format!("{}:{}", self.output, self.index)
    }

    pub fn describe(&self) -> String {
        let named = self.name != self.index.to_string() && !self.name.is_empty();
        let name = if named {
            format!(" {:?}", self.name)
        } else {
            String::new()
        };
        format!("{}{name} (id {})", self.position(), self.id)
    }
}

pub fn from_listing(listing: &[Value]) -> Vec<Workspace> {
    listing
        .iter()
        .filter_map(|entry| {
            let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
            let flag = |key: &str| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
            Some(Workspace {
                id: text("id")?,
                name: text("name").unwrap_or_default(),
                index: entry.get("index")?.as_u64()?,
                output: text("output").unwrap_or_default(),
                layout: text("layout").unwrap_or_default(),
                active: flag("active"),
                focused: flag("focused"),
            })
        })
        .collect()
}

fn known_workspaces(all: &[Workspace]) -> String {
    all.iter()
        .map(Workspace::describe)
        .collect::<Vec<_>>()
        .join(", ")
}

fn position_asked_for(wanted: &str) -> Option<u64> {
    let digits = wanted
        .strip_prefix("ws")
        .map(|rest| rest.trim_start_matches([' ', '-', ':']))
        .unwrap_or(wanted);
    digits.parse().ok()
}

fn on_output<'a>(found: Vec<&'a Workspace>, output: Option<&str>) -> Vec<&'a Workspace> {
    found
        .into_iter()
        .filter(|workspace| output.is_none_or(|output| workspace.output == output))
        .collect()
}

fn at_output_position<'a>(wanted: &str, all: &'a [Workspace]) -> Option<&'a Workspace> {
    let (output, position) = wanted.rsplit_once(':')?;
    let position: u64 = position.parse().ok()?;
    all.iter()
        .find(|workspace| workspace.output == output && workspace.index == position)
}

pub fn matching<'a>(
    wanted: &str,
    output: Option<&str>,
    all: &'a [Workspace],
) -> Result<Vec<&'a Workspace>, String> {
    let wanted = wanted.trim();
    let by_id = all.iter().find(|workspace| workspace.id == wanted);
    if let (Some(exact), Some(at_position)) = (by_id, at_output_position(wanted, all))
        && exact.id != at_position.id
    {
        return Err(format!(
            "{wanted:?} could mean two workspaces: the workspace at position {} on {}, {}, or \
             the one whose id is {wanted}, {}; pass workspace \"{}\" or \"{}\" with output \
             \"{}\" to choose",
            at_position.index,
            at_position.output,
            at_position.describe(),
            exact.describe(),
            at_position.index,
            exact.index,
            at_position.output
        ));
    }
    if let Some(exact) = by_id {
        return match output {
            Some(output) if output != exact.output => Err(format!(
                "workspace {} is on {}, not {output}",
                exact.describe(),
                exact.output
            )),
            _ => Ok(vec![exact]),
        };
    }
    let quoted_name = wanted
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .filter(|name| !name.is_empty());
    let found = if let Some(name) = quoted_name {
        on_output(
            all.iter()
                .filter(|workspace| workspace.name.eq_ignore_ascii_case(name))
                .collect(),
            output,
        )
    } else if let Some((named_output, position)) = wanted
        .rsplit_once(':')
        .and_then(|(name, position)| Some((name, position.parse::<u64>().ok()?)))
        .filter(|(name, _)| all.iter().any(|workspace| workspace.output == *name))
    {
        all.iter()
            .filter(|workspace| workspace.output == named_output && workspace.index == position)
            .collect()
    } else if let Some(position) = position_asked_for(wanted) {
        on_output(
            all.iter()
                .filter(|workspace| workspace.index == position)
                .collect(),
            output,
        )
    } else {
        on_output(
            all.iter()
                .filter(|workspace| workspace.name.eq_ignore_ascii_case(wanted))
                .collect(),
            output,
        )
    };
    if found.is_empty() {
        return Err(format!(
            "no workspace matches {wanted:?}{}; the workspaces are {}",
            output
                .map(|output| format!(" on {output}"))
                .unwrap_or_default(),
            known_workspaces(all)
        ));
    }
    Ok(found)
}

pub fn the_one<'a>(
    wanted: &str,
    output: Option<&str>,
    all: &'a [Workspace],
) -> Result<&'a Workspace, String> {
    let found = matching(wanted, output, all)?;
    if let [only] = found.as_slice() {
        return Ok(only);
    }
    let focused_output = all
        .iter()
        .find(|workspace| workspace.focused)
        .map(|workspace| workspace.output.as_str());
    let is_position = position_asked_for(wanted.trim()).is_some();
    if is_position
        && let Some(on_focused) = found
            .iter()
            .find(|workspace| Some(workspace.output.as_str()) == focused_output)
    {
        return Ok(on_focused);
    }
    Err(format!(
        "{:?} is on more than one monitor ({}); pass output to choose one",
        wanted.trim(),
        found
            .iter()
            .map(|workspace| workspace.describe())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::{Workspace, from_listing, matching, the_one};
    use serde_json::json;

    fn workspace(id: &str, name: &str, index: u64, output: &str, focused: bool) -> Workspace {
        Workspace {
            id: id.to_owned(),
            name: name.to_owned(),
            index,
            output: output.to_owned(),
            layout: "dwindle".to_owned(),
            active: focused,
            focused,
        }
    }

    fn desktop() -> Vec<Workspace> {
        vec![
            workspace("HDMI-A-1:1", "1", 1, "HDMI-A-1", false),
            workspace("HDMI-A-1:7", "4", 4, "HDMI-A-1", false),
            workspace("DP-1:2", "1", 1, "DP-1", true),
            workspace("DP-1:9", "4", 4, "DP-1", false),
            workspace("DP-1:12", "web", 5, "DP-1", false),
            workspace("HDMI-A-1:15", "web", 2, "HDMI-A-1", false),
        ]
    }

    fn ids(found: Vec<&Workspace>) -> Vec<&str> {
        found
            .into_iter()
            .map(|workspace| workspace.id.as_str())
            .collect()
    }

    #[test]
    fn workspaces_are_read_from_umbriels_listing() {
        let listing = json!([{"id": "DP-1:9", "name": "4", "index": 4, "output": "DP-1",
                              "layout": "scrolling", "active": true, "focused": false}]);

        assert_eq!(
            from_listing(listing.as_array().unwrap()),
            vec![Workspace {
                id: "DP-1:9".to_owned(),
                name: "4".to_owned(),
                index: 4,
                output: "DP-1".to_owned(),
                layout: "scrolling".to_owned(),
                active: true,
                focused: false,
            }]
        );
    }

    #[test]
    fn a_position_is_matched_by_index_not_by_the_ids_serial() {
        let all = desktop();

        assert_eq!(
            ids(matching("4", None, &all).unwrap()),
            ["HDMI-A-1:7", "DP-1:9"]
        );
        assert_eq!(ids(matching("4", Some("DP-1"), &all).unwrap()), ["DP-1:9"]);
        assert_eq!(
            ids(matching("ws 4", Some("DP-1"), &all).unwrap()),
            ["DP-1:9"]
        );
    }

    #[test]
    fn a_global_id_and_an_output_with_a_position_both_name_one_workspace() {
        let all = desktop();

        assert_eq!(
            ids(matching("HDMI-A-1:7", None, &all).unwrap()),
            ["HDMI-A-1:7"]
        );
        assert_eq!(ids(matching("DP-1:4", None, &all).unwrap()), ["DP-1:9"]);
    }

    #[test]
    fn a_name_matches_on_every_monitor_unless_an_output_is_given() {
        let all = desktop();

        assert_eq!(
            ids(matching("Web", None, &all).unwrap()),
            ["DP-1:12", "HDMI-A-1:15"]
        );
        assert_eq!(
            ids(matching("web", Some("DP-1"), &all).unwrap()),
            ["DP-1:12"]
        );
    }

    #[test]
    fn an_unknown_workspace_lists_the_known_ones() {
        let message = matching("14", None, &desktop()).unwrap_err();

        assert!(message.contains("no workspace matches \"14\""), "{message}");
        assert!(message.contains("DP-1:4 (id DP-1:9)"), "{message}");
        assert!(message.contains("DP-1:5 \"web\" (id DP-1:12)"), "{message}");
    }

    #[test]
    fn an_id_on_another_output_than_asked_for_is_refused() {
        let message = matching("DP-1:9", Some("HDMI-A-1"), &desktop()).unwrap_err();

        assert!(message.contains("is on DP-1, not HDMI-A-1"), "{message}");
    }

    #[test]
    fn a_bare_position_for_an_action_means_the_focused_monitor() {
        assert_eq!(the_one("4", None, &desktop()).unwrap().id, "DP-1:9");
    }

    #[test]
    fn a_name_on_several_monitors_is_refused_for_an_action_with_the_choices() {
        let message = the_one("web", None, &desktop()).unwrap_err();

        assert!(
            message.contains("\"web\" is on more than one monitor"),
            "{message}"
        );
        assert!(message.contains("DP-1:5"), "{message}");
        assert!(message.contains("HDMI-A-1:2"), "{message}");
        assert!(message.contains("pass output"), "{message}");
        assert_eq!(
            the_one("web", Some("HDMI-A-1"), &desktop()).unwrap().id,
            "HDMI-A-1:15"
        );
    }

    #[test]
    fn a_workspace_describes_itself_by_position_name_and_id() {
        let all = desktop();
        assert_eq!(all[1].describe(), "HDMI-A-1:4 (id HDMI-A-1:7)");
        assert_eq!(all[4].describe(), "DP-1:5 \"web\" (id DP-1:12)");
    }

    #[test]
    fn an_id_that_reads_as_another_workspaces_position_is_refused_with_both_choices() {
        let shuffled = vec![
            workspace("DP-1:2", "1", 1, "DP-1", true),
            workspace("DP-1:5", "2", 2, "DP-1", false),
        ];

        assert_eq!(
            matching("DP-1:2", None, &shuffled).unwrap_err(),
            "\"DP-1:2\" could mean two workspaces: the workspace at position 2 on DP-1, \
             DP-1:2 (id DP-1:5), or the one whose id is DP-1:2, DP-1:1 (id DP-1:2); pass \
             workspace \"2\" or \"1\" with output \"DP-1\" to choose"
        );
        assert_eq!(
            ids(matching("DP-1:5", None, &shuffled).unwrap()),
            ["DP-1:5"]
        );
        assert_eq!(
            ids(matching("DP-1:1", None, &shuffled).unwrap()),
            ["DP-1:2"]
        );
    }

    #[test]
    fn a_quoted_selector_is_looked_up_only_by_name_as_umbriel_does() {
        let renamed = vec![
            workspace("DP-1:2", "4", 1, "DP-1", true),
            workspace("DP-1:9", "web", 4, "DP-1", false),
        ];

        assert_eq!(ids(matching("\"4\"", None, &renamed).unwrap()), ["DP-1:2"]);
        assert_eq!(ids(matching("4", None, &renamed).unwrap()), ["DP-1:9"]);
    }
}
