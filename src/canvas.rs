//! The Slack canvas: what the app shows, written as a canvas the user opens
//! from the phone, and rewritten whole whenever it changes. It is made the
//! first time with the user token and its id kept; if it is deleted, the
//! next change makes a new one. Writing blocks and runs on the background
//! executor; [`markdown`] doesn't.

use serde_json::{Value, json};

use crate::slack;

/// The canvas's title in Slack.
const TITLE: &str = "PR Manager";

/// The canvas for the app's state, as `estado.json` holds it.
pub fn markdown(state: &Value) -> String {
    let mut text = format!(
        "Actualizado {} · lo mantiene PR Manager, no lo edites\n",
        state["updated"].as_str().unwrap_or("—")
    );
    if let Some(error) = state["error"].as_str() {
        text.push_str(&format!("\n:warning: {}\n", escape(error)));
    }
    for group in state["groups"].as_array().into_iter().flatten() {
        text.push_str(&format!(
            "\n## {}\n\n",
            escape(group["name"].as_str().unwrap_or(""))
        ));
        let agents = list(&group["agents"]);
        let pulls = list(&group["pulls"]);
        for agent in agents {
            let remote = if agent["remote"].as_bool() == Some(true) {
                " `remoto`"
            } else {
                ""
            };
            let (dot, words) = match agent["state"].as_str() {
                Some("working") => (":large_yellow_circle:", "trabajando"),
                Some("waiting") => (":large_green_circle:", "espera tu respuesta"),
                _ => (":white_circle:", "terminó"),
            };
            text.push_str(&format!(
                "{dot} **{}**{remote}: {words}\n\n",
                escape(agent["label"].as_str().unwrap_or(""))
            ));
        }
        if pulls.is_empty() {
            text.push_str(if agents.is_empty() {
                "_Sin agentes · sin PRs abiertos_\n"
            } else {
                "_Sin PRs abiertos_\n"
            });
            continue;
        }
        if agents.is_empty() {
            text.push_str("_Sin agentes_\n\n");
        }
        let own: Vec<_> = pulls
            .iter()
            .filter(|pull| pull["subgroup"].is_null())
            .collect();
        push_pulls(&mut text, &own);
        let mut subgroups: Vec<&str> = Vec::new();
        for name in pulls.iter().filter_map(|pull| pull["subgroup"].as_str()) {
            if !subgroups.contains(&name) {
                subgroups.push(name);
            }
        }
        for name in subgroups {
            text.push_str(&format!("\n**{}**\n\n", escape(name)));
            let members: Vec<_> = pulls
                .iter()
                .filter(|pull| pull["subgroup"].as_str() == Some(name))
                .collect();
            push_pulls(&mut text, &members);
        }
    }
    let loose = list(&state["loose"]);
    if !loose.is_empty() {
        text.push_str("\n## Sin grupo\n\n");
        push_pulls(&mut text, &loose.iter().collect::<Vec<_>>());
    }
    text.push_str(
        "\n---\n\n:large_yellow_circle: trabajando · :large_green_circle: espera tu respuesta · \
:white_circle: terminó · :red_circle: algo traba el PR · :hourglass_flowing_sand: espera algo · \
:white_check_mark: listo para mergear\n",
    );
    text
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn push_pulls(text: &mut String, pulls: &[&Value]) {
    for pull in pulls {
        let mark = match pull["tone"].as_str() {
            Some("red") => ":red_circle:",
            Some("green") => ":white_check_mark:",
            Some("muted") => ":white_circle:",
            _ => ":hourglass_flowing_sand:",
        };
        let draft = if pull["draft"].as_bool() == Some(true) {
            " · borrador"
        } else {
            ""
        };
        text.push_str(&format!(
            "- {mark} [{} #{}]({}) {} · _{}_{draft}\n",
            escape(pull["repo"].as_str().unwrap_or("")),
            pull["number"],
            pull["url"].as_str().unwrap_or(""),
            escape(pull["title"].as_str().unwrap_or("")),
            escape(pull["action"].as_str().unwrap_or("")),
        ));
    }
}

/// Keeps a title's own brackets, stars and the like from reading as markdown.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | '#' | '|' | '~'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Writes `markdown` over the canvas with id `canvas`, or makes one when
/// there is none or it was deleted. Returns the id now in use.
pub fn publish(token: &str, canvas: Option<&str>, markdown: &str) -> Result<String, String> {
    let content = json!({"type": "markdown", "markdown": markdown});
    if let Some(id) = canvas {
        let edited = slack::post(
            token,
            "canvases.edit",
            &json!({
                "canvas_id": id,
                "changes": [{"operation": "replace", "document_content": content}],
            }),
        );
        match edited {
            Ok(_) => return Ok(id.to_string()),
            Err(error) if !error.contains("canvas_not_found") => return Err(error),
            Err(_) => {}
        }
    }
    let created = slack::post(
        token,
        "canvases.create",
        &json!({"title": TITLE, "document_content": content}),
    )?;
    created["canvas_id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Slack no devolvió el id del canvas".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_lists_its_agents_then_its_pulls_by_subgroup() {
        let state = json!({
            "updated": "14:32",
            "groups": [{
                "name": "Pagos",
                "agents": [{"label": "Agente 2 · Pagos", "state": "working", "remote": true}],
                "pulls": [
                    {"repo": "databases", "number": 7, "url": "https://g/7", "title": "Índice",
                     "action": "Mergear", "tone": "green", "draft": false, "subgroup": null},
                    {"repo": "front", "number": 9, "url": "https://g/9", "title": "[WIP] *Botón*",
                     "action": "Arreglar CI", "tone": "red", "draft": true, "subgroup": "Front"},
                ],
            }],
            "loose": [],
        });

        let text = markdown(&state);

        assert!(text.starts_with("Actualizado 14:32"));
        assert!(text.contains(":large_yellow_circle: **Agente 2 · Pagos** `remoto`: trabajando"));
        assert!(
            text.contains("- :white_check_mark: [databases #7](https://g/7) Índice · _Mergear_\n")
        );
        assert!(text.contains(
            "**Front**\n\n- :red_circle: [front #9](https://g/9) \\[WIP\\] \\*Botón\\* · _Arreglar CI_ · borrador"
        ));
        assert!(!text.contains("## Sin grupo"));
    }

    #[test]
    fn an_empty_group_says_so_and_loose_pulls_get_their_own_section() {
        let state = json!({
            "updated": "09:00",
            "groups": [{"name": "Vacío", "agents": [], "pulls": []}],
            "loose": [{"repo": "x", "number": 1, "url": "https://g/1", "title": "t",
                       "action": "Sacar de borrador", "tone": "muted", "draft": true}],
        });

        let text = markdown(&state);

        assert!(text.contains("## Vacío\n\n_Sin agentes · sin PRs abiertos_"));
        assert!(text.contains("## Sin grupo\n\n- :white_circle: [x #1](https://g/1) t"));
    }
}
