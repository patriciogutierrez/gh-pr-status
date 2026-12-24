//! A PR's changes, file by file, read through `gh` with the user's own
//! session: what the diff window shows. Everything here blocks and runs on
//! the background executor.

use serde_json::Value;

use crate::github::gh;

/// One line of a file's patch, with its numbers in the old and new file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// A hunk's `@@ -a,b +c,d @@` heading, with what follows it.
    Hunk(String),
    Context {
        old: u32,
        new: u32,
        text: String,
    },
    Added {
        new: u32,
        text: String,
    },
    Removed {
        old: u32,
        text: String,
    },
}

/// One changed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    /// The path it had, when it was renamed.
    pub previous: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    /// `None` when GitHub sends no patch, as for a binary or huge file.
    pub lines: Option<Vec<Line>>,
}

/// A PR and its changed files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub url: String,
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub base: String,
    pub head: String,
    pub files: Vec<File>,
}

/// Reads the PR at `url`, a `https://github.com/owner/name/pull/N` link.
pub fn load(url: &str) -> Result<Pull, String> {
    let (repo, number) = parse_url(url).ok_or_else(|| format!("No es un link de PR: {url}"))?;
    let view = gh(&[
        "pr".to_string(),
        "view".to_string(),
        url.to_string(),
        "--json".to_string(),
        "title,author,baseRefName,headRefName".to_string(),
    ])?;
    let view: Value = serde_json::from_slice(&view)
        .map_err(|_| "gh respondió algo que no es JSON".to_string())?;
    let pages = gh(&[
        "api".to_string(),
        "--paginate".to_string(),
        format!("repos/{repo}/pulls/{number}/files?per_page=100"),
    ])?;
    Ok(Pull {
        url: url.to_string(),
        repo,
        number,
        title: view["title"].as_str().unwrap_or_default().to_string(),
        author: view["author"]["login"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        base: view["baseRefName"].as_str().unwrap_or_default().to_string(),
        head: view["headRefName"].as_str().unwrap_or_default().to_string(),
        files: parse_files(&pages)?,
    })
}

/// Approves the PR on GitHub as the user.
pub fn approve(url: &str) -> Result<(), String> {
    gh(&[
        "pr".to_string(),
        "review".to_string(),
        url.to_string(),
        "--approve".to_string(),
    ])
    .map(drop)
}

/// The `owner/name` and number in a PR's link.
fn parse_url(url: &str) -> Option<(String, u64)> {
    let path = url.strip_prefix("https://github.com/")?;
    let mut parts = path.split('/');
    let (owner, name, kind, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    (kind == "pull").then_some(())?;
    Some((format!("{owner}/{name}"), number.parse().ok()?))
}

/// The files of every page `gh api --paginate` printed, one JSON array per
/// page back to back.
fn parse_files(pages: &[u8]) -> Result<Vec<File>, String> {
    let mut files = Vec::new();
    for page in serde_json::Deserializer::from_slice(pages).into_iter::<Value>() {
        let page = page.map_err(|_| "GitHub respondió algo que no es JSON".to_string())?;
        for file in page.as_array().into_iter().flatten() {
            files.push(File {
                path: file["filename"].as_str().unwrap_or_default().to_string(),
                previous: file["previous_filename"].as_str().map(str::to_string),
                additions: file["additions"].as_u64().unwrap_or(0),
                deletions: file["deletions"].as_u64().unwrap_or(0),
                lines: file["patch"].as_str().map(parse_patch),
            });
        }
    }
    Ok(files)
}

/// The lines of a unified diff's hunks, numbered from each hunk's heading.
fn parse_patch(patch: &str) -> Vec<Line> {
    let (mut old, mut new) = (0u32, 0u32);
    let mut lines = Vec::new();
    for raw in patch.lines() {
        if let Some(heading) = raw.strip_prefix("@@") {
            (old, new) = hunk_starts(heading).unwrap_or((old, new));
            lines.push(Line::Hunk(raw.to_string()));
        } else if let Some(text) = raw.strip_prefix('+') {
            lines.push(Line::Added {
                new,
                text: text.to_string(),
            });
            new += 1;
        } else if let Some(text) = raw.strip_prefix('-') {
            lines.push(Line::Removed {
                old,
                text: text.to_string(),
            });
            old += 1;
        } else if raw.starts_with('\\') {
            // "\ No newline at end of file" is about the line before.
        } else {
            lines.push(Line::Context {
                old,
                new,
                text: raw.strip_prefix(' ').unwrap_or(raw).to_string(),
            });
            old += 1;
            new += 1;
        }
    }
    lines
}

/// Where a hunk starts in the old and new file, from ` -a,b +c,d @@`.
fn hunk_starts(heading: &str) -> Option<(u32, u32)> {
    let mut ranges = heading.split_whitespace();
    let start = |range: &str, sign: char| {
        range
            .strip_prefix(sign)?
            .split(',')
            .next()?
            .parse::<u32>()
            .ok()
    };
    let old = start(ranges.next()?, '-')?;
    let new = start(ranges.next()?, '+')?;
    Some((old, new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_reads_as_numbered_lines() {
        let patch = "@@ -10,3 +10,4 @@ fn main() {\n context\n-old\n+new\n+more\n\\ No newline at end of file";

        let lines = parse_patch(patch);

        assert_eq!(
            lines,
            [
                Line::Hunk("@@ -10,3 +10,4 @@ fn main() {".to_string()),
                Line::Context {
                    old: 10,
                    new: 10,
                    text: "context".to_string()
                },
                Line::Removed {
                    old: 11,
                    text: "old".to_string()
                },
                Line::Added {
                    new: 11,
                    text: "new".to_string()
                },
                Line::Added {
                    new: 12,
                    text: "more".to_string()
                },
            ]
        );
    }

    #[test]
    fn every_page_of_files_is_read_and_a_binary_file_has_no_lines() {
        let pages = br#"[{"filename":"a.rs","additions":1,"deletions":0,"patch":"@@ -0,0 +1 @@\n+x"}][{"filename":"logo.png","previous_filename":"old.png","additions":0,"deletions":0}]"#;

        let files = parse_files(pages).unwrap();

        assert_eq!(files.len(), 2);
        assert_eq!(files[0].lines.as_ref().map(Vec::len), Some(2));
        assert_eq!(files[1].lines, None);
        assert_eq!(files[1].previous.as_deref(), Some("old.png"));
    }

    #[test]
    fn a_pull_link_reads_as_its_repo_and_number() {
        assert_eq!(
            parse_url("https://github.com/Toku-IA/demo/pull/7"),
            Some(("Toku-IA/demo".to_string(), 7))
        );
        assert_eq!(parse_url("https://github.com/Toku-IA/demo/issues/7"), None);
    }
}
