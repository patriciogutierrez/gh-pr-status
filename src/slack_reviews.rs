//! The review requests the team's "Solicitar Review" workflows (v2 and v3)
//! post in Slack, read from their text, and whether someone clicked their
//! "Aprobar" button. Only the ones the user asked for or was asked for are
//! kept, in `reviews.sqlite` next to the ones sent from the app. Everything
//! here blocks and runs off the main thread.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::{db, slack};

/// How far back the first catch-up of a channel reads.
const FIRST_DAYS: i64 = 7;
/// Pages of 200 messages a catch-up reads at most, about two months of the
/// team's channel; it only bounds a runaway one.
const MAX_PAGES: usize = 25;
const PAGE_SIZE: &str = "200";
/// Slack's error for a channel the bot was not invited to.
const NOT_IN_CHANNEL: &str = "not_in_channel";

/// One review request, as the workflow posted it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub channel: String,
    pub ts: String,
    /// Slack IDs.
    pub requester: String,
    pub reviewer: String,
    /// `highest`, `high`, `medium` or `low`; empty when the message had none.
    pub urgency: String,
    pub pulls: Vec<String>,
    /// What the requester wrote, the PR links left out.
    pub comment: String,
    pub approved_by: Option<String>,
    /// Seconds since the epoch.
    pub approved_at: Option<i64>,
    pub permalink: Option<String>,
    /// When the user put it aside without approving, in seconds since the
    /// epoch. Only the app knows: Slack's message has no way to decline.
    pub dismissed_at: Option<i64>,
}

impl Request {
    /// When it was asked, in seconds since the epoch.
    pub fn asked_at(&self) -> i64 {
        seconds(&self.ts)
    }
}

/// Every stored request, newest first, with the names of the people in them.
#[derive(Debug, Default)]
pub struct Reviews {
    pub requests: Vec<Request>,
    pub names: HashMap<String, String>,
}

impl Reviews {
    /// The name of Slack user `id`, or the ID while it isn't known.
    pub fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.names.get(id).map_or(id, String::as_str)
    }

    /// Requests `me` sent that nobody approved yet.
    pub fn sent_pending(&self, me: &str) -> impl Iterator<Item = &Request> {
        self.requests
            .iter()
            .filter(move |request| request.requester == me && request.approved_by.is_none())
    }

    /// Requests waiting on `me`, but the ones `me` dismissed.
    pub fn waiting_on(&self, me: &str) -> impl Iterator<Item = &Request> {
        self.requests.iter().filter(move |request| {
            request.reviewer == me
                && request.approved_by.is_none()
                && request.dismissed_at.is_none()
        })
    }

    /// Requests waiting on `me` that `me` dismissed, the latest first.
    pub fn dismissed(&self, me: &str) -> Vec<&Request> {
        let mut dismissed: Vec<_> = self
            .requests
            .iter()
            .filter(|request| {
                request.reviewer == me
                    && request.approved_by.is_none()
                    && request.dismissed_at.is_some()
            })
            .collect();
        dismissed.sort_by_key(|request| std::cmp::Reverse(request.dismissed_at));
        dismissed
    }

    /// The approved requests, the latest approval first.
    pub fn approved(&self) -> Vec<&Request> {
        let mut approved: Vec<_> = self
            .requests
            .iter()
            .filter(|request| request.approved_by.is_some())
            .collect();
        approved.sort_by_key(|request| std::cmp::Reverse(request.approved_at));
        approved
    }
}

/// Reads the request in a workflow message. `None` for any other message.
pub fn parse(message: &Value) -> Option<Request> {
    let text = message["text"].as_str()?;
    let requester = text
        .strip_prefix("<@")?
        .split_once("> ha solicitado una revisi")?
        .0;
    let reviewer = mention_after(text, "*Reviewer:*")?;
    let urgency = text
        .split_once("*Urgencia:*")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix(':'))
        .and_then(|rest| rest.split_once(':'))
        .map(|(sticker, _)| sticker.trim_start_matches("priority-").to_string())
        .unwrap_or_default();
    let approved_by = message["blocks"].as_array().and_then(|blocks| {
        blocks.iter().find_map(|block| {
            block["text"]["text"]
                .as_str()?
                .strip_prefix("<@")?
                .strip_suffix("> clicked *Aprobar*")
                .map(str::to_string)
        })
    });
    let approved_at = approved_by
        .as_ref()
        .and_then(|_| message["edited"]["ts"].as_str())
        .map(seconds);

    Some(Request {
        channel: String::new(),
        ts: message["ts"].as_str()?.to_string(),
        requester: requester.to_string(),
        reviewer,
        urgency,
        pulls: pull_links(text),
        comment: comment(text),
        approved_by,
        approved_at,
        permalink: None,
        dismissed_at: None,
    })
}

/// The ID in the first `<@…>` after `label`.
fn mention_after(text: &str, label: &str) -> Option<String> {
    let rest = text.split_once(label)?.1.trim_start();
    let id = rest.strip_prefix("<@")?.split_once('>')?.0;
    Some(id.to_string())
}

/// The GitHub PR links in Slack's `<url>` and `<url|label>` markup, in
/// order and once each, as `https://github.com/owner/repo/pull/N`.
fn pull_links(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    for link in text
        .split('<')
        .skip(1)
        .filter_map(|part| part.split_once('>'))
    {
        let url = link.0.split('|').next().unwrap_or_default();
        if let Some(pull) = pull_url(url).filter(|pull| !links.contains(pull)) {
            links.push(pull);
        }
    }
    links
}

fn pull_url(url: &str) -> Option<String> {
    let path = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))?;
    let mut parts = path.split('/');
    let (owner, repo, kind) = (parts.next()?, parts.next()?, parts.next()?);
    let number: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (kind == "pull" && !number.is_empty())
        .then(|| format!("https://github.com/{owner}/{repo}/pull/{number}"))
}

/// The requester's own words: the message without its heading, its labels
/// and the lines that only hold a PR link, with links shown as their label.
fn comment(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .skip(1)
        .filter(|line| {
            let line = line.trim();
            !line.starts_with("*Urgencia:*")
                && !line.starts_with("*Reviewer:*")
                && !line.starts_with("*Pull Request:*")
        })
        .filter(|line| {
            let bare = line.trim().trim_start_matches(['-', '•']).trim();
            !(bare.starts_with('<') && bare.ends_with('>') && !pull_links(bare).is_empty())
        })
        .map(|line| unwrap_links(line.trim()))
        .collect();
    lines
        .join("\n")
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `<url|label>` reads `label` and `<url>` reads `url`.
fn unwrap_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('<') {
        out.push_str(before);
        match after.split_once('>') {
            Some((link, tail)) if !link.starts_with('@') => {
                out.push_str(link.rsplit('|').next().unwrap_or(link));
                rest = tail;
            }
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A Slack `ts` (`1798049443.970159`) as whole seconds.
fn seconds(ts: &str) -> i64 {
    ts.split('.')
        .next()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(0)
}

/// Reads what was posted in each channel since the last look, and again
/// the stretch where a request still waits, since its "Aprobar" may have
/// been clicked while the app was closed. Returns the channels the bot
/// isn't a member of, which it cannot read until someone invites it.
pub fn catch_up(
    token: &str,
    channels: &[String],
    me: &str,
    now: i64,
) -> Result<Vec<String>, String> {
    let db = open()?;
    let mut outside = Vec::new();
    for channel in channels {
        let oldest = catch_up_from(&db, channel, now)?;
        let mut newest = None::<String>;
        let mut seen = HashSet::new();
        let mut complete = false;
        let mut cursor = String::new();
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("channel", channel.as_str()),
                ("oldest", oldest.as_str()),
                ("inclusive", "true"),
                ("limit", PAGE_SIZE),
            ];
            if !cursor.is_empty() {
                query.push(("cursor", cursor.as_str()));
            }
            let page = match slack::call(token, "conversations.history", &query) {
                Err(error) if error.ends_with(NOT_IN_CHANNEL) => {
                    outside.push(channel.clone());
                    break;
                }
                page => page?,
            };
            for message in page["messages"].as_array().into_iter().flatten() {
                store(&db, channel, message, me)?;
                let ts = message["ts"].as_str().unwrap_or_default();
                seen.insert(ts.to_string());
                if newest.as_deref().is_none_or(|newest| later(ts, newest)) {
                    newest = Some(ts.to_string());
                }
            }
            cursor = page["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if cursor.is_empty() {
                complete = true;
                break;
            }
        }
        if complete {
            forget_missing(&db, channel, &oldest, &seen)?;
        }
        if let Some(newest) = newest {
            advance(&db, channel, &newest)?;
        }
    }
    fill_details(&db, token)?;
    Ok(outside)
}

/// Forgets the requests still waiting in `channel` from `oldest` on that a
/// full read of that stretch didn't return: they were deleted meanwhile.
fn forget_missing(
    db: &Connection,
    channel: &str,
    oldest: &str,
    seen: &HashSet<String>,
) -> Result<(), String> {
    let waiting: Vec<String> = db
        .prepare("SELECT ts FROM slack_requests WHERE channel = ?1 AND approved_by IS NULL")
        .and_then(|mut statement| {
            statement
                .query_map(params![channel], |row| row.get(0))?
                .collect()
        })
        .map_err(db_error)?;
    for ts in waiting {
        if !later(oldest, &ts) && !seen.contains(&ts) {
            db.execute(
                "DELETE FROM slack_requests WHERE channel = ?1 AND ts = ?2",
                params![channel, ts],
            )
            .map_err(db_error)?;
        }
    }
    Ok(())
}

/// The oldest point to read `channel` from: the oldest request still
/// waiting, or else the last message seen, or else `FIRST_DAYS` ago.
fn catch_up_from(db: &Connection, channel: &str, now: i64) -> Result<String, String> {
    let pending: Option<String> = db
        .query_row(
            "SELECT ts FROM slack_requests WHERE channel = ?1 AND approved_by IS NULL
             ORDER BY CAST(ts AS REAL) LIMIT 1",
            params![channel],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let seen: Option<String> = db
        .query_row(
            "SELECT ts FROM slack_cursors WHERE channel = ?1",
            params![channel],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    Ok(match (pending, seen) {
        (Some(pending), Some(seen)) if later(&seen, &pending) => pending,
        (_, Some(seen)) => seen,
        (Some(pending), None) => pending,
        (None, None) => (now - FIRST_DAYS * 86_400).to_string(),
    })
}

/// One message from the live connection: a new or edited one is read like
/// in a catch-up, and a deleted one forgotten. Says whether anything kept
/// changed.
pub fn apply_event(
    token: &str,
    event: &Value,
    channels: &[String],
    me: &str,
) -> Result<bool, String> {
    let db = open()?;
    let changed = apply(&db, event, channels, me)?;
    if changed {
        fill_details(&db, token)?;
    }
    Ok(changed)
}

fn apply(db: &Connection, event: &Value, channels: &[String], me: &str) -> Result<bool, String> {
    let Some(channel) = event["channel"]
        .as_str()
        .filter(|channel| channels.iter().any(|wanted| wanted == channel))
    else {
        return Ok(false);
    };
    match event["subtype"].as_str() {
        Some("message_changed") => store(db, channel, &event["message"], me),
        Some("message_deleted") => db
            .execute(
                "DELETE FROM slack_requests WHERE channel = ?1 AND ts = ?2",
                params![channel, event["deleted_ts"].as_str()],
            )
            .map(|deleted| deleted > 0)
            .map_err(db_error),
        _ => {
            if let Some(ts) = event["ts"].as_str() {
                advance(db, channel, ts)?;
            }
            store(db, channel, event, me)
        }
    }
}

/// Keeps the request in `message` when it involves `me`. An approval keeps
/// the time it was first seen, so reading the message again doesn't move it.
fn store(db: &Connection, channel: &str, message: &Value, me: &str) -> Result<bool, String> {
    let Some(request) = parse(message) else {
        return Ok(false);
    };
    if request.requester != me && request.reviewer != me {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO slack_requests
             (channel, ts, requester, reviewer, urgency, pulls, comment, approved_by, approved_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(channel, ts) DO UPDATE SET
             requester = excluded.requester, reviewer = excluded.reviewer,
             urgency = excluded.urgency, pulls = excluded.pulls, comment = excluded.comment,
             approved_by = excluded.approved_by,
             approved_at = CASE WHEN excluded.approved_by IS NULL THEN NULL
                                ELSE COALESCE(slack_requests.approved_at, excluded.approved_at) END",
        params![
            channel,
            request.ts,
            request.requester,
            request.reviewer,
            request.urgency,
            request.pulls.join("\n"),
            request.comment,
            request.approved_by,
            request.approved_at
        ],
    )
    .map_err(db_error)?;
    Ok(true)
}

/// Remembers `ts` as the newest message seen in `channel`, unless a newer
/// one already is.
fn advance(db: &Connection, channel: &str, ts: &str) -> Result<(), String> {
    db.execute(
        "INSERT INTO slack_cursors (channel, ts) VALUES (?1, ?2)
         ON CONFLICT(channel) DO UPDATE SET ts = excluded.ts
         WHERE CAST(excluded.ts AS REAL) > CAST(slack_cursors.ts AS REAL)",
        params![channel, ts],
    )
    .map(drop)
    .map_err(db_error)
}

/// Asks Slack for what the rows still lack: each request's link and the
/// names of the people in them.
fn fill_details(db: &Connection, token: &str) -> Result<(), String> {
    let unlinked: Vec<(String, String)> = query(
        db,
        "SELECT channel, ts FROM slack_requests WHERE permalink IS NULL",
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    for (channel, ts) in unlinked {
        let link = slack::call(
            token,
            "chat.getPermalink",
            &[("channel", &channel), ("message_ts", &ts)],
        )?;
        db.execute(
            "UPDATE slack_requests SET permalink = ?3 WHERE channel = ?1 AND ts = ?2",
            params![channel, ts, link["permalink"].as_str()],
        )
        .map_err(db_error)?;
    }

    let unnamed: Vec<String> = query(
        db,
        "SELECT id FROM (SELECT requester AS id FROM slack_requests
                         UNION SELECT reviewer FROM slack_requests
                         UNION SELECT approved_by FROM slack_requests WHERE approved_by IS NOT NULL)
         WHERE id NOT IN (SELECT id FROM slack_users)",
        |row| row.get(0),
    )?;
    for id in unnamed {
        let user = slack::call(token, "users.info", &[("user", &id)])?;
        db.execute(
            "INSERT OR REPLACE INTO slack_users (id, name) VALUES (?1, ?2)",
            params![id, display_name(&user["user"]).unwrap_or(&id)],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// The name Slack shows for a user: the one they chose, or their real one.
fn display_name(user: &Value) -> Option<&str> {
    [
        &user["profile"]["display_name"],
        &user["profile"]["real_name"],
        &user["real_name"],
        &user["name"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|name| !name.trim().is_empty())
}

/// Puts the request aside at `at`, or back among the pending ones with `None`.
pub fn dismiss(channel: &str, ts: &str, at: Option<i64>) -> Result<(), String> {
    set_dismissed(&open()?, channel, ts, at)
}

fn set_dismissed(db: &Connection, channel: &str, ts: &str, at: Option<i64>) -> Result<(), String> {
    db.execute(
        "UPDATE slack_requests SET dismissed_at = ?3 WHERE channel = ?1 AND ts = ?2",
        params![channel, ts, at],
    )
    .map_err(db_error)?;
    Ok(())
}

/// Every stored request, newest first.
pub fn load() -> Result<Reviews, String> {
    read(&open()?)
}

fn read(db: &Connection) -> Result<Reviews, String> {
    let requests = query(
        db,
        "SELECT channel, ts, requester, reviewer, urgency, pulls, comment,
                approved_by, approved_at, permalink, dismissed_at
         FROM slack_requests ORDER BY CAST(ts AS REAL) DESC",
        |row| {
            let pulls: String = row.get(5)?;
            Ok(Request {
                channel: row.get(0)?,
                ts: row.get(1)?,
                requester: row.get(2)?,
                reviewer: row.get(3)?,
                urgency: row.get(4)?,
                pulls: pulls.lines().map(str::to_string).collect(),
                comment: row.get(6)?,
                approved_by: row.get(7)?,
                approved_at: row.get(8)?,
                permalink: row.get(9)?,
                dismissed_at: row.get(10)?,
            })
        },
    )?;
    let names = query(db, "SELECT id, name FROM slack_users", |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?
    .into_iter()
    .collect();
    Ok(Reviews { requests, names })
}

fn query<T>(
    db: &Connection,
    sql: &str,
    map: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    db.prepare(sql)
        .and_then(|mut statement| statement.query_map([], map)?.collect())
        .map_err(db_error)
}

/// Whether Slack timestamp `a` is after `b`.
fn later(a: &str, b: &str) -> bool {
    a.parse::<f64>().unwrap_or(0.) > b.parse::<f64>().unwrap_or(0.)
}

fn open() -> Result<Connection, String> {
    let db = db::open("reviews.sqlite")?;
    // The live connection writes while the windows read.
    db.busy_timeout(Duration::from_secs(5)).map_err(db_error)?;
    migrate(&db)?;
    Ok(db)
}

fn migrate(db: &Connection) -> Result<(), String> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_requests (
             channel TEXT NOT NULL,
             ts TEXT NOT NULL,
             requester TEXT NOT NULL,
             reviewer TEXT NOT NULL,
             urgency TEXT NOT NULL,
             pulls TEXT NOT NULL,
             comment TEXT NOT NULL,
             approved_by TEXT,
             approved_at INTEGER,
             permalink TEXT,
             PRIMARY KEY (channel, ts)
         );
         CREATE TABLE IF NOT EXISTS slack_users (id TEXT PRIMARY KEY, name TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS slack_cursors (channel TEXT PRIMARY KEY, ts TEXT NOT NULL);",
    )
    .map_err(db_error)?;
    let has_dismissed = db
        .prepare("SELECT 1 FROM pragma_table_info('slack_requests') WHERE name = 'dismissed_at'")
        .and_then(|mut statement| statement.exists([]))
        .map_err(db_error)?;
    if !has_dismissed {
        db.execute_batch("ALTER TABLE slack_requests ADD COLUMN dismissed_at INTEGER;")
            .map_err(db_error)?;
    }
    Ok(())
}

fn db_error(error: rusqlite::Error) -> String {
    format!("Error de la base local de reviews de Slack: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    fn v2_pending() -> Value {
        json!({
            "ts": "1798050724.925279",
            "username": "Solicitar Review v2",
            "text": "<@U0A> ha solicitado una revisión\n\n*Urgencia:* :priority-high:\n*Reviewer:* <@U0B>\n\n*Pull Request:*\n- <https://github.com/Toku-IA/demo/pull/369>\nUn fix para revisar\n\n- <http://github.com/Toku-IA/lib/pull/91|github.com/Toku-IA/lib/pull/91>\nMás logs",
            "attachments": [{ "blocks": [{ "type": "actions" }] }],
        })
    }

    fn v3_approved() -> Value {
        json!({
            "ts": "1798049443.970159",
            "username": "Solicitar Review v3",
            "edited": { "ts": "1798050000.000100" },
            "text": "<@U0ME> ha solicitado una revisión\n\n*Urgencia:* :priority-medium:\n*Reviewer:* <@U0B>\n\nmapear bci en <https://example.com|el manager>\n\n*Pull Request:*\n<https://github.com/Toku-IA/scraper/pull/778>",
            "blocks": [
                { "type": "rich_text" },
                { "type": "section", "text": { "type": "mrkdwn", "text": "<@U0B> clicked *Aprobar*" } },
            ],
        })
    }

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db
    }

    #[test]
    fn a_v2_request_reads_its_people_urgency_links_and_words() {
        let request = parse(&v2_pending()).unwrap();

        assert_eq!(
            request,
            Request {
                ts: "1798050724.925279".to_string(),
                requester: "U0A".to_string(),
                reviewer: "U0B".to_string(),
                urgency: "high".to_string(),
                pulls: vec![
                    "https://github.com/Toku-IA/demo/pull/369".to_string(),
                    "https://github.com/Toku-IA/lib/pull/91".to_string(),
                ],
                comment: "Un fix para revisar\nMás logs".to_string(),
                ..Request::default()
            }
        );
    }

    #[test]
    fn a_v3_request_with_its_button_clicked_reads_as_approved_when_edited() {
        let request = parse(&v3_approved()).unwrap();

        assert_eq!(request.comment, "mapear bci en el manager");
        assert_eq!(request.approved_by.as_deref(), Some("U0B"));
        assert_eq!(request.approved_at, Some(1_798_050_000));
    }

    #[test]
    fn a_message_that_is_not_a_request_is_skipped() {
        assert_eq!(parse(&json!({ "ts": "1.0", "text": "hola equipo" })), None);
    }

    #[test]
    fn a_dismissed_request_leaves_the_waiting_list_survives_a_reread_and_can_come_back() {
        let db = db();
        store(&db, "C1", &v2_pending(), "U0B").unwrap();

        set_dismissed(&db, "C1", "1798050724.925279", Some(1_798_060_000)).unwrap();
        store(&db, "C1", &v2_pending(), "U0B").unwrap();
        let dismissed = read(&db).unwrap();
        set_dismissed(&db, "C1", "1798050724.925279", None).unwrap();
        let restored = read(&db).unwrap();

        assert_eq!(dismissed.waiting_on("U0B").count(), 0);
        assert_eq!(dismissed.dismissed("U0B").len(), 1);
        assert_eq!(restored.waiting_on("U0B").count(), 1);
        assert!(restored.dismissed("U0B").is_empty());
    }

    #[test]
    fn migrating_an_older_base_adds_the_dismissed_column_once() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE slack_requests (channel TEXT NOT NULL, ts TEXT NOT NULL,
                 requester TEXT NOT NULL, reviewer TEXT NOT NULL, urgency TEXT NOT NULL,
                 pulls TEXT NOT NULL, comment TEXT NOT NULL, approved_by TEXT,
                 approved_at INTEGER, permalink TEXT, PRIMARY KEY (channel, ts));",
        )
        .unwrap();

        migrate(&db).unwrap();
        migrate(&db).unwrap();

        assert!(read(&db).unwrap().requests.is_empty());
    }

    #[test]
    fn only_requests_involving_me_are_kept_and_an_approval_keeps_its_first_time() {
        let db = db();
        let mut approved_again = v3_approved();
        approved_again["edited"]["ts"] = json!("1798059999.0");

        store(&db, "C1", &v2_pending(), "U0ME").unwrap();
        store(&db, "C1", &v3_approved(), "U0ME").unwrap();
        store(&db, "C1", &approved_again, "U0ME").unwrap();
        let reviews = read(&db).unwrap();

        assert_eq!(reviews.requests.len(), 1);
        assert_eq!(reviews.requests[0].approved_at, Some(1_798_050_000));
    }

    #[test]
    fn pending_requests_split_into_sent_and_waiting_on_me() {
        let reviews = Reviews {
            requests: vec![
                Request {
                    requester: "ME".into(),
                    reviewer: "A".into(),
                    ..Request::default()
                },
                Request {
                    requester: "A".into(),
                    reviewer: "ME".into(),
                    ..Request::default()
                },
                Request {
                    requester: "ME".into(),
                    reviewer: "B".into(),
                    approved_by: Some("B".into()),
                    ..Request::default()
                },
            ],
            names: HashMap::new(),
        };

        assert_eq!(reviews.sent_pending("ME").count(), 1);
        assert_eq!(reviews.waiting_on("ME").count(), 1);
        assert_eq!(reviews.approved().len(), 1);
    }

    #[test]
    fn a_catch_up_starts_at_the_oldest_waiting_request_or_the_last_message_seen() {
        let db = db();
        let now = 1_800_000_000;

        let first = catch_up_from(&db, "C1", now).unwrap();
        advance(&db, "C1", "1798050800.0").unwrap();
        advance(&db, "C1", "1798050700.0").unwrap();
        let seen = catch_up_from(&db, "C1", now).unwrap();
        store(&db, "C1", &json!({ "ts": "1798040000.0", "text": "<@ME> ha solicitado una revisión\n*Reviewer:* <@A>" }), "ME").unwrap();
        let pending = catch_up_from(&db, "C1", now).unwrap();

        assert_eq!(first, (now - 7 * 86_400).to_string());
        assert_eq!(seen, "1798050800.0");
        assert_eq!(pending, "1798040000.0");
    }

    #[test]
    fn live_events_add_approve_and_forget_requests_of_the_watched_channels() {
        let db = db();
        let channels = vec!["C1".to_string()];
        let mut pending = v3_approved();
        pending["blocks"] = json!([]);
        let mut posted = pending.clone();
        posted["channel"] = json!("C1");
        let edited =
            json!({ "channel": "C1", "subtype": "message_changed", "message": v3_approved() });
        let elsewhere =
            json!({ "channel": "C9", "subtype": "message_changed", "message": v3_approved() });
        let deleted = json!({ "channel": "C1", "subtype": "message_deleted", "deleted_ts": "1798049443.970159" });

        apply(&db, &posted, &channels, "U0ME").unwrap();
        let waiting = read(&db).unwrap().waiting_on("U0B").count();
        apply(&db, &edited, &channels, "U0ME").unwrap();
        let ignored = apply(&db, &elsewhere, &channels, "U0ME").unwrap();
        let approved = read(&db).unwrap().approved().len();
        apply(&db, &deleted, &channels, "U0ME").unwrap();

        assert_eq!((waiting, approved, ignored), (1, 1, false));
        assert!(read(&db).unwrap().requests.is_empty());
    }

    #[test]
    fn a_full_read_forgets_the_waiting_requests_it_no_longer_finds() {
        let db = db();
        let request = |ts: &str| json!({ "ts": ts, "text": "<@ME> ha solicitado una revisión\n*Reviewer:* <@A>" });
        store(&db, "C1", &request("100.0"), "ME").unwrap();
        store(&db, "C1", &request("200.0"), "ME").unwrap();
        store(&db, "C1", &request("300.0"), "ME").unwrap();

        forget_missing(&db, "C1", "200.0", &HashSet::from(["300.0".to_string()])).unwrap();
        let left: Vec<_> = read(&db)
            .unwrap()
            .requests
            .into_iter()
            .map(|request| request.ts)
            .collect();

        assert_eq!(left, ["300.0", "100.0"]);
    }
}
