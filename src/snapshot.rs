//! Where the user left the window, kept so the next launch opens there: the
//! sidebar's selection, the tab, whether the agents' panel was open, and
//! each group's agents with the conversation each one runs and the tab
//! shown. It is saved as JSON in the groups' file.

use serde_json::{Value, json};

/// What the sidebar had selected.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Place {
    All,
    Loose,
    Folder(i64),
}

/// The tab shown, a review list by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Mine,
    Merged,
    Reviews(String),
}

/// One of a group's agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub group: i64,
    /// Which of the group's agents it is, from 1.
    pub nth: usize,
    pub remote: bool,
    /// The Claude Code conversation it runs.
    pub conversation: String,
    /// Whether it was the tab its group's panel showed.
    pub shown: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub place: Place,
    pub view: View,
    pub panel_open: bool,
    /// In their tabs' order.
    pub agents: Vec<Agent>,
}

impl Snapshot {
    pub fn to_json(&self) -> String {
        let place = match self.place {
            Place::All => "all".to_string(),
            Place::Loose => "loose".to_string(),
            Place::Folder(id) => format!("folder:{id}"),
        };
        let view = match &self.view {
            View::Mine => "mine".to_string(),
            View::Merged => "merged".to_string(),
            View::Reviews(list) => format!("reviews:{list}"),
        };
        let agents: Vec<Value> = self
            .agents
            .iter()
            .map(|agent| {
                json!({
                    "group": agent.group,
                    "nth": agent.nth,
                    "remote": agent.remote,
                    "conversation": agent.conversation,
                    "shown": agent.shown,
                })
            })
            .collect();
        json!({
            "place": place,
            "view": view,
            "panel_open": self.panel_open,
            "agents": agents,
        })
        .to_string()
    }

    /// The snapshot in `text`; `None` when it isn't one, as from an older
    /// or a damaged file, so the app opens as on a first launch.
    pub fn from_json(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let place = match value["place"].as_str()? {
            "all" => Place::All,
            "loose" => Place::Loose,
            other => Place::Folder(other.strip_prefix("folder:")?.parse().ok()?),
        };
        let view = match value["view"].as_str()? {
            "mine" => View::Mine,
            "merged" => View::Merged,
            other => View::Reviews(other.strip_prefix("reviews:")?.to_string()),
        };
        let agents = value["agents"]
            .as_array()?
            .iter()
            .filter_map(|agent| {
                Some(Agent {
                    group: agent["group"].as_i64()?,
                    nth: usize::try_from(agent["nth"].as_u64()?).ok()?,
                    remote: agent["remote"].as_bool()?,
                    conversation: agent["conversation"].as_str()?.to_string(),
                    shown: agent["shown"].as_bool()?,
                })
            })
            .collect();
        Some(Self {
            place,
            view,
            panel_open: value["panel_open"].as_bool()?,
            agents,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_reads_back_as_it_was_saved() {
        let snapshot = Snapshot {
            place: Place::Folder(20),
            view: View::Reviews("waiting".to_string()),
            panel_open: true,
            agents: vec![
                Agent {
                    group: 20,
                    nth: 1,
                    remote: false,
                    conversation: "a".to_string(),
                    shown: false,
                },
                Agent {
                    group: 20,
                    nth: 2,
                    remote: true,
                    conversation: "b".to_string(),
                    shown: true,
                },
            ],
        };

        assert_eq!(Snapshot::from_json(&snapshot.to_json()), Some(snapshot));
    }

    #[test]
    fn text_that_is_not_a_snapshot_reads_as_none() {
        assert_eq!(Snapshot::from_json("{}"), None);
        assert_eq!(Snapshot::from_json("no"), None);
    }
}
