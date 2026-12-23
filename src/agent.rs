//! Each group's agent: a Claude Code session in the app's terminal panel,
//! working from a folder of its own with every repo of `~/code` readable.
//!
//! The agent plans in its folder and makes the changes in git worktrees whose
//! branch it tags with the group (see `worktree`); the PRs opened from tagged
//! branches join the group on their own. Subgroups share their group's agent:
//! the app lists their numbers in `subgrupos.md`, so the agent tags each branch
//! with the subgroup it is for. A group can run more agents side by side,
//! each in a tab of its own and a new conversation, all in the same folder.
//! Everything here blocks and runs on the background executor.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::folders::{self, Folder};
use crate::github::PullRequest;
use crate::settings;
use crate::tool;
use crate::worktree::GROUP_KEY;

/// Where new worktrees go, as the agent's shell writes it.
const WORKSPACES: &str = "~/orca/workspaces";
/// Where the repos are cloned when `GH_PR_STATUS_CODE_DIR` doesn't say.
const CODE_DIR: &str = "code";
/// Where the groups' folders go, under the home folder.
const GROUPS_DIR: &str = "orca/groups";
/// The file in the group's folder that lists its subgroups' tags.
const SUBGROUPS_FILE: &str = "subgrupos.md";
/// What `CLAUDE.md` says about subgroups; added to the folders made before them.
const SUBGROUPS_SECTION: &str = "
## Subgrupos

El grupo se puede dividir en subgrupos, listados en `subgrupos.md` (lo mantiene gh-pr-status). \
Antes de crear un worktree, léelo y marca la rama con el número del subgrupo al que pertenece el \
trabajo; si ninguno calza, usa el del grupo. Así cada PR aparece en su subgrupo.
";

/// How an agent asks for a review: through the app's form, so the app
/// knows it was asked.
pub const REVIEW_HOW_TO: &str = "Pedir review de un PR: `open 'prmanager://solicitar-review?pr=<url>\
&reviewer=<nombre o login de GitHub>&urgencia=<highest|high|medium|low>&comentario=<texto>'`, cada \
valor con percent-encoding; `reviewer`, `canal`, `urgencia` y `comentario` son opcionales. La app \
abre el formulario lleno y el usuario lo envía. Nunca pidas la review por otro lado (Slack, webhook): \
así la app registra que se pidió.";
/// What `CLAUDE.md` says about asking for reviews; added to the folders made
/// before it.
const REVIEW_HEADING: &str = "## Pedir review";

/// Where a group's agent runs and what starts it.
pub struct Launch {
    pub dir: PathBuf,
    pub command: String,
}

/// Which Claude Code conversation an agent starts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conversation {
    /// The folder's last one, or a new one when it has none.
    Latest,
    /// A new one.
    New,
    /// The one with this ID, made with it if it doesn't exist yet.
    Id(String),
}

/// A group agent's launch, and the ID of the conversation it runs, which
/// starts it again in the same one.
pub struct AgentLaunch {
    pub launch: Launch,
    pub conversation: String,
}

/// A group's agent: Claude Code in the group's folder, made the first
/// time, reading every repo, in the conversation `conversation` picks. With
/// `remote` it turns on Remote Control under that name, so the session can
/// be followed from the phone. `folder` is a top-level group and
/// `subgroups` its subgroups.
pub fn agent_launch(
    folder: &Folder,
    subgroups: &[Folder],
    conversation: Conversation,
    remote: Option<&str>,
) -> Result<AgentLaunch, String> {
    let dir = agent_dir(folder)?;
    write_subgroups_file(&dir, folder, subgroups)?;
    let kept = conversations(&dir)?;
    let (id, resumes) = match conversation {
        Conversation::Latest => match kept.first() {
            Some(latest) => (latest.clone(), true),
            None => (new_conversation_id()?, false),
        },
        Conversation::New => (new_conversation_id()?, false),
        Conversation::Id(id) => {
            let resumes = kept.contains(&id);
            (id, resumes)
        }
    };
    Ok(AgentLaunch {
        launch: Launch {
            dir,
            command: agent_command(&code_dir()?, &id, resumes, remote),
        },
        conversation: id,
    })
}

/// `--resume` goes back into a conversation Claude Code kept; `--session-id`
/// starts a new one under that ID.
fn agent_command(code: &str, id: &str, resumes: bool, remote: Option<&str>) -> String {
    let flag = if resumes { "--resume" } else { "--session-id" };
    let mut command = format!("claude --add-dir {} {flag} {}", quote(code), quote(id));
    if let Some(name) = remote {
        command.push_str(&format!(" --remote-control {}", quote(name)));
    }
    command
}

/// A random version 4 UUID, the shape Claude Code takes for a session ID.
fn new_conversation_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut random| std::io::Read::read_exact(&mut random, &mut bytes))
        .map_err(|error| format!("No se pudo generar el ID de la conversación: {error}"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// Whether Claude Code kept a conversation from `dir`.
pub fn has_conversation(dir: &Path) -> Result<bool, String> {
    Ok(!conversations(dir)?.is_empty())
}

/// The IDs of the conversations Claude Code kept from `dir`, the latest
/// first. They are files named after the ID, in a folder named after the
/// path with every other character a dash.
fn conversations(dir: &Path) -> Result<Vec<String>, String> {
    let name: String = dir
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let entries = match std::fs::read_dir(home()?.join(".claude/projects").join(name)) {
        Ok(entries) => entries,
        Err(_) => return Ok(Vec::new()),
    };
    let mut kept: Vec<(std::time::SystemTime, String)> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
        .filter_map(|entry| {
            let modified = entry.metadata().and_then(|meta| meta.modified()).ok()?;
            let id = entry.path().file_stem()?.to_string_lossy().into_owned();
            Some((modified, id))
        })
        .collect();
    kept.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(kept.into_iter().map(|(_, id)| id).collect())
}

/// What the agent's terminal shows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Claude Code's input line, ready for a request.
    Prompt,
    /// Claude Code asking whether to trust the folder.
    Trust,
    Other,
}

/// What the agent's screen shows, from its lines.
pub fn screen_of<'a>(lines: impl Iterator<Item = &'a str>) -> Screen {
    let mut prompt = false;
    for line in lines {
        if line.contains("safety check") {
            return Screen::Trust;
        }
        if line.trim_start().starts_with('❯') {
            prompt = true;
        }
    }
    if prompt {
        Screen::Prompt
    } else {
        Screen::Other
    }
}

/// What the agent is asked when a PR's next action is handed to it.
pub fn task_prompt(pull: &PullRequest, task: &str, folder: &Folder, code: &str) -> String {
    let mut prompt = format!(
        "{task} en el PR #{} de {} ({}), rama `{}` sobre `{}`.",
        pull.number, pull.repo, pull.url, pull.head, pull.base
    );
    for (index, thread) in pull.threads.iter().enumerate() {
        let at = match thread.line {
            Some(line) => format!("{}:{line}", thread.path),
            None => thread.path.clone(),
        };
        prompt.push_str(&format!(
            " Hilo de review {} (@{} en {at}): {} ({}).",
            index + 1,
            thread.author,
            thread.body,
            thread.url
        ));
    }
    for check in &pull.failing_checks {
        prompt.push_str(&format!(" Check fallido `{}`", check.name));
        if let Some(reason) = &check.reason {
            prompt.push_str(&format!(": {reason}"));
        }
        if let Some(url) = &check.url {
            prompt.push_str(&format!(" (logs: {url})"));
        }
        prompt.push('.');
    }
    let repo = format!("{code}/{}", pull.repo_name());
    prompt.push_str(&format!(
        " Trabaja en el worktree que tenga esa rama (`git -C {repo} worktree list`). Si no hay \
ninguno, créalo con `git -C {repo} fetch origin {head} && git -C {repo} worktree add \
{WORKSPACES}/{name}/{dir} {head}` y márcalo con el grupo: `git -C {repo} config \
branch.{head}.{GROUP_KEY} {id}`. Al terminar, haz push y avísame.",
        head = pull.head,
        name = pull.repo_name(),
        dir = pull.head.replace('/', "-"),
        id = folder.id,
    ));
    prompt
}

/// Rewrites the group's `subgrupos.md`, if its agent was ever opened.
pub fn sync_subgroups(folder: &Folder, subgroups: &[Folder]) -> Result<(), String> {
    match folders::agent_dir(folder.id)? {
        Some(dir) if Path::new(&dir).exists() => {
            write_subgroups_file(Path::new(&dir), folder, subgroups)
        }
        _ => Ok(()),
    }
}

/// The group's folder, made the first time: a git repo, as Orca wants to
/// open it, holding the `CLAUDE.md` the agent starts from.
fn agent_dir(folder: &Folder) -> Result<PathBuf, String> {
    if let Some(dir) = folders::agent_dir(folder.id)? {
        let dir = PathBuf::from(dir);
        if dir.join(".git").exists() {
            return Ok(dir);
        }
    }

    let groups = home()?.join(GROUPS_DIR);
    let mut dir = groups.join(slug(&folder.name));
    if dir.exists() {
        dir = groups.join(format!("{}-{}", slug(&folder.name), folder.id));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("No se pudo crear {}: {error}", dir.display()))?;
    std::fs::write(dir.join("CLAUDE.md"), claude_md(folder, &code_dir()?))
        .map_err(|error| format!("No se pudo escribir el CLAUDE.md del grupo: {error}"))?;
    git(&dir, &["init", "-q", "-b", "main"])?;
    git(&dir, &["add", "CLAUDE.md"])?;
    git(
        &dir,
        &["commit", "-q", "-m", &format!("Grupo {}", folder.name)],
    )?;

    folders::save_agent_dir(folder.id, &dir.to_string_lossy())?;
    Ok(dir)
}

/// Writes `subgrupos.md`, and tells a `CLAUDE.md` from before subgroups or
/// from before review links about them.
fn write_subgroups_file(dir: &Path, folder: &Folder, subgroups: &[Folder]) -> Result<(), String> {
    let error =
        |error: std::io::Error| format!("No se pudo actualizar la carpeta del grupo: {error}");
    std::fs::write(dir.join(SUBGROUPS_FILE), subgroups_md(folder, subgroups)).map_err(error)?;

    let claude = dir.join("CLAUDE.md");
    let text = std::fs::read_to_string(&claude).unwrap_or_default();
    let mut updated = without_orca(&text, &code_dir()?, folder.id);
    if !updated.contains(SUBGROUPS_FILE) {
        updated = format!("{}\n{SUBGROUPS_SECTION}", updated.trim_end());
    }
    if !updated.contains("solicitar-review") {
        updated = format!(
            "{}\n\n{REVIEW_HEADING}\n\n{REVIEW_HOW_TO}\n",
            updated.trim_end()
        );
    }
    if updated != text {
        std::fs::write(&claude, updated).map_err(error)?;
    }
    Ok(())
}

/// A `CLAUDE.md` from when worktrees were made with Orca, told to make them
/// with git instead; any other text comes back as it was.
fn without_orca(text: &str, code: &str, id: i64) -> String {
    let mut text = text
        .replace(
            "El código se cambia en worktrees de Orca,",
            "El código se cambia en worktrees,",
        )
        .replace(
            "usa en `--comment` la marca del subgrupo al que pertenece el trabajo; si ninguno calza, usa la del grupo.",
            "marca la rama con el número del subgrupo al que pertenece el trabajo; si ninguno calza, usa el del grupo.",
        );
    let start = text.find(HOW_TO_HEADING);
    let end = text.find(WORKTREES_HEADING);
    if let (Some(start), Some(end)) = (start, end)
        && start < end
        && text[start..end].contains("orca worktree create")
    {
        text.replace_range(start..end, &how_to(code, id));
    }
    text
}

fn subgroups_md(folder: &Folder, subgroups: &[Folder]) -> String {
    let line = |name: &str, id: i64| format!("- {name}: `{id}`\n");
    let mut text = format!(
        "# Subgrupos de \"{}\"

Lo mantiene gh-pr-status; no lo edites. Al crear un worktree, marca su rama con el número del \
subgrupo al que pertenece el trabajo (`git config branch.<rama>.{GROUP_KEY} <número>`), y sus PRs \
aparecerán en ese subgrupo.

",
        folder.name
    );
    text.push_str(&line(
        &format!("{} (el grupo completo)", folder.name),
        folder.id,
    ));
    if subgroups.is_empty() {
        text.push_str("\nTodavía no hay subgrupos. El usuario los crea en gh-pr-status.\n");
    }
    for subgroup in subgroups {
        text.push_str(&line(&subgroup.name, subgroup.id));
    }
    text
}

const HOW_TO_HEADING: &str = "## Cómo trabajar en un repo";
const WORKTREES_HEADING: &str = "## Worktrees";

/// The `CLAUDE.md` section on making a worktree, up to the list of them.
fn how_to(code: &str, id: i64) -> String {
    format!(
        "{HOW_TO_HEADING}

1. Crea el worktree en `{WORKSPACES}/<repo>/<nombre-corto>`, con una rama según la convención de \
Toku (`feat/`, `fix/`, `chore/`…) sobre la rama principal del repo:

   ```
   git -C {code}/<repo> fetch origin
   git -C {code}/<repo> worktree add -b feat/<nombre-corto> {WORKSPACES}/<repo>/<nombre-corto> origin/<master o main>
   ```

2. Marca la rama con el grupo (o con su subgrupo, ver \"Subgrupos\"), para que sus PRs aparezcan \
solos en gh-pr-status:

   ```
   git -C {code}/<repo> config branch.feat/<nombre-corto>.{GROUP_KEY} {id}
   ```

3. Anota el repo, la rama y el path en la sección \"Worktrees\".

"
    )
}

fn claude_md(folder: &Folder, code: &str) -> String {
    format!(
        "# Grupo: {name}

Espacio de trabajo del grupo \"{name}\" de gh-pr-status. Aquí se conversa qué hay que hacer y en \
qué repos. El código se cambia en worktrees, nunca en esta carpeta ni directo en `{code}`.

## Objetivo

Sin definir. Al empezar, pregúntale al usuario qué quiere lograr y anótalo aquí.

## Repos

Todos los repos de Toku están clonados en `{code}/<repo>`, y los puedes leer. Úsalos para \
investigar y decidir qué repos hay que tocar.

{how_to}## Worktrees

Ninguno todavía.
{SUBGROUPS_SECTION}
{REVIEW_HEADING}

{REVIEW_HOW_TO}
",
        name = folder.name,
        how_to = how_to(code, folder.id),
    )
}

/// A folder name for the group: lowercase ASCII words joined by dashes.
fn slug(name: &str) -> String {
    let plain: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            c if c.is_ascii_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    let slug = plain.split_whitespace().collect::<Vec<_>>().join("-");
    if slug.is_empty() {
        "grupo".to_string()
    } else {
        slug
    }
}

/// Wraps `text` in single quotes for the shell.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub fn code_dir() -> Result<String, String> {
    match settings::get(settings::CODE_DIR) {
        Some(dir) => Ok(dir),
        None => Ok(home()?.join(CODE_DIR).to_string_lossy().to_string()),
    }
}

fn home() -> Result<PathBuf, String> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "No se encontró HOME".to_string())
}

fn git(dir: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new(tool::path("git"))
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|error| format!("No se pudo ejecutar git: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("git terminó con error: {}", stderr.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::github::{Checks, Mergeable, Review};

    fn pull(repo: &str, head: &str) -> PullRequest {
        PullRequest {
            number: 12,
            title: "Reintentar el login".to_string(),
            url: format!("https://github.com/{repo}/pull/12"),
            repo: repo.to_string(),
            author: String::new(),
            base: "master".to_string(),
            head: head.to_string(),
            draft: false,
            checks: Checks::Passing,
            failing_checks: Vec::new(),
            review: Review::Missing,
            approvers: Vec::new(),
            requested_reviewers: Vec::new(),
            requested_teams: Vec::new(),
            mergeable: Mergeable::Clean,
            comments: 0,
            threads: Vec::new(),
            updated_at: 0,
            pipeline: None,
        }
    }

    #[test]
    fn the_subgroups_file_lists_the_group_and_each_subgroup_tag() {
        let group = Folder {
            id: 4,
            name: "Activaciones".to_string(),
            parent: None,
        };
        let front = Folder {
            id: 7,
            name: "Front".to_string(),
            parent: Some(4),
        };

        let text = subgroups_md(&group, &[front]);

        assert!(text.contains("- Activaciones (el grupo completo): `4`"));
        assert!(text.contains("- Front: `7`"));
    }

    #[test]
    fn an_old_claude_md_learns_about_subgroups_once() {
        let dir =
            std::env::temp_dir().join(format!("gh-pr-status-subgroups-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "# Grupo: Activaciones\n").unwrap();
        let group = Folder {
            id: 4,
            name: "Activaciones".to_string(),
            parent: None,
        };

        write_subgroups_file(&dir, &group, &[]).unwrap();
        write_subgroups_file(&dir, &group, &[]).unwrap();
        let claude = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(claude.matches("## Subgrupos").count(), 1);
        assert_eq!(claude.matches(REVIEW_HEADING).count(), 1);
        assert!(claude.starts_with("# Grupo: Activaciones"));
    }

    #[test]
    fn the_task_prompt_names_the_pull_request_its_checks_and_the_worktree_tag() {
        let mut pull = pull("Toku-IA/databases", "feat/pagos");
        pull.failing_checks = vec![crate::github::FailedCheck {
            name: "pytest".to_string(),
            reason: Some("3 failed".to_string()),
            url: Some("https://ci/1".to_string()),
        }];
        let group = Folder {
            id: 4,
            name: "Pagos".to_string(),
            parent: None,
        };

        let prompt = task_prompt(&pull, "Arreglar CI: pytest", &group, "/code");

        assert!(prompt.starts_with("Arreglar CI: pytest en el PR #12 de Toku-IA/databases"));
        assert!(prompt.contains("Check fallido `pytest`: 3 failed (logs: https://ci/1)."));
        assert!(prompt.contains(
            "git -C /code/databases worktree add ~/orca/workspaces/databases/feat-pagos feat/pagos"
        ));
        assert!(prompt.contains("config branch.feat/pagos.prmanagergroup 4"));
    }

    #[test]
    fn an_orca_claude_md_learns_to_make_worktrees_with_git() {
        let old = "# Grupo: Pagos\n\nEl código se cambia en worktrees de Orca, nunca aquí.\n\n\
## Cómo trabajar en un repo\n\n1. orca worktree create --repo x\n\n## Worktrees\n\n- databases\n";

        let new = without_orca(old, "/code", 4);
        let again = without_orca(&new, "/code", 4);

        assert!(!new.contains("orca worktree create"));
        assert!(new.contains("El código se cambia en worktrees, nunca aquí."));
        assert!(new.contains("config branch.feat/<nombre-corto>.prmanagergroup 4"));
        assert!(new.ends_with("## Worktrees\n\n- databases\n"));
        assert_eq!(again, new);
    }

    #[test]
    fn the_trust_question_is_told_apart_from_the_prompt() {
        let trust = [
            "Quick safety check: Is this a project you trust?",
            " ❯ No, exit",
        ];
        let ready = ["──────", "❯ ", "? for shortcuts"];
        let shell = ["➜  grupo claude --add-dir '/code'"];

        assert_eq!(screen_of(trust.into_iter()), Screen::Trust);
        assert_eq!(screen_of(ready.into_iter()), Screen::Prompt);
        assert_eq!(screen_of(shell.into_iter()), Screen::Other);
    }

    #[test]
    fn a_group_name_becomes_a_plain_folder_name() {
        assert_eq!(
            slug("Mejoras Santander: reintentos"),
            "mejoras-santander-reintentos"
        );
        assert_eq!(slug("Conciliación BCI"), "conciliacion-bci");
        assert_eq!(slug("¿?"), "grupo");
    }

    #[test]
    fn a_kept_conversation_resumes_and_a_new_one_starts_under_its_id() {
        let local = agent_command("/code", "abc", true, None);
        let remote = agent_command("/code", "def", false, Some("Pagos · Agente 2"));

        assert_eq!(local, "claude --add-dir '/code' --resume 'abc'");
        assert_eq!(
            remote,
            "claude --add-dir '/code' --session-id 'def' --remote-control 'Pagos · Agente 2'"
        );
    }

    #[test]
    fn a_new_conversation_id_is_a_version_4_uuid() {
        let id = new_conversation_id().unwrap();

        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!("89ab".contains(&id[19..20]));
    }

    #[test]
    fn a_path_with_a_quote_survives_the_shell() {
        assert_eq!(quote("/Users/o'neil/code"), r"'/Users/o'\''neil/code'");
    }
}
