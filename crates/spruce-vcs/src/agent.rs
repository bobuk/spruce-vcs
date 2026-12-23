use crate::agents::{self, Hook, Step};
use crate::native::{self, Live, Placed};
use serde_json::{Value, json};
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::journal::is_system_text;
use spruce_vcs_core::journal::{self, Rec, record_step, sanitize_session};
use spruce_vcs_core::journal_spool::{self, StepId, StepOutcome};
use spruce_vcs_core::journal_store::{self, Presence};
use spruce_vcs_core::ops::autopull::{Pulled, publish_turn};
use spruce_vcs_core::ops::{branch, work};
use spruce_vcs_core::output::Out;
use spruce_vcs_core::redact::Redactor;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::util::{now, one_line};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const AGENT: &str = "claude-code";

/// Tools that never change files: no working-tree snapshot after them.
const READ_ONLY_TOOLS: &[&str] = &[
    "Read",
    "Grep",
    "Glob",
    "LS",
    "WebFetch",
    "WebSearch",
    "TodoWrite",
    "TodoRead",
    "NotebookRead",
    "ToolSearch",
    "AskUserQuestion",
    "ListMcpResourcesTool",
    "ReadMcpResourceTool",
    "ExitPlanMode",
    "EnterPlanMode",
];

/// Claude Code, described as the other agents are. It is not one of [`agents::ADAPTERS`]: its steps are recorded and its
/// transcript is read by this module.
pub(crate) const CLAUDE: agents::Adapter = agents::Adapter {
    name: "claude",
    agent: AGENT,
    title: "Claude Code",
    events: &[
        ("SessionStart", None, 30),
        ("UserPromptSubmit", None, 60),
        ("PostToolUse", Some("*"), 30),
        ("SubagentStop", None, 30),
        ("PreCompact", None, 30),
        ("Stop", None, 120),
        ("SessionEnd", None, 120),
    ],
    layout: agents::Layout::Nested,
    extra: &[],
    config_dir: claude_config_dir,
    file: "settings.json",
    parse: claude_hook,
    response: |_| None,
    identities: false,
    history: false,
    note: "",
};

/// The settings of a project only its user has (`--local`).
pub(crate) const CLAUDE_LOCAL: &str = "settings.local.json";

pub(crate) const SKILL: &str = r#"---
name: spruce
description: Version control in this repository goes through spruce (branch = task, checkpoints without messages, squash-merge to main by a person, or by you where the project allows it). Use it instead of git for commits, branches, pushes and merges.
---

# spruce workflow

This repository uses `spruce`, an Oak-style workflow on top of git. Every step you take is recorded
automatically into the git journal by hooks — you do not need to do anything for that.

- One branch = one task. If you are not on a branch, hooks start one named after the prompt as soon as you change
  a file; `spruce start "<summary>"` does it explicitly. Questions that change nothing need no branch.
- Parallel tasks get their own worktree: `spruce start --worktree "<summary>"` (build caches are cloned in, so
  builds stay warm; dependencies are set up per language: uv sync, node_modules, bundle install, target/);
  `spruce worktree` lists them, `spruce worktree prune` removes merged ones, `spruce worktree prepare` redoes setup.
- To check committed work without your uncommitted changes, or a new test against the base:
  `spruce run [--rev main] [--take HEAD:path/to/test] -- <command>` runs it in a throwaway worktree that goes away.
- A worktree may be sparse (only some directories on disk; `spruce status` shows them): files outside it are still
  part of the branch. Need another directory? `spruce sparse add <dir>`; new worktrees inherit the paths
  (`--path <dir>` sets them, `--full` checks out everything).
- Lock files (package-lock.json, uv.lock, Cargo.lock, go.sum, …) merge through spruce's merge driver, which
  regenerates them: do not hand-edit conflict markers in a lock file, regenerate it with its tool.
- `spruce commit` checkpoints everything; there is no staging area and no commit message.
- `spruce desc "<what and why>"` sets the branch description; it becomes the commit message on main.
- `spruce push` publishes; `spruce pull` merges main into the branch (never rebase). A conflicting pull commits
  the files with conflict markers and records them: keep working, but remove the markers and run
  `spruce resolve` (or just `spruce commit`) before `spruce finish`; `spruce status` lists what is left.
- `spruce status` lists `overlaps`: other open branches changing the same files (`conflict: true` = they clash).
- When `spruce pull` leaves conflicts, `spruce conflict explain` shows each one with the declaration it is in and,
  for both sides, the task, its description and the prompt that produced the lines: settle it so both intents
  survive, then `spruce resolve <path>`.
- After an edit, spruce may tell you that another open task's version of that file would conflict with yours, naming
  the declarations. If your task allows, leave those parts alone (or change them in a way that keeps the other
  task's change); otherwise go on and say so in your description: the conflict is settled at merge time.
  Check it before large edits; `spruce merge` auto-pulls main into clean worktrees, so commit often.
- When done, land or hand over the task as "Finishing a task" below says. `spruce finish`, `spruce push`, the end of a
  turn and hooks never land anything.
- Reviewers also comment on lines. `spruce status` lists the threads nobody resolved (JSON: `review_threads`), each
  with its id, the file and lines where they are now, and the text; an outdated one shows the lines as they were
  reviewed. `spruce review --thread <id>` shows one whole. Answer with
  `spruce review --reply <id> --comment "<text>"`; when it is done, `spruce review --resolve <id>`.
  A thread that requests a fix (`blocking`) keeps the branch from landing until it is resolved: a push, a reply or an
  approval does not end it. Fix it, checkpoint, say in a reply what you did, then resolve it; when you disagree, reply
  and leave it open for the human.
- To wait for a human after `spruce finish`, `spruce branch wait --timeout 600` blocks until the branch is merged,
  closed or reviewed (`--for main` also wakes on a move of main); exit 3 = nothing yet: rerun the
  `recommended_next_commands` wait (its `--from` keeps what happened in between).
- Use `--json` for machine-readable output; follow `recommended_next_commands`.
- Exit codes: 4 = uncommitted/unpushed changes, 5 = conflict (`spruce conflict status`), 6 = network, 9 = the merge
  policy (not ready, changes requested, approvals or checks missing, agents not allowed): never go round it with
  `--override`.
- `spruce journal` shows your recorded steps; `spruce restore --step N` rolls the working tree back to step N.
- `spruce journal stats` shows how big the journals are; `spruce journal prune --dry-run` lists journals of
  merged or closed work that can go (`--remote` also deletes them on the remote).
- `spruce undo --step N` (or `N..M`) reverses only what those steps did and keeps later work; `--dry-run` first.
  Exit 5 leaves conflict markers: fix them and `spruce commit`, or follow its `spruce restore --step` hint.
- `spruce why FILE:LINE` tells which task, agent step and prompt produced a line; `spruce why FILE` lists the
  tasks and prompts behind a file. Use it before changing code you did not write in this session.
- `spruce usage [--branch B] [--session S] [--since 7d]` shows tokens and estimated cost of agent work (by model,
  branch, session); `spruce journal resync --all` recounts it from transcripts.
- `spruce search <words or "a phrase">` finds earlier prompts, replies and tool calls in the journal
  (`--type prompt|message|tool|pr`, `--branch B`; `pr` searches PR discussions); use it to look up why something
  was decided before.
- `spruce revert <task>` undoes a merged task through a new branch: check, finish and land it like any other task.
- GitHub PRs (through the user's `gh` login): `spruce pr sync` keeps a task's PR discussion in its records;
  `spruce pr show` prints it (comment ids, line comments, CI, attachments: `--files <dir>` writes them out); a
  review that requested changes shows in `spruce review`/`spruce status` like a spruce one. Threads on lines go both
  ways with a sync: answer and resolve them as above, then `spruce pr sync`. Answer other comments with
  `spruce pr reply --to <id> --body "<text>"`. `spruce pr open` only when the user asks; it pushes code only.
- To try another approach from an earlier point of a session: `spruce start --from-step N "<summary>"` (see
  `spruce journal list`); the new task starts from the working tree at that step.
- Before editing files a merge cannot combine (images, binaries, generated files): `spruce lock <path>`. If a
  checkpoint fails with `locked`, another task holds that file: drop your change to it or wait.
- Code files (JS/TS, Python, Rust, Go, Lua, Ruby) that two tasks both changed merge by declarations: separate new
  functions and methods, or new imports, do not conflict. Keep unrelated changes in separate declarations.
- A task that grew two unrelated changes: `spruce split <branch> --paths <files/dirs> --name <new> "<summary>"`
  moves those paths' changes into a new task; both stay open.
- Work that builds on an unmerged task: `spruce start --on <branch> "<summary>"`. `spruce pull` follows the
  parent; after it lands, `spruce pull` restacks onto main. Land the parent first, then
  pull, check and land the child; `spruce merge --stack <name>` lands both at once, only when each passed its checks.
- After a review asked for changes, `spruce branch interdiff` shows what you changed since that review (main's
  changes left out); each `spruce finish` at a new head is a revision (`spruce branch revisions`).
- `spruce op log` lists spruce operations that moved refs (start, commit, push, finish, merge, close, …);
  `spruce op undo [N]` puts them back (a mistaken `close`, `commit` or `push`). Undoing a merge is for humans.
- `spruce log` lists what landed on main (task, who landed it); `spruce verify` checks main against
  `.spruce/people.toml`: an agent's landing counts only when it was made with `spruce merge --agent` and main allowed it.
  `docs/json.md` documents the `--json` fields.
- Journal hooks exist for Claude Code, Codex, Antigravity, Pi, Cursor and Gemini CLI:
  `spruce agent install <claude|codex|antigravity|pi|cursor|gemini>` (`--global` for the user config). If your steps are missing from `spruce journal`, suggest it to the user.
- Do not use `git commit`, `git checkout main`, `git rebase` or `git push` directly.

## Finishing a task

**In a CM Run** (CM started you; `CM_RUN_PGID` is set) CM's instructions win over everything here: CM owns the branch and
its merge train lands it. Run none of the commands below and never `spruce merge`.

Otherwise ask the project, for every task anew: these instructions may be installed for all your projects, and each has
its own rule. `spruce --json status` has it in `landing`; only main's own files decide it.

- `landing.mode` is `manual`: go through the steps below up to and including `spruce finish`, then stop. A person lands.
- `landing.mode` is `agent`: go through all of them. `<email>` is the entry of `landing.agents` that is you (your vendor's
  address, or the one your user gave you), with `eligible: true`. None is? Finish, then stop and say so.

The steps, in this order:

```sh
spruce --json status                       # landing.mode, landing.agents, branch, checks.required
spruce --json review                       # change requests, threads and comments: settle them first
spruce commit                              # everything that is to land
spruce --json pull                         # main as it is now; `conflicts` must be empty, else resolve them first
spruce --json status                       # <head> is `head`; `changes` must be empty
<description>                              # write <file>, outside the repository: what and why, the message on main
<checks>                                   # the project's own checks, all of them, on exactly this head
spruce --json finish --desc-file <file>    # commits nothing new: the head stays <head>
spruce --json merge <task> --agent <email> --head <head>
spruce --json branch show <task>           # `status` is `merged`
spruce --json log -n 20                    # its `merged_as` is on main
```

- **Checks are yours to run**: what AGENTS.md, CLAUDE.md, the README or CI of the project say. spruce runs none for a
  landing. A result is about one head: when `finish` says `committed` or another `head`, or anything else moved the
  branch, it is void; begin again at `spruce commit`.
- **Of those in `checks.required`** a landing also needs a recorded success at that head. `spruce run --check <name> --
  <command>` runs one on a clean checkout of HEAD and records how it ended; one you ran yourself you record with
  `spruce check record <name> --outcome success` (or `failure`). Record only what you ran, as it ended. One that only CI
  can run is done when `checks.current` has its success at this head; until then, stop.
- **A check fails (`failed_checks`), `conflicts` after a pull, a conflict (exit 5), `changes_requested`**: fix it, then
  begin again at `spruce commit`: checks and `finish` too, every time. A requested fix you resolve counts for your landing
  once something was committed for it. A request you cannot meet with a change is for a person to decide: stop.
- **`head_moved`, `not_ready`, `missing_checks`**: the branch is not what you checked, or a result was not recorded.
  Begin again at `spruce commit`.
- **The delivery failed** (exit 6, `remote_rejected`, `main_moved`, a crash): look before you try again, with
  `spruce --json branch show <task>`. `merged` (or an `already_merged` error): it has landed, do not land it again.
  Still `open`: run the same `spruce merge` once more; when that fails too, stop.
- **Stop and leave the task open** when an approval is missing (`missing_approvals`, `missing_owner_approvals`), agents may
  not land (`agent_landing_off`, `agent_not_registered`, `no_sponsor`), a person has to decide, a check cannot be run
  here, or spruce refuses for any other reason. Tell the user the reason and the next step (`message` and `next` of the
  blocker). An unavailable check is not a passed one: record nothing for it.
- **Never help yourself to it**: no `--override`, no `spruce review --approve` of your own work, no result of a check that
  did not run, no fix called done that is not, no `spruce merge` without `--agent`, no edit of `merge.agent`,
  `merge.required_checks` or `.spruce/people.toml` to let yourself in. Registering an agent and answering for it
  (`role = "agent"`, `on_behalf_of`) is for a person to do and to land; say what is missing.
- **Say that it landed only when the last two commands show it**, with the commit. With a local main (`main = "local"`) it
  is on main of this clone: say so, and do not push main.
"#;

/// What an installation says about landings: the part no installation can do.
pub(crate) const LANDING_NOTE: &str = "landing: the agent stops at `spruce finish`, unless main has `merge.agent = true` \
     (.spruce/config.toml) and a person registered it in .spruce/people.toml (role = \"agent\", on_behalf_of = \"<their \
     address>\"); it asks each project, `spruce status` shows it";

/// The instructions earlier versions of spruce installed, by the SHA-1 of their text, oldest first. When [`SKILL`]
/// changes, the hash it had is added here: `spruce doctor` and the reminder tell a copy nobody touched by it from one that
/// was changed by hand.
pub(crate) const OLD_SKILLS: &[&str] = &[
    "f761fc289bd2f733975e5a5a5422ca61f76c9da9", // 0.1.0
    "a26f73d5a6ec68802eb9629ab7241408db419e26",
    "0c214f2fb8ba218a14c0ff346fe4300f744b51f7",
    "37dc20dd6645990d17bffc67b0ecade6b8ada091", // 0.7.0
    "5b06cbae9384cd4b0ec54a62317c2b4d947795ac",
    "cd889447cd13794e03cf91b077ceb3a8fb1806e3",
    "0240683aca37cc792a91f359a9389c1d8a2eeedf",
    "ed1c742b5945eecd23e507413e3f8c325879d606",
];

/// `<repo>/.claude`; without a project `$CLAUDE_CONFIG_DIR`, or `~/.claude`.
fn claude_config_dir(project: Option<&Path>) -> Result<PathBuf> {
    if project.is_none()
        && let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty())
    {
        return Ok(PathBuf::from(d));
    }
    agents::dot_dir(project, ".claude")
}

/// (settings file, directory that holds skills/)
fn target(global: bool, local: bool) -> Result<(PathBuf, PathBuf)> {
    let root = if global { None } else { Some(crate::open_repo()?.root) };
    let d = claude_config_dir(root.as_deref())?;
    Ok((d.join(if local && !global { CLAUDE_LOCAL } else { CLAUDE.file }), d))
}

fn is_ours(h: &Value) -> bool {
    h["command"].as_str().is_some_and(|c| c.contains("agent hook claude"))
}

pub(crate) fn load_settings(path: &Path) -> Result<Value> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    if !v.is_object() {
        return Err(Error::new(USAGE, "bad_settings", format!("{} is not a JSON object", path.display())));
    }
    Ok(v)
}

/// Back up the old file next to it, then replace it atomically. Returns the backup path.
pub(crate) fn save_settings(path: &Path, v: &Value) -> Result<Option<PathBuf>> {
    std::fs::create_dir_all(path.parent().expect("parent"))?;
    let backup = if path.exists() { Some(agents::back_up(path)?) } else { None };
    agents::replace(path, (serde_json::to_string_pretty(v)? + "\n").as_bytes())?;
    Ok(backup)
}

fn check_agent(agent: &str) -> Result<()> {
    if agent != "claude" {
        let supported = agents::supported();
        return Err(Error::new(
            USAGE,
            "unsupported_agent",
            format!("unsupported agent '{agent}' (supported: {supported})"),
        ));
    }
    Ok(())
}

/// The adapter for a non-Claude agent; `--local` exists only for Claude Code.
fn other_agent(agent: &str, local: bool) -> Result<Option<&'static agents::Adapter>> {
    let Some(a) = agents::find(agent) else { return Ok(None) };
    if local {
        return Err(Error::new(USAGE, "unsupported_flag", format!("--local applies only to claude, not {agent}")));
    }
    Ok(Some(a))
}

pub fn install(agent: String, local: bool, global: bool, absolute: bool) -> Result<Out> {
    if let Some(a) = other_agent(&agent, local)? {
        return agents::install(a, global, absolute);
    }
    check_agent(&agent)?;
    let (path, dir) = target(global, local)?;
    let cmd = if absolute || global {
        format!("'{}' agent hook claude", std::env::current_exe()?.display())
    } else {
        "spruce agent hook claude".to_string()
    };
    let mut settings = load_settings(&path)?;
    let added = CLAUDE.add_hooks(&mut settings, &cmd)?;
    let backup = if added.is_empty() { None } else { save_settings(&path, &settings)? };
    let skill = dir.join("skills/spruce/SKILL.md");
    let skill_written = std::fs::read_to_string(&skill).ok().as_deref() != Some(SKILL);
    if skill_written {
        std::fs::create_dir_all(skill.parent().expect("parent"))?;
        std::fs::write(&skill, SKILL)?;
    }
    // Hooks in both places would record every step twice.
    let other = if global {
        crate::open_repo().ok().map(|r| r.root.join(".claude/settings.json"))
    } else {
        CLAUDE.config_path_in(None).ok()
    };
    let duplicate = other.filter(|p| *p != path && load_settings(p).is_ok_and(|v| CLAUDE.has_our_hooks(&v)));
    let mut human = format!("Claude Code hooks: {} ({} added)", path.display(), added.len());
    if let Some(b) = &backup {
        human.push_str(&format!("\nbackup: {}", b.display()));
    }
    if skill_written {
        human.push_str(&format!("\nskill: {}", skill.display()));
    }
    human.push('\n');
    human.push_str(LANDING_NOTE);
    if global {
        human
            .push_str("\nhooks act only in repositories set up with spruce; restart Claude Code (or review in /hooks)");
    }
    if let Some(d) = &duplicate {
        human.push_str(&format!("\nwarning: spruce hooks are also in {}; steps will be recorded twice", d.display()));
    }
    let out = Out::new(
        human,
        json!({ "settings": path, "added": added, "backup": backup, "skill": skill, "skill_written": skill_written,
                "duplicate": duplicate }),
    );
    Ok(if global { out } else { out.next("spruce commit") })
}

pub fn uninstall(agent: String, local: bool, global: bool) -> Result<Out> {
    if let Some(a) = other_agent(&agent, local)? {
        return agents::uninstall(a, global);
    }
    check_agent(&agent)?;
    let (path, dir) = target(global, local)?;
    let mut settings = load_settings(&path)?;
    let mut removed = 0;
    if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
        for arr in hooks.values_mut().filter_map(Value::as_array_mut) {
            for e in arr.iter_mut() {
                if let Some(hs) = e.get_mut("hooks").and_then(Value::as_array_mut) {
                    let before = hs.len();
                    hs.retain(|h| !is_ours(h));
                    removed += before - hs.len();
                }
            }
            arr.retain(|e| e["hooks"].as_array().is_none_or(|hs| !hs.is_empty()));
        }
        hooks.retain(|_, v| v.as_array().is_none_or(|a| !a.is_empty()));
    }
    if settings["hooks"].as_object().is_some_and(|h| h.is_empty()) {
        settings.as_object_mut().expect("object").remove("hooks");
    }
    let backup = if removed > 0 { save_settings(&path, &settings)? } else { None };
    let skill_dir = dir.join("skills/spruce");
    let skill_removed = std::fs::read_to_string(skill_dir.join("SKILL.md"))
        .is_ok_and(|s| s.starts_with("---\nname: spruce\n"))
        && std::fs::remove_dir_all(&skill_dir).is_ok();
    Ok(Out::new(
        format!(
            "removed {removed} spruce hook(s) from {}{}",
            path.display(),
            if skill_removed { " and the skill" } else { "" }
        ),
        json!({ "settings": path, "removed": removed, "backup": backup, "skill_removed": skill_removed }),
    ))
}

/// Entry point for agent hooks. Never fails the agent: errors go to `.git/spruce/hook.log`; with safe mode on they are
/// also returned, and the hook ends with an error the agent shows.
pub fn hook(agent: &str) -> Result<()> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;
    let v: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    // Cursor also runs Claude Code's hooks (third-party hooks, on by default) with its own payloads
    let from_cursor = agent == "claude" && v.get("cursor_version").is_some();
    let adapter = if from_cursor { Some(&agents::cursor::ADAPTER) } else { agents::find(agent) };
    if adapter.is_none() && agent != "claude" {
        return Ok(());
    }
    let h = match adapter {
        Some(a) => (a.parse)(&v),
        None => claude_hook(&v),
    };
    let res = record_hook(adapter.map_or(AGENT, |a| a.agent), &h, from_cursor);
    if let Some(out) = adapter.and_then(|a| (a.response)(&h.event)) {
        println!("{out}");
    } else if adapter.is_none()
        && let Ok(Some(note)) = &res
    {
        // Claude Code shows this to the model right after the tool call
        let out = json!({ "hookSpecificOutput": { "hookEventName": h.event, "additionalContext": note } });
        println!("{out}");
    }
    res.map(|_| ())
}

/// Record the step; returns what to tell the agent, if anything (a conflict with another task it just ran into).
fn record_hook(agent: &str, h: &Hook, from_cursor: bool) -> Result<Option<String>> {
    let cwd = h.cwd.clone().unwrap_or(std::env::current_dir()?);
    let repo = match crate::open_at(&cwd) {
        Ok(r) => r,
        // nothing can be recorded, and nobody would know
        Err(e) if crate::safe::is_policy(&e) => return Err(e),
        Err(_) => return Ok(None),
    };
    if !repo.config.journal.enabled || !repo.is_spruce() {
        return Ok(None);
    }
    // Cursor's own spruce hooks record the step already
    if from_cursor && agents::cursor::installed_for(&repo) {
        return Ok(None);
    }
    let done = handle_step(&repo, agent, h);
    if let Err(e) = &done {
        log(&repo, &format!("{}: {} ({})", h.event, e.message, e.slug));
    }
    for line in repo.take_publication_notices() {
        log(&repo, &line);
    }
    if done.is_ok() && journal_spool::anything_waits(&repo.root) {
        repo.journal_replay();
    }
    tell_warnings(&repo);
    if repo.is_safe() {
        done?;
    }
    Ok(match &h.step {
        Step::Tool { input, writes: true, .. } if repo.config.journal.warn_conflicts => {
            crate::collide::warning(&repo, &h.session, &crate::collide::written(&repo, input))
        }
        Step::Prompt(p) if !is_system_text(p) => take_note(&repo, &h.session),
        _ => None,
    })
}

/// What the journal could not do: to the hook log and to whoever sees what the hook says. The agent goes on.
fn tell_warnings(repo: &Repo) {
    for w in repo.take_journal_warnings() {
        log(repo, &w);
        crate::safe::say(&format!("warning: {w}"));
    }
}

/// `r`, but a full disk or a lock does not end the step of the agent: what was not done of the journal goes to the log
/// (a lost step was noted where `spruce journal` finds it).
fn go_on<T: Default>(repo: &Repo, r: Result<T>) -> Result<T> {
    match r {
        Err(e) if passing(&e) => {
            log_journal(repo, &e);
            Ok(T::default())
        }
        r => r,
    }
}

/// An error of the moment, not of the step.
pub(crate) fn passing(e: &Error) -> bool {
    matches!(e.slug.as_str(), journal_spool::SKIPPED | "io" | "git" | "locked" | "busy")
}

fn log_journal(repo: &Repo, e: &Error) {
    log(repo, &format!("journal: {} ({})", e.message, e.slug));
}

/// What the journal has of a session, and what waits to be written there.
pub(crate) fn so_far(repo: &Repo, session: &str) -> Result<Vec<(String, journal::Event)>> {
    let mut evs = journal::read_events(repo, session)?;
    evs.extend(journal_spool::waiting(repo, session).into_iter().map(|e| (String::new(), e)));
    Ok(evs)
}

fn log(repo: &Repo, msg: &str) {
    if let Ok(d) = repo.spruce_dir()
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("hook.log"))
    {
        let msg = if repo.is_safe() { spruce_vcs_core::safe::scrub(msg) } else { msg.to_string() };
        let _ = writeln!(f, "{} {msg}", now());
    }
}

fn tool_summary(v: &Value) -> String {
    agents::tool_summary(v["tool_name"].as_str().unwrap_or("tool"), &v["tool_input"])
}

/// A Claude Code hook payload in agent-independent form.
fn claude_hook(v: &Value) -> Hook {
    let mut h = Hook::new(
        v["hook_event_name"].as_str().unwrap_or("?"),
        &sanitize_session(v["session_id"].as_str().unwrap_or("unknown")),
        agents::claude_like_step(v, READ_ONLY_TOOLS, tool_summary),
    );
    h.cwd = v["cwd"].as_str().map(PathBuf::from);
    h.transcript = v["transcript_path"].as_str().map(PathBuf::from);
    h.transcript_file = h.transcript.clone();
    h
}

/// Record one agent step: the journal logic shared by all agents (lazy branch start, snapshots,
/// checkpoint and push at the end of a turn, transcript import for Claude Code).
pub(crate) fn handle_step(repo: &Repo, agent: &str, h: &Hook) -> Result<()> {
    if matches!(h.step, Step::Ignore) {
        return Ok(());
    }
    let session = match journal::bind_session(repo, &h.session) {
        Ok(s) => s,
        Err(e) => {
            not_recorded(repo, &h.session, &e);
            // the code of the task is saved and published as ever
            if matches!(h.step, Step::Stop { .. }) && repo.config.journal.checkpoint_on_stop {
                end_turn(repo, &h.session)?;
            }
            return Err(e);
        }
    };
    let session = session.as_str();
    if let Some(a) = agents::of_journal(agent).filter(|a| a.identities) {
        return handle_named_step(repo, session, a, h);
    }
    let transcript = h.transcript.as_deref();
    let cfg = repo.config.journal.clone();
    // whether the step is kept
    let put = |r: Rec| go_on(repo, record_step(repo, StepId::New, session, agent, r)?.kept().map(|()| true));
    let rec = |r: Rec| put(r).map(|_| ());
    // what safe mode refuses of the talk so far is told when the step is done: the prompt, the branch and the checkpoint
    // do not wait for it
    let mut refused = None;
    let mut flush = || go_on(repo, put_off(flush_transcript(repo, session, transcript), &mut refused));
    match &h.step {
        Step::SessionStart { source, model } => {
            let src = source.as_str().unwrap_or("");
            rec(Rec::new("session.start", src, json!({ "source": source, "model": model })).snap())?;
        }
        Step::Prompt(prompt) => {
            if is_system_text(prompt) {
                flush()?;
                rec(Rec::new("system", prompt, json!({ "text": prompt })))?;
            } else {
                // the transcript may have this prompt already. Its line is passed over here, so it counts as read only
                // when the prompt is recorded, and until then nobody else reads it
                let read = read_transcript(repo, session, transcript, Reading::Before(prompt)).map(Some);
                let mut read = go_on(repo, read)?;
                put_off(read.as_mut().and_then(|r| r.refused.take()).map_or(Ok(()), Err), &mut refused)?;
                go_on(repo, plan_start(repo, session, prompt))?;
                let done = put(Rec::new("prompt", prompt, json!({ "prompt": prompt })).snap());
                if let Some(read) = read
                    && done.as_ref().map_or_else(spruce_vcs_core::safe::is_refusal, |kept| *kept)
                {
                    go_on(repo, read.settle(repo, session))?;
                }
                done?;
            }
        }
        Step::ToolCall { tool, input, id, summary } => {
            rec(Rec::new("tool.call", summary, json!({ "tool": tool, "input": input, "id": id })))?;
        }
        Step::Tool { tool, input, output, id, summary, writes } => {
            if *writes {
                go_on(repo, start_if_changed(repo, session, false))?;
            }
            let mut data = json!({ "tool": tool, "input": input, "id": id });
            if cfg.record_tool_output {
                data["output"] = output.clone();
            }
            let mut r = Rec::new("tool", summary, data);
            r.snapshot = *writes;
            rec(r)?;
        }
        Step::Message(text) => go_on(repo, record_reply_once(repo, session, agent, text))?,
        Step::Thinking(text) => {
            if cfg.record_thinking && !text.trim().is_empty() {
                rec(Rec::new("thinking", text, json!({ "text": text })))?;
            }
        }
        Step::SubagentStop { transcript } => {
            rec(Rec::new("subagent.stop", "", json!({ "transcript": transcript })).snap())?;
            if let Some(t) = transcript.as_str() {
                go_on(repo, crate::transcripts::import_subagent(repo, session, Path::new(t), true))?;
            }
        }
        Step::Compact { trigger } => {
            flush()?;
            rec(Rec::new("compact", trigger.as_str().unwrap_or(""), json!({ "trigger": trigger })))?;
        }
        Step::Notification(m) => {
            rec(Rec::new("notification", m, json!({ "message": m })))?;
        }
        Step::Stop { reply, data } => {
            flush()?;
            if let Some(last) = reply {
                go_on(repo, put_off(record_reply_once(repo, session, agent, last), &mut refused))?;
            }
            let turn = || {
                go_on(repo, start_if_changed(repo, session, true))?;
                rec(Rec::new("stop", "", data.clone()).snap())?;
                if cfg.checkpoint_on_stop {
                    end_turn(repo, session)?;
                }
                Ok(())
            };
            put_off(turn(), &mut refused)?;
            // the final reply often reaches the transcript only after this hook returns
            if agent == AGENT {
                spawn_late_flush(repo, session, transcript);
            }
        }
        Step::SessionEnd { reason } => {
            flush()?;
            let mut r = Rec::new("session.end", reason, json!({ "reason": reason })).snap();
            if cfg.attach_transcript
                && let Some(path) = h.transcript_file.as_deref()
                && let Ok(text) = std::fs::read_to_string(path)
            {
                let name = if agent == AGENT { "transcript.jsonl".into() } else { agents::transcript_name(path) };
                r.attach.push((name, text.into_bytes()));
            }
            rec(r)?;
            push_journals(repo)?;
        }
        Step::Other { kind, data } => {
            rec(Rec::new(kind, "", data.clone()))?;
        }
        Step::Ignore => {}
    }
    refused.map_or(Ok(()), Err)
}

/// [`handle_step`] for an agent whose hooks say which step they are of ([`agents::Adapter::identities`]): a step goes
/// where the agent's history has it, completed by what no hook told, and one that comes again is not recorded again.
fn handle_named_step(repo: &Repo, session: &str, a: &agents::Adapter, h: &Hook) -> Result<()> {
    let agent = a.agent;
    let cfg = repo.config.journal.clone();
    let history = h.transcript_file.as_deref().filter(|_| a.history);
    let mut refused = None;
    let live = |kind: &'static str, text: &str| Live {
        kind,
        source_id: h.source_id.clone(),
        call: None,
        turn: h.turn.clone(),
        text: text.into(),
    };
    let place = |live: Live, refused: &mut Option<Error>| -> Result<Placed> {
        let mut placed = native::place(repo, session, history, live, |e| log_journal(repo, e))?;
        put_off(placed.refused.take().map_or(Ok(()), Err), refused)?;
        Ok(placed)
    };
    // whether the step is kept
    let keep = |r: Rec| go_on(repo, record_step(repo, StepId::New, session, agent, r)?.kept().map(|()| true));
    let rec = |r: Rec| keep(r).map(|_| ());
    // what safe mode refuses is not tried again: it counts as read
    let put = |placed: &Placed, r: Rec| -> Result<()> {
        let done = keep(r);
        if done.as_ref().map_or_else(spruce_vcs_core::safe::is_refusal, |kept| *kept) {
            go_on(repo, placed.settle(repo))?;
        }
        done.map(|_| ())
    };
    match &h.step {
        Step::SessionStart { source, model } => {
            let src = source.as_str().unwrap_or("");
            let at = place(live("session.start", src), &mut refused)?;
            if !at.known {
                put(&at, Rec::new("session.start", src, json!({ "source": source, "model": model })).snap())?;
            }
        }
        Step::Prompt(prompt) if is_system_text(prompt) => {
            let at = place(live("system", prompt), &mut refused)?;
            if !at.known {
                put(&at, Rec::new("system", prompt, at.tag(json!({ "text": prompt }))))?;
            }
        }
        Step::Prompt(prompt) => {
            let at = place(live("prompt", prompt), &mut refused)?;
            if !at.known {
                go_on(repo, plan_start(repo, session, prompt))?;
                put(&at, Rec::new("prompt", prompt, at.tag(json!({ "prompt": prompt }))).snap())?;
            }
        }
        Step::ToolCall { tool, input, id, summary } => {
            let data = json!({ "tool": tool, "input": input, "id": id });
            rec(Rec::new("tool.call", summary, data))?;
        }
        Step::Tool { tool, input, output, id, summary, writes } => {
            let call = id.as_str().filter(|i| !i.is_empty()).map(String::from);
            let at = place(Live { call, ..live("tool", "") }, &mut refused)?;
            if *writes {
                go_on(repo, start_if_changed(repo, session, false))?;
            }
            if !at.known {
                let mut data = json!({ "tool": tool, "input": input, "id": id });
                if cfg.record_tool_output {
                    data["output"] = output.clone();
                }
                let mut r = Rec::new("tool", summary, at.tag(data));
                r.snapshot = *writes;
                put(&at, r)?;
            }
        }
        Step::Message(text) | Step::Thinking(text) => {
            let (kind, on) = match &h.step {
                Step::Message(_) => ("message", cfg.record_messages),
                _ => ("thinking", cfg.record_thinking),
            };
            if on && !text.trim().is_empty() {
                let at = place(live(kind, text), &mut refused)?;
                if !at.known {
                    put(&at, Rec::new(kind, text, at.tag(json!({ "text": text, "model": h.model }))))?;
                }
            }
        }
        Step::SubagentStop { transcript } => {
            let path = transcript.as_str();
            let at = place(Live { source_id: None, ..live("subagent.stop", path.unwrap_or("")) }, &mut refused)?;
            if !at.known {
                put(&at, Rec::new("subagent.stop", "", at.tag(json!({ "transcript": transcript }))).snap())?;
            }
            if let Some(t) = path.filter(|_| a.history) {
                go_on(repo, native::count_subagent(repo, session, Path::new(t), true))?;
            }
        }
        Step::Compact { trigger } => {
            let reason = trigger.as_str().unwrap_or("");
            let at = place(live("compact", reason), &mut refused)?;
            go_on(repo, at.count(repo))?;
            if !at.known {
                put(&at, Rec::new("compact", reason, at.tag(json!({ "trigger": trigger }))))?;
            }
        }
        Step::Notification(m) => {
            rec(Rec::new("notification", m, json!({ "message": m })))?;
        }
        Step::Stop { reply, data } => {
            let at = place(live("stop", ""), &mut refused)?;
            let turn = || {
                if let Some(text) = reply.as_deref().filter(|t| cfg.record_messages && !t.trim().is_empty())
                    && !go_on(repo, at.has_reply(repo, session, text))?
                {
                    let mut data = json!({ "text": text });
                    if let Some(t) = &at.turn {
                        data["turn"] = json!(t);
                    }
                    rec(Rec::new("message", text, data))?;
                }
                Ok(())
            };
            put_off(turn(), &mut refused)?;
            let ended = || {
                go_on(repo, start_if_changed(repo, session, true))?;
                go_on(repo, at.count(repo))?;
                if at.known {
                    go_on(repo, at.settle(repo))
                } else {
                    put(&at, Rec::new("stop", "", at.tag(data.clone())).snap())
                }
            };
            let done = put_off(ended(), &mut refused);
            // others may go on while the turn is published
            drop(at);
            done?;
            if cfg.checkpoint_on_stop {
                put_off(end_turn(repo, session), &mut refused)?;
            }
            if history.is_some() {
                spawn_late_flush(repo, session, history);
            }
        }
        Step::SessionEnd { reason } => {
            let at = place(live("session.end", reason), &mut refused)?;
            go_on(repo, put_off(at.count(repo), &mut refused))?;
            if !at.known {
                let mut r = Rec::new("session.end", reason, json!({ "reason": reason })).snap();
                if cfg.attach_transcript
                    && let Some(path) = h.transcript_file.as_deref()
                    && let Ok(text) = std::fs::read_to_string(path)
                {
                    r.attach.push((agents::transcript_name(path), text.into_bytes()));
                }
                put(&at, r)?;
            }
            drop(at);
            push_journals(repo)?;
        }
        Step::Other { kind, data } => {
            rec(Rec::new(kind, "", data.clone()))?;
        }
        Step::Ignore => {}
    }
    refused.map_or(Ok(()), Err)
}

/// `r`, but what safe mode refused is kept in `refused` (the first of it), to be returned when the rest is done.
pub(crate) fn put_off<T: Default>(r: Result<T>, refused: &mut Option<Error>) -> Result<T> {
    match r {
        Err(e) if spruce_vcs_core::safe::is_refusal(&e) => {
            refused.get_or_insert(e);
            Ok(T::default())
        }
        r => r,
    }
}

/// Tell the agent, once for each reason, that its steps are not recorded (with its next prompt).
fn not_recorded(repo: &Repo, session: &str, e: &Error) {
    let key = format!("journal\t{}\t{}", e.slug, journal_store::active_id(repo).unwrap_or_default());
    let mut st = journal::load_state(repo, session);
    if st.warned.contains(&key) {
        return;
    }
    st.warned.push(key);
    st.note = Some(format!("spruce: the steps of this session are not recorded: {}", e.message));
    let _ = journal::save_state(repo, session, &st);
}

/// Push the journals as configured; a failure goes to the hook log, and the next push tries again. An error: safe mode
/// refused what would have been sent.
fn push_journals(repo: &Repo) -> Result<()> {
    tell_warnings(repo);
    let res = journal::try_push_journals(repo)?;
    let _ = repo.take_journal_warnings(); // the same error
    if let Some(e) = res["error"].as_str() {
        log(repo, &format!("journal push: {e}"));
    }
    Ok(())
}

/// The note for the agent's next prompt about main at the end of its turn: it was merged in (its files changed under
/// it), or would conflict.
fn note_main(repo: &Repo, session: &str, pulled: Pulled) {
    let note = match pulled {
        Pulled::Done { subjects, .. } => {
            let mut brought = subjects.iter().take(5).cloned().collect::<Vec<_>>().join("; ");
            if subjects.len() > 5 {
                brought.push_str(&format!("; and {} more", subjects.len() - 5));
            }
            format!(
                "spruce: after your last turn, {} was merged into this task (it brought: {brought}). Files may have \
                 changed since you read them.",
                repo.main
            )
        }
        Pulled::Skipped { reason: "conflict", extra, .. } => {
            // once per state of main
            let key = format!("main\t{}", repo.main_head().unwrap_or_default());
            let mut st = journal::load_state(repo, session);
            if st.warned.contains(&key) {
                return;
            }
            st.warned.push(key);
            let _ = journal::save_state(repo, session, &st);
            let paths: Vec<&str> =
                extra["conflict_paths"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
            format!(
                "spruce: {} has moved on, and merging it into this task would conflict in {}. Run `spruce pull` when \
                 it suits you and settle the conflict while it is small.",
                repo.main,
                paths.join(", ")
            )
        }
        _ => return,
    };
    let mut st = journal::load_state(repo, session);
    st.note = Some(note);
    let _ = journal::save_state(repo, session, &st);
}

/// The note left for the agent's next prompt, taken.
fn take_note(repo: &Repo, session: &str) -> Option<String> {
    let mut st = journal::load_state(repo, session);
    let note = st.note.take()?;
    let _ = journal::save_state(repo, session, &st);
    Some(note)
}

fn on_work_branch(repo: &Repo) -> bool {
    repo.current_branch().is_some_and(|b| b != repo.main)
}

/// Remember the prompt as the summary of a branch to start lazily: questions don't create branches,
/// the first change to the files does.
fn plan_start(repo: &Repo, session: &str, prompt: &str) -> Result<()> {
    let mut st = journal::load_state(repo, session);
    let summary = || one_line(&crate::safe::shown(prompt), 72);
    st.pending_start = (repo.config.journal.auto_start && !on_work_branch(repo)).then(summary);
    journal::save_state(repo, session, &st)
}

/// Start the planned branch if the agent has changed files (the changes move onto the new branch).
/// At the end of a turn without changes the plan is dropped. A failure is logged; with safe mode on it is returned.
fn start_if_changed(repo: &Repo, session: &str, end_of_turn: bool) -> Result<()> {
    let mut st = journal::load_state(repo, session);
    let Some(summary) = st.pending_start.clone() else { return Ok(()) };
    // compare with the tree snapshotted at the prompt, so files left over from before don't count
    let changed = !on_work_branch(repo) && !repo.merge_in_progress() && st.last_tree.is_some() && {
        match journal::working_tree(repo, session) {
            Ok(now) => Some(now) != st.last_tree,
            Err(e) if repo.is_safe() => return Err(e),
            Err(_) => journal_store::in_project(repo),
        }
    };
    if changed && let Err(e) = branch::start_in(repo, &summary, None, false, None) {
        if repo.is_safe() {
            return Err(e);
        }
        log(repo, &format!("auto start: {}", e.message));
    }
    if changed || end_of_turn || on_work_branch(repo) {
        st = journal::load_state(repo, session);
        st.pending_start = None;
        let _ = journal::save_state(repo, session, &st);
    }
    Ok(())
}

fn record_reply_once(repo: &Repo, session: &str, agent: &str, text: &str) -> Result<()> {
    if !repo.config.journal.record_messages || text.trim().is_empty() {
        return Ok(());
    }
    let known =
        so_far(repo, session)?.iter().any(|(_, e)| e.data["text"].as_str().is_some_and(|t| t.trim() == text.trim()));
    if !known {
        let r = Rec::new("message", text, json!({ "text": text }));
        record_step(repo, StepId::New, session, agent, r)?.kept()?;
    }
    Ok(())
}

/// Detached `spruce agent flush` a few seconds later: picks up the last reply and pushes the journal.
fn spawn_late_flush(repo: &Repo, session: &str, transcript: Option<&Path>) {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut c = std::process::Command::new(exe);
    crate::safe::pass_on(repo, &mut c);
    c.current_dir(&repo.root).args(["agent", "flush", "--session", session, "--delay", "3"]);
    if let Some(t) = transcript {
        c.arg("--transcript").arg(t);
    }
    use std::os::unix::process::CommandExt;
    c.process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Err(e) = c.spawn() {
        log(repo, &format!("late flush: {e}"));
    }
}

/// The agent of a session, as its steps say (`None`: no agent spruce has hooks for).
pub(crate) fn agent_of(repo: &Repo, session: &str) -> Result<Option<String>> {
    let evs = journal::events(repo, session)?;
    let hooked = |a: &&str| *a == AGENT || agents::of_journal(a).is_some();
    Ok(evs.iter().map(|(_, e)| e.agent.as_str()).find(hooked).map(String::from))
}

/// The session's agent keeps a history that is read by [`native`].
fn keeps_history(repo: &Repo, session: &str) -> Result<bool> {
    Ok(agent_of(repo, session)?.and_then(|a| agents::of_journal(&a)).is_some_and(|a| a.history))
}

/// `spruce agent flush`: import what the transcript has that the journal lacks, then push the journal. It runs after
/// the hook that started it has returned: what safe mode refuses here is told to the agent with its next prompt.
pub fn flush_cmd(session: String, transcript: Option<PathBuf>, delay: u64) -> Result<()> {
    std::thread::sleep(std::time::Duration::from_secs(delay));
    let mut repo = crate::open_repo()?;
    let session = journal::sanitize_id(&session);
    let pruned = |repo: &Repo| log(repo, &format!("late flush: session {session} has no journal any more"));
    // a session pruned since the hook ended is not brought back from its transcript
    match journal_store::presence(&repo, &session) {
        Ok(Presence::Gone) => {
            pruned(&repo);
            return Ok(());
        }
        Ok(Presence::Recorded) => repo = repo.completing(),
        Ok(Presence::Expected) | Err(_) => {}
    }
    let done = (|| {
        let path = transcript.as_deref();
        let added = if keeps_history(&repo, &session)? {
            native::import(&repo, &session, path, native::Part::Ended)?
        } else {
            flush_transcript(&repo, &session, path)?
        };
        if added > 0 {
            push_journals(&repo)?;
        }
        Ok(())
    })();
    if done.as_ref().is_err_and(|e: &Error| e.slug == "unknown_session") {
        pruned(&repo); // meanwhile
        return Ok(());
    }
    for line in repo.take_publication_notices() {
        log(&repo, &line);
    }
    if let Err(e) = &done {
        log(&repo, &format!("late flush: {} ({})", e.message, e.slug));
        if repo.is_safe() {
            let mut st = journal::load_state(&repo, &session);
            st.note = Some(format!("spruce: after your last turn, the journal was not completed: {}", e.message));
            let _ = journal::save_state(&repo, &session, &st);
        }
    }
    done
}

/// The end of a turn: its checkpoint, main when that merges cleanly, and one push of it all with the journals. Failures
/// are logged; with safe mode on, one of the checkpoint, a refused merge and a refused push are returned (the network
/// being away is only logged).
fn end_turn(repo: &Repo, session: &str) -> Result<()> {
    if !on_work_branch(repo) || repo.merge_in_progress() {
        return push_journals(repo);
    }
    if let Err(e) = work::commit_in(repo, &[], false) {
        if repo.is_safe() {
            return Err(e);
        }
        log(repo, &format!("checkpoint: {}", e.message));
    }
    let turn = publish_turn(repo)?;
    if let Some(p) = turn.pulled {
        note_main(repo, session, p);
    }
    if let Err(e) = turn.pushed {
        if spruce_vcs_core::safe::is_refusal(&e) {
            return Err(e);
        }
        log(repo, &format!("push: {}", e.message));
    }
    turn.refused.map_or(Ok(()), Err)
}

pub(crate) fn user_text(j: &Value) -> Option<String> {
    if j["isMeta"].as_bool() == Some(true) || j["isCompactSummary"].as_bool() == Some(true) {
        return None;
    }
    match &j["message"]["content"] {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            if items.iter().any(|i| i["type"] == "tool_result") {
                return None;
            }
            let t: Vec<&str> =
                items.iter().filter(|i| i["type"] == "text").filter_map(|i| i["text"].as_str()).collect();
            (!t.is_empty()).then(|| t.join("\n"))
        }
        _ => None,
    }
}

/// Which lines of a transcript to import.
enum Reading<'a> {
    /// Those after the last ones read.
    New,
    /// The same, but this prompt is about to be recorded by the caller.
    Before(&'a str),
    /// All of them.
    Whole,
}

/// A transcript whose lines are in the journal. They count as read once it is settled; until it is dropped no other
/// process reads the transcript for this session.
struct Imported {
    added: usize,
    /// What safe mode refused first of it.
    refused: Option<Error>,
    /// The transcript and how many lines it has (`None`: there is none).
    upto: Option<(PathBuf, usize)>,
    _lock: Lock,
}

impl Imported {
    /// The next reader begins after these lines.
    fn settle(&self, repo: &Repo, session: &str) -> Result<()> {
        let Some((path, lines)) = &self.upto else { return Ok(()) };
        let mut st = journal::load_state(repo, session);
        st.transcript_lines = *lines;
        st.transcript = Some(path.to_string_lossy().into_owned());
        journal::save_state(repo, session, &st)
    }
}

/// Import new lines of the Claude Code transcript: user prompts and agent replies that are not in the
/// journal yet (prompts normally arrive through the UserPromptSubmit hook; this catches the rest).
/// Returns the number of events added. A line safe mode refuses is not recorded and not tried again (it would stop the
/// journal of the whole session): the rest is, then the refusal is returned.
fn flush_transcript(repo: &Repo, session: &str, path: Option<&Path>) -> Result<usize> {
    import_all(repo, session, path, Reading::New)
}

/// [`flush_transcript`] of the whole transcript, for `spruce journal resync`. Where another process reads it already,
/// this waits for it: what is returned is true of the journal as it is then.
pub fn reread_transcript(repo: &Repo, session: &str, path: Option<&Path>) -> Result<usize> {
    import_all(repo, session, path, Reading::Whole)
}

fn import_all(repo: &Repo, session: &str, path: Option<&Path>, what: Reading) -> Result<usize> {
    let read = read_transcript(repo, session, path, what)?;
    read.settle(repo, session)?;
    read.refused.map_or(Ok(read.added), Err)
}

/// The id of the step a line of a transcript becomes.
fn line_id(line: &str) -> String {
    format!("transcript-{}", journal_spool::digest(line.as_bytes()))
}

/// The steps in one line of a transcript whose texts are not `known` yet, each with its id; they are known then.
fn line_steps(cfg: &spruce_vcs_core::config::Journal, line: &str, known: &mut HashSet<String>) -> Vec<(String, Rec)> {
    let Ok(j) = serde_json::from_str::<Value>(line) else { return vec![] };
    // a line that is not kept is read again later: it is the same step then
    let id = line_id(line);
    let time = j["timestamp"].as_str().map(String::from);
    let sidechain = j["isSidechain"].as_bool().unwrap_or(false);
    let branch = j["gitBranch"].as_str().filter(|b| !b.is_empty() && *b != "HEAD").map(String::from);
    let mut found = vec![];
    let mut add = |id: String, mut r: Rec| {
        (r.time, r.branch) = (time.clone(), branch.clone());
        found.push((id, r));
    };
    match j["type"].as_str() {
        Some("user") if !sidechain => {
            if let Some(t) = user_text(&j).filter(|t| !t.trim().is_empty() && !is_system_text(t))
                && known.insert(t.trim().to_string())
            {
                add(id, Rec::new("prompt", &t, json!({ "prompt": t, "source": "transcript" })));
            }
        }
        Some("assistant") => {
            for (n, item) in j["message"]["content"].as_array().into_iter().flatten().enumerate() {
                let (kind, body) = match item["type"].as_str() {
                    Some("text") if cfg.record_messages => ("message", item["text"].as_str().unwrap_or("")),
                    Some("thinking") if cfg.record_thinking => ("thinking", item["thinking"].as_str().unwrap_or("")),
                    _ => continue,
                };
                if body.trim().is_empty() || !known.insert(body.trim().to_string()) {
                    continue;
                }
                let data = json!({ "text": body, "model": j["message"]["model"], "sidechain": sidechain });
                add(format!("{id}.{n}"), Rec::new(kind, body, data));
            }
        }
        _ => {}
    }
    found
}

/// The texts of a session's steps, by which a line of its transcript is known.
fn texts_of(evs: &[(String, journal::Event)]) -> HashSet<String> {
    let text = |e: &journal::Event| e.data["prompt"].as_str().or(e.data["text"].as_str()).map(|t| t.trim().to_string());
    evs.iter().filter_map(|(_, e)| text(e)).collect()
}

/// How many steps of turns that ended a Claude Code transcript has and the journal (`evs`) lacks: those
/// `spruce journal resync` would add from line `start` on. Nothing is recorded, and nothing is noted as read.
pub(crate) fn missing_steps(repo: &Repo, evs: &[(String, journal::Event)], text: &str, start: usize) -> Result<usize> {
    let cfg = &repo.config.journal;
    let mut lines: Vec<&str> = text.split('\n').collect();
    lines.pop(); // the last piece is either empty or a line still being written
    // a turn that is going on is completed by its own hooks
    let going_on =
        evs.iter().rev().map(|(_, e)| e.kind.as_str()).find(|k| matches!(*k, "prompt" | "stop" | "session.end"));
    if going_on == Some("prompt") {
        let asks = |l: &&str| serde_json::from_str(l).is_ok_and(|j| crate::transcripts::is_prompt_line(&j));
        lines.truncate(lines.iter().rposition(asks).unwrap_or(0));
    }
    let ids: HashSet<&str> = evs.iter().filter_map(|(_, e)| e.id.as_deref()).collect();
    let journaled = texts_of(evs);
    // the journal has texts as they are after masking
    let red = if cfg.redact { Some(Redactor::new(&cfg.redact_patterns)?) } else { None };
    let mut known = journaled.clone();
    let steps = lines.iter().skip(start).flat_map(|l| line_steps(cfg, l, &mut known)).collect::<Vec<_>>();
    let there = |id: &str, r: &Rec| {
        let t = r.data["prompt"].as_str().or(r.data["text"].as_str()).unwrap_or_default();
        ids.contains(id) || red.as_ref().is_some_and(|red| journaled.contains(red.redact(t).trim()))
    };
    Ok(steps.iter().filter(|(id, r)| !there(id, r)).count())
}

/// Every line is recorded before anything says that it was read: a process killed in between leaves it to the next one,
/// which finds by the contents what the journal has already.
fn read_transcript(repo: &Repo, session: &str, path: Option<&Path>, what: Reading) -> Result<Imported> {
    let cfg = repo.config.journal.clone();
    // a late flush may come after the configuration changed: what is left of the transcript belongs to the
    // session's own journal source or nowhere
    let session = &journal::bind_session(repo, session)?;
    let bare = journal_store::split(session).1;
    let lock = Lock::acquire(repo.spruce_dir()?.join(format!("journal-{bare}.flush.lock")), || {
        if matches!(what, Reading::Whole) {
            crate::safe::say(&format!("waiting: another process is importing the transcript of session {bare}"));
        }
    })?;
    let mut read = Imported { added: 0, refused: None, upto: None, _lock: lock };
    let st = journal::load_state(repo, session);
    let Some(path) = path.map(Path::to_path_buf).or_else(|| st.transcript.map(PathBuf::from)) else {
        return Ok(read);
    };
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(read) };
    let mut lines: Vec<&str> = text.split('\n').collect();
    lines.pop(); // the last piece is either empty or a line still being written
    let start = match what {
        Reading::New | Reading::Before(_) if st.transcript_lines <= lines.len() => st.transcript_lines,
        _ => 0,
    };
    let mut known = texts_of(&so_far(repo, session).unwrap_or_default());
    if let Reading::Before(s) = what {
        known.insert(s.trim().to_string());
    }
    let mut add = |id: &str, r: Rec| {
        let done = record_step(repo, StepId::Unseen(id), session, AGENT, r).and_then(StepOutcome::kept);
        put_off(done.map(|()| 1), &mut read.refused)
    };
    for line in &lines[start..] {
        for (id, r) in line_steps(&cfg, line, &mut known) {
            read.added += add(&id, r)?;
        }
    }
    read.added += crate::transcripts::import_transcript(repo, session, &lines, start)?;
    read.upto = Some((path, lines.len()));
    Ok(read)
}

/// One import of a session's transcript at a time (hooks, the late flush and `journal resync` can overlap). The lock is
/// the kernel's, on a file: it ends with the process, in whatever way that ends.
pub(crate) struct Lock {
    path: PathBuf,
    _file: File,
}

impl Lock {
    /// Waits for ten seconds at most; `waiting` is called when there is something to wait for.
    pub(crate) fn acquire(path: PathBuf, waiting: impl FnOnce()) -> Result<Lock> {
        let mut waiting = Some(waiting);
        for _ in 0..500 {
            let file = OpenOptions::new().write(true).create(true).truncate(false).open(&path)?;
            if locked(&file) {
                // the one before deletes the file when it is done: this one may be no more than its remains
                let id = |m: std::io::Result<std::fs::Metadata>| m.ok().map(|m| (m.dev(), m.ino()));
                if id(file.metadata()) == id(std::fs::symlink_metadata(&path)) {
                    return Ok(Lock { path, _file: file });
                }
                continue;
            }
            if let Some(f) = waiting.take() {
                f();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(Error::new(spruce_vcs_core::error::LOCKED, "locked", format!("journal is locked: {}", path.display())))
    }
}

/// Take the kernel's lock on `file` without waiting; false when another process has it. On a file system without locks
/// everybody gets it: what the journal has already is still known by its contents.
fn locked(file: &File) -> bool {
    // SAFETY: the descriptor is open as long as `file` is borrowed
    let got = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    got || std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock
}

impl Drop for Lock {
    fn drop(&mut self) {
        // (the file is still locked)
        let _ = std::fs::remove_file(&self.path);
    }
}
