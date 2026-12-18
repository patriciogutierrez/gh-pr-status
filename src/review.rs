//! Asking for a review through the team's Slack workflow.
//!
//! The workflow starts from a webhook: one `POST` with the reviewer, the
//! requester, the channel, the urgency, a comment and the PR's link, and it
//! posts the request with its "aprobar" button in the channel. Everything the
//! form offers comes from the app's settings, so the code holds no names or
//! IDs of its own. When each request was sent is kept in a local
//! SQLite file, so the rows still say so after a restart. The send and the
//! file block and run on the background executor.

use std::collections::HashMap;
use std::process::Command;

use rusqlite::{Connection, params};
use serde_json::json;

use crate::settings;
use crate::{db, tool};

/// The urgencies the workflow knows, as its stickers: the word shown, and
/// what is sent.
pub const URGENCIES: [(&str, &str); 4] = [
    ("highest", ":priority-highest:"),
    ("high", ":priority-high:"),
    ("medium", ":priority-medium:"),
    ("low", ":priority-low:"),
];

/// Someone or somewhere in Slack: the name shown, and the ID sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    pub id: String,
    /// The reviewer's GitHub login, when the entry gives one.
    pub github: Option<String>,
}

/// What the form needs, from the app's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub webhook: String,
    /// The user's own Slack ID, sent as the requester.
    pub requester: String,
    pub reviewers: Vec<Choice>,
    pub channels: Vec<Choice>,
}

/// What a `prmanager://solicitar-review` link fills in before the form
/// opens; anything left out keeps the form's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefill {
    pub reviewer: Option<String>,
    pub channel: Option<String>,
    pub urgency: Option<String>,
    pub comment: Option<String>,
}

/// The choice `wanted` names: by its name (case and accents aside), its
/// Slack ID or its GitHub login.
pub fn find_choice(choices: &[Choice], wanted: &str) -> Option<usize> {
    let name = plain(wanted.trim()).to_lowercase();
    choices.iter().position(|choice| {
        plain(&choice.name).to_lowercase() == name
            || choice.id == wanted.trim()
            || choice
                .github
                .as_deref()
                .is_some_and(|login| login.eq_ignore_ascii_case(wanted.trim()))
    })
}

/// What the link named that the form has no option for, said so the user
/// picks it by hand; `None` when everything matched.
pub fn unknown_prefill(config: &Config, prefill: &Prefill) -> Option<String> {
    let mut unknown = Vec::new();
    if let Some(wanted) = prefill
        .reviewer
        .as_deref()
        .filter(|wanted| find_choice(&config.reviewers, wanted).is_none())
    {
        unknown.push(format!("el reviewer «{wanted}»"));
    }
    if let Some(wanted) = prefill
        .channel
        .as_deref()
        .filter(|wanted| find_choice(&config.channels, wanted).is_none())
    {
        unknown.push(format!("el canal «{wanted}»"));
    }
    if let Some(wanted) = prefill
        .urgency
        .as_deref()
        .filter(|wanted| find_urgency(wanted).is_none())
    {
        unknown.push(format!("la urgencia «{wanted}»"));
    }
    (!unknown.is_empty()).then(|| format!("No encontré {}: elígelo a mano.", unknown.join(", ")))
}

/// The urgency `wanted` names, by its word or its sticker.
pub fn find_urgency(wanted: &str) -> Option<usize> {
    let wanted = wanted.trim().to_lowercase();
    URGENCIES
        .iter()
        .position(|(word, sticker)| *word == wanted || *sticker == wanted)
}

/// What one request says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub reviewer: String,
    pub channel: String,
    pub urgency: String,
    pub comment: String,
    pub pr_url: String,
}

/// `None` unless the webhook, the requester, a reviewer and a channel are all
/// configured, since the form needs every one of them.
pub fn config() -> Option<Config> {
    let config = Config {
        webhook: settings::get(settings::REVIEW_WEBHOOK)?,
        requester: settings::get(settings::SLACK_USER)?,
        reviewers: parse_choices(&settings::get(settings::REVIEWERS)?),
        channels: parse_choices(&settings::get(settings::REVIEW_CHANNELS)?),
    };
    (!config.reviewers.is_empty() && !config.channels.is_empty()).then_some(config)
}

/// `Name:ID,Name:ID:login`, in alphabetical order and without accents; a
/// third field is the reviewer's GitHub login. Entries without a colon are
/// skipped.
fn parse_choices(list: &str) -> Vec<Choice> {
    let mut choices: Vec<Choice> = list
        .split(',')
        .filter_map(|entry| {
            let mut fields = entry.split(':').map(str::trim);
            let (name, id) = (plain(fields.next()?), fields.next()?);
            let github = fields
                .next()
                .filter(|login| !login.is_empty())
                .map(str::to_string);
            (!name.is_empty() && !id.is_empty()).then(|| Choice {
                name,
                id: id.to_string(),
                github,
            })
        })
        .collect();
    choices.sort_by_key(|choice| choice.name.to_lowercase());
    choices
}

/// The name with its accents dropped: `Bastián` reads `Bastian`.
pub fn plain(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'Á' | 'À' | 'Ä' => 'A',
            'É' | 'È' | 'Ë' => 'E',
            'Í' | 'Ì' | 'Ï' => 'I',
            'Ó' | 'Ò' | 'Ö' => 'O',
            'Ú' | 'Ù' | 'Ü' => 'U',
            c => c,
        })
        .collect()
}

/// Posts the request to the workflow. Slack answers `{"ok":true}` when the
/// workflow started; anything else is its error.
pub fn send(config: &Config, request: &Request) -> Result<(), String> {
    let body = payload(config, request).to_string();
    let output = Command::new(tool::path("curl"))
        .args(["-sS", "--max-time", "15", "-X", "POST"])
        .args(["-H", "Content-Type: application/json"])
        .args(["-d", &body, &config.webhook])
        .output()
        .map_err(|error| format!("No se pudo ejecutar curl: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("No se pudo llegar a Slack: {}", stderr.trim()));
    }
    let answer = String::from_utf8_lossy(&output.stdout);
    match serde_json::from_str::<serde_json::Value>(&answer) {
        Ok(value) if value["ok"].as_bool() == Some(true) => Ok(()),
        Ok(value) => Err(format!(
            "Slack rechazó el pedido: {}",
            value["error"].as_str().unwrap_or(answer.trim())
        )),
        Err(_) => {
            Err("Slack respondió algo que no es JSON; ¿la URL es la del webhook?".to_string())
        }
    }
}

/// A review asked for through the workflow: when, in which channel, and,
/// once found, the message it posted and how many replies it has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// Seconds since the epoch.
    pub at: i64,
    pub channel: String,
    pub ts: Option<String>,
    pub permalink: Option<String>,
    pub replies: i64,
}

/// Every review asked for, by PR URL.
pub fn asked() -> Result<HashMap<String, Asked>, String> {
    read_asked(&open()?)
}

pub fn remember(url: &str, asked: &Asked) -> Result<(), String> {
    write_asked(&open()?, url, asked)
}

fn read_asked(db: &Connection) -> Result<HashMap<String, Asked>, String> {
    let mut statement = db
        .prepare("SELECT url, asked_at, channel, ts, permalink, replies FROM requests")
        .map_err(db_error)?;
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                Asked {
                    at: row.get(1)?,
                    channel: row.get(2)?,
                    ts: row.get(3)?,
                    permalink: row.get(4)?,
                    replies: row.get(5)?,
                },
            ))
        })
        .and_then(|rows| rows.collect())
        .map_err(db_error)
}

fn write_asked(db: &Connection, url: &str, asked: &Asked) -> Result<(), String> {
    db.execute(
        "INSERT INTO requests (url, asked_at, channel, ts, permalink, replies)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(url) DO UPDATE SET
             asked_at = excluded.asked_at, channel = excluded.channel, ts = excluded.ts,
             permalink = excluded.permalink, replies = excluded.replies",
        params![
            url,
            asked.at,
            asked.channel,
            asked.ts,
            asked.permalink,
            asked.replies
        ],
    )
    .map(drop)
    .map_err(db_error)
}

fn open() -> Result<Connection, String> {
    let db = db::open("reviews.sqlite")?;
    migrate(&db)?;
    Ok(db)
}

fn migrate(db: &Connection) -> Result<(), String> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS requests (
             url TEXT PRIMARY KEY,
             asked_at INTEGER NOT NULL,
             channel TEXT NOT NULL DEFAULT '',
             ts TEXT,
             permalink TEXT,
             replies INTEGER NOT NULL DEFAULT 0
         );",
    )
    .map_err(db_error)?;

    // Files from before the Slack message was tracked lack the columns. The
    // window opens several connections at once, so the check and the change
    // hold the write lock.
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let has_channel = tx
        .prepare("SELECT 1 FROM pragma_table_info('requests') WHERE name = 'channel'")
        .and_then(|mut statement| statement.exists([]))
        .map_err(db_error)?;
    if !has_channel {
        tx.execute_batch(
            "ALTER TABLE requests ADD COLUMN channel TEXT NOT NULL DEFAULT '';
             ALTER TABLE requests ADD COLUMN ts TEXT;
             ALTER TABLE requests ADD COLUMN permalink TEXT;
             ALTER TABLE requests ADD COLUMN replies INTEGER NOT NULL DEFAULT 0;",
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)
}

fn db_error(error: rusqlite::Error) -> String {
    format!("Error de la base local de reviews: {error}")
}

fn payload(config: &Config, request: &Request) -> serde_json::Value {
    json!({
        "reviewer": request.reviewer,
        "requester": config.requester,
        "channel": request.channel,
        "urgency": request.urgency,
        "comment": request.comment,
        "pr_url": request.pr_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_found_by_its_name_its_slack_id_or_its_github_login() {
        let choices = parse_choices("Max Vargas:U1:mvargas33,Bastián:U2");

        assert_eq!(find_choice(&choices, "max vargas"), Some(1));
        assert_eq!(find_choice(&choices, "bastian"), Some(0));
        assert_eq!(find_choice(&choices, "U2"), Some(0));
        assert_eq!(find_choice(&choices, "MVargas33"), Some(1));
        assert_eq!(find_choice(&choices, "nadie"), None);
    }

    #[test]
    fn the_form_says_which_link_values_it_could_not_match() {
        let config = Config {
            webhook: "https://hooks".to_string(),
            requester: "U0".to_string(),
            reviewers: parse_choices("Max Vargas:U1:mvargas33"),
            channels: parse_choices("team-payins-cl-prs:C1"),
        };
        let prefill = Prefill {
            reviewer: Some("Nadie".to_string()),
            channel: Some("team-payins-cl-prs".to_string()),
            urgency: Some("ya".to_string()),
            comment: None,
        };

        let unknown = unknown_prefill(&config, &prefill);

        assert_eq!(
            unknown.as_deref(),
            Some("No encontré el reviewer «Nadie», la urgencia «ya»: elígelo a mano.")
        );
        assert_eq!(unknown_prefill(&config, &Prefill::default()), None);
    }

    #[test]
    fn an_urgency_is_found_by_its_word_or_its_sticker() {
        assert_eq!(find_urgency("High"), Some(1));
        assert_eq!(find_urgency(":priority-low:"), Some(3));
        assert_eq!(find_urgency("urgente"), None);
    }

    #[test]
    fn choices_come_as_name_colon_id_pairs_sorted_and_without_accents() {
        let choices = parse_choices("Pato:U1, Matute : U2 : nmaturana,sin-id,:U3,Bastián:U4");

        assert_eq!(
            choices,
            [
                Choice {
                    name: "Bastian".to_string(),
                    id: "U4".to_string(),
                    github: None,
                },
                Choice {
                    name: "Matute".to_string(),
                    id: "U2".to_string(),
                    github: Some("nmaturana".to_string()),
                },
                Choice {
                    name: "Pato".to_string(),
                    id: "U1".to_string(),
                    github: None,
                },
            ]
        );
    }

    #[test]
    fn a_request_is_remembered_and_asking_again_updates_it() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        let url = "https://github.com/acme/demo/pull/1";
        let first = Asked {
            at: 100,
            channel: "C1".to_string(),
            ..Asked::default()
        };
        let found = Asked {
            at: 200,
            channel: "C1".to_string(),
            ts: Some("1.0".to_string()),
            permalink: Some("https://slack/p1".to_string()),
            replies: 2,
        };

        write_asked(&db, url, &first).unwrap();
        write_asked(&db, url, &found).unwrap();

        assert_eq!(
            read_asked(&db).unwrap(),
            HashMap::from([(url.to_string(), found)])
        );
    }

    #[test]
    fn a_file_from_before_slack_messages_gains_the_columns() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE requests (url TEXT PRIMARY KEY, asked_at INTEGER NOT NULL);
             INSERT INTO requests VALUES ('u', 5);",
        )
        .unwrap();

        migrate(&db).unwrap();
        migrate(&db).unwrap();

        assert_eq!(read_asked(&db).unwrap()["u"].at, 5);
    }

    #[test]
    fn the_payload_carries_every_field_the_workflow_expects() {
        let config = Config {
            webhook: String::new(),
            requester: "U0".to_string(),
            reviewers: Vec::new(),
            channels: Vec::new(),
        };
        let request = Request {
            reviewer: "U1".to_string(),
            channel: "C1".to_string(),
            urgency: ":priority-high:".to_string(),
            comment: "por favor".to_string(),
            pr_url: "https://github.com/acme/demo/pull/1".to_string(),
        };

        let payload = payload(&config, &request);

        assert_eq!(payload["requester"], "U0");
        assert_eq!(payload["reviewer"], "U1");
        assert_eq!(payload["urgency"], ":priority-high:");
        assert_eq!(payload["pr_url"], "https://github.com/acme/demo/pull/1");
    }
}
