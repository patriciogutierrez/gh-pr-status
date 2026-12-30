//! The control agent: a Claude Code session under Remote Control, so the
//! user can drive the app from the phone. It reads what the app shows from
//! `estado.json`, which the window keeps current, and acts by opening
//! `prmanager://` links, which the app takes as commands. It works from a
//! folder of its own whose `CLAUDE.md` the app rewrites on every launch.
//! Everything here blocks and runs on the background executor, except
//! [`parse`].

use std::path::{Path, PathBuf};

use crate::agent;
use crate::review::Prefill;

/// Where the control agent works, under the home folder.
const CONTROL_DIR: &str = "orca/control";
/// The state the window publishes, in the app's data folder.
const STATE_FILE: &str = "estado.json";
/// What the session is called in the Claude app.
pub const NAME: &str = "Control · PR Manager";
/// The scheme the app registers for its links.
const SCHEME: &str = "prmanager://";

/// What a `prmanager://` link asks the app to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `nuevo-agente?grupo=<id>[&remoto=1]`: one more agent in the group.
    NewAgent { group: i64, remote: bool },
    /// `pedir?pr=<url>`: hand the PR's next action to its group's agent.
    Ask { url: String },
    /// `solicitar-review?pr=<url>[&reviewer=…&canal=…&urgencia=…&comentario=…]`:
    /// the review form for the PR, filled in, for the user to send.
    Review { url: String, prefill: Prefill },
    /// `agente?sesion=<id>`: the panel on that terminal, with its group, as a
    /// notification about it opens.
    Agent { session: u64 },
    /// `pr?url=<url>`: the PR's group, as a notification about it opens.
    Pull { url: String },
}

/// The link that shows the terminal `session` in its group.
pub fn agent_link(session: u64) -> String {
    format!("{SCHEME}agente?sesion={session}")
}

/// The link that shows the PR at `url` in its group.
pub fn pull_link(url: &str) -> String {
    format!("{SCHEME}pr?url={}", encode(url))
}

/// Whether `link` is one of the app's own.
pub fn is_link(link: &str) -> bool {
    link.starts_with(SCHEME)
}

/// The command in a `prmanager://` link, if it is one the app knows.
pub fn parse(link: &str) -> Option<Command> {
    let rest = link.strip_prefix(SCHEME)?;
    let (verb, query) = rest.split_once('?').unwrap_or((rest, ""));
    let param = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| decode(value))
    };
    match verb.trim_end_matches('/') {
        "nuevo-agente" => Some(Command::NewAgent {
            group: param("grupo")?.parse().ok()?,
            remote: param("remoto").is_some_and(|value| value == "1"),
        }),
        "pedir" => Some(Command::Ask { url: param("pr")? }),
        "solicitar-review" => Some(Command::Review {
            url: param("pr")?,
            prefill: Prefill {
                reviewer: param("reviewer"),
                channel: param("canal"),
                urgency: param("urgencia"),
                comment: param("comentario"),
            },
        }),
        "agente" => Some(Command::Agent {
            session: param("sesion")?.parse().ok()?,
        }),
        "pr" => Some(Command::Pull { url: param("url")? }),
        _ => None,
    }
}

/// Percent-encodes a link's parameter, the reverse of [`decode`].
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Undoes the percent-encoding of a link's parameter.
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 3;
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Where the control agent runs and what starts it.
pub fn launch() -> Result<agent::Launch, String> {
    let dir = home()?.join(CONTROL_DIR);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("No se pudo crear {}: {error}", dir.display()))?;
    let state = state_path()?;
    std::fs::write(dir.join("CLAUDE.md"), claude_md(&state))
        .map_err(|error| format!("No se pudo escribir el CLAUDE.md de control: {error}"))?;
    let data = state
        .parent()
        .unwrap_or(&state)
        .to_string_lossy()
        .to_string();
    let mut command = format!("claude --add-dir {}", agent::quote(&data));
    if agent::has_conversation(&dir)? {
        command.push_str(" --continue");
    }
    command.push_str(&format!(" --remote-control {}", agent::quote(NAME)));
    Ok(agent::Launch { dir, command })
}

/// Writes `estado.json` whole, through a temporary file, so the agent never
/// reads half of it.
pub fn write_state(json: &str) -> Result<(), String> {
    let path = state_path()?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, json)
        .and_then(|()| std::fs::rename(&temporary, &path))
        .map_err(|error| format!("No se pudo escribir {}: {error}", path.display()))
}

fn state_path() -> Result<PathBuf, String> {
    Ok(home()?
        .join("Library/Application Support/PR Manager")
        .join(STATE_FILE))
}

fn claude_md(state: &Path) -> String {
    format!(
        "# Control de PR Manager

Eres el panel de control de PR Manager, la app de este Mac que agrupa los PRs del usuario y \
corre un agente de Claude Code por grupo. El usuario te escribe desde el celular. Lo mantiene \
la app; no lo edites.

## Qué hay

`{state}` tiene lo que muestra la app, al día: cada grupo (`id`, `name`) con sus agentes \
(`label`, `state`: working, waiting o ended; `remote`) y sus PRs abiertos (`repo`, `number`, \
`title`, `url`, `action` con la siguiente acción, `askable` si un agente la puede hacer, \
`subgroup`), y en `loose` los PRs sin grupo. `updated` dice a qué hora la app los recargó. \
Léelo de nuevo cada vez que te pregunten; no confíes en lo que leíste antes.

## Qué puedes hacer

Solo esto, abriendo un link con `open` (la app lo recibe y lo hace):

- Abrir un agente en un grupo: `open 'prmanager://nuevo-agente?grupo=<id>&remoto=1'`. Con \
`remoto=1` queda con Remote Control y aparece en el celular del usuario a los segundos; sin él, \
solo en el Mac.
- Pedirle al agente de su grupo la siguiente acción de un PR (solo si `askable` es true): \
`open 'prmanager://pedir?pr=<url del PR, con percent-encoding>'`.
- {review}

No cambies código, no hagas push ni merge, y no toques otros archivos: para eso están los \
agentes de cada grupo. Responde corto, pensando en la pantalla de un celular.
",
        state = state.display(),
        review = agent::REVIEW_HOW_TO,
    )
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "No se encontró HOME".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_agent_link_names_the_group_and_whether_it_is_remote() {
        assert_eq!(
            parse("prmanager://nuevo-agente?grupo=4&remoto=1"),
            Some(Command::NewAgent {
                group: 4,
                remote: true
            })
        );
        assert_eq!(
            parse("prmanager://nuevo-agente/?grupo=4"),
            Some(Command::NewAgent {
                group: 4,
                remote: false
            })
        );
        assert_eq!(parse("prmanager://nuevo-agente?grupo=x"), None);
    }

    #[test]
    fn notification_links_read_back_as_what_they_show() {
        let url = "https://github.com/Toku-IA/x/pull/7";

        assert_eq!(parse(&agent_link(5)), Some(Command::Agent { session: 5 }));
        assert_eq!(
            parse(&pull_link(url)),
            Some(Command::Pull {
                url: url.to_string()
            })
        );
    }

    #[test]
    fn an_ask_link_carries_the_decoded_pull_request_url() {
        assert_eq!(
            parse("prmanager://pedir?pr=https%3A%2F%2Fgithub.com%2FToku-IA%2Fx%2Fpull%2F7"),
            Some(Command::Ask {
                url: "https://github.com/Toku-IA/x/pull/7".to_string()
            })
        );
    }

    #[test]
    fn a_review_link_carries_the_pull_request_and_what_to_fill_in() {
        assert_eq!(
            parse(
                "prmanager://solicitar-review?pr=https%3A%2F%2Fgithub.com%2FToku-IA%2Fx%2Fpull%2F7\
                 &reviewer=Max%20Vargas&urgencia=high&comentario=Revisa+esto"
            ),
            Some(Command::Review {
                url: "https://github.com/Toku-IA/x/pull/7".to_string(),
                prefill: Prefill {
                    reviewer: Some("Max Vargas".to_string()),
                    channel: None,
                    urgency: Some("high".to_string()),
                    comment: Some("Revisa esto".to_string()),
                },
            })
        );
        assert_eq!(parse("prmanager://solicitar-review?reviewer=Max"), None);
    }

    #[test]
    fn other_links_are_ignored() {
        assert_eq!(parse("prmanager://borrar-todo"), None);
        assert_eq!(parse("https://github.com"), None);
        assert_eq!(parse("prmanager://pedir?pr=%zz"), None);
    }
}
