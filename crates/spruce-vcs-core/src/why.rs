//! `spruce why`: from a line of code back to the agent step that wrote it and the prompt behind that step.
//!
//! blame → commit → task branch (the squash commit's trailers, or the current branch) → the branch's journal
//! sessions → the first working-tree snapshot that contains the line → that step and the prompt before it.

use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Event};
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{one_line, short, ts_ms};
use serde_json::{Value, json};

#[derive(Clone, Debug, serde::Serialize)]
pub struct Step {
    pub session: String,
    pub event: Event,
    pub prompt: Option<Event>,
}

#[derive(Debug, serde::Serialize)]
pub struct LineOrigin {
    pub path: String,
    pub line: usize,
    pub text: String,
    /// None: the line is not committed yet
    pub commit: Option<String>,
    pub title: Option<String>,
    pub branch: Option<String>,
    pub step: Option<Step>,
}

#[derive(Debug)]
pub struct Task {
    pub commit: String,
    pub title: String,
    pub branch: Option<String>,
    pub time: String,
    pub prompts: Vec<(String, Event)>,
}

fn prompt_text(e: &Event) -> String {
    e.data["prompt"].as_str().unwrap_or(&e.summary).to_string()
}

/// Branch and journal sessions a commit belongs to.
fn task_of(repo: &Repo, commit: &str) -> (Option<String>, Vec<String>, String) {
    let fmt = "%(trailers:key=Spruce-Branch,valueonly,separator=)%x1f%(trailers:key=Spruce-Journal,valueonly,separator=%x2C)%x1f%s";
    let out = repo.git.run(&["log", "-1", &format!("--format={fmt}"), commit]).unwrap_or_default();
    let mut f = out.split('\x1f');
    let branch = f.next().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let sessions: Vec<String> =
        f.next().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    let title = f.next().unwrap_or("").trim().to_string();
    if branch.is_some() {
        return (branch, sessions, title);
    }
    // a checkpoint: the task branch whose base..head holds it (the current branch first)
    let on_main = repo.main_head().is_some_and(|m| m == commit || repo.git.is_ancestor(commit, &m));
    if on_main {
        return (None, sessions, title);
    }
    let holds = |head: &str, base: &str| {
        (head == commit || repo.git.is_ancestor(commit, head))
            && !(base == commit || repo.git.is_ancestor(commit, base))
    };
    let current = repo.current_branch().filter(|b| *b != repo.main);
    let mut metas = crate::meta::list(&repo.git).unwrap_or_default();
    metas.sort_by_key(|(m, _)| Some(&m.name) != current.as_ref());
    let branch = metas.into_iter().map(|(m, _)| m).find(|m| holds(&m.head, &m.base)).map(|m| m.name).or(current);
    (branch, sessions, title)
}

fn sessions_of(repo: &Repo, branch: &str, known: Vec<String>) -> Vec<String> {
    if known.is_empty() { journal::sessions_for_branch(repo, branch).unwrap_or_default() } else { known }
}

/// Steps with snapshots on `branch` (None: outside any task branch), oldest first.
fn snapshot_steps(repo: &Repo, sessions: &[String], branch: Option<&str>) -> Vec<(String, Event)> {
    let mut steps = vec![];
    for s in sessions {
        for (_, e) in journal::read_events(repo, s).unwrap_or_default() {
            let on = e.branch.as_deref().filter(|b| *b != repo.main);
            if e.snapshot.is_some() && on == branch {
                steps.push((s.clone(), e));
            }
        }
    }
    steps.sort_by_key(|(_, e)| (ts_ms(&e.time), e.seq));
    steps
}

fn prompt_before(repo: &Repo, session: &str, e: &Event) -> Option<Event> {
    let evs = journal::read_events(repo, session).ok()?;
    let at = (ts_ms(&e.time), e.seq);
    evs.into_iter()
        .map(|(_, p)| p)
        .filter(|p| journal::is_user_prompt(p) && (ts_ms(&p.time), p.seq) <= at)
        .max_by_key(|p| (ts_ms(&p.time), p.seq))
}

/// Lines `[n-k, n+k]` of `text` (1-based `n`), trimmed: short lines like `}` need context to be found.
fn window(lines: &[&str], n: usize, k: usize) -> Vec<String> {
    let lo = n.saturating_sub(1 + k);
    let hi = (n + k).min(lines.len());
    lines[lo..hi].iter().map(|l| l.trim().to_string()).collect()
}

fn contains_window(file: &str, w: &[String]) -> bool {
    let lines: Vec<String> = file.lines().map(|l| l.trim().to_string()).collect();
    !w.is_empty() && lines.windows(w.len()).any(|x| x == w)
}

/// Where line `line` of `path` came from. `rev`: a commit, or None for the working tree.
pub fn line(repo: &Repo, rev: Option<&str>, path: &str, line: usize) -> Result<LineOrigin> {
    // not on disk (outside a sparse worktree's cone, or deleted and not committed yet): the committed version
    let rev = match rev {
        None if !repo.root.join(path).exists() && repo.git.ok(&["cat-file", "-e", &format!("HEAD:{path}")]) => {
            Some("HEAD")
        }
        r => r,
    };
    let range = format!("{line},{line}");
    let mut args = vec!["blame", "--porcelain", "-L", &range];
    if let Some(r) = rev {
        args.push(r);
    }
    args.extend(["--", path]);
    let out = repo.git.run(&args).map_err(|e| {
        Error::new(USAGE, "no_such_line", format!("{path}:{line}: {}", e.message)).next(format!("spruce why {path}"))
    })?;
    let sha = out.split_whitespace().next().unwrap_or("").to_string();
    let orig_path =
        out.lines().find_map(|l| l.strip_prefix("filename ")).map(String::from).unwrap_or_else(|| path.to_string());
    let text = out.lines().find_map(|l| l.strip_prefix('\t')).unwrap_or("").to_string();
    let uncommitted = sha.chars().all(|c| c == '0');

    let (branch, sessions, title) = if uncommitted {
        (repo.current_branch().filter(|b| *b != repo.main), vec![], String::new())
    } else {
        task_of(repo, &sha)
    };
    let content = match rev {
        Some(r) => repo.git.show_file(r, path).unwrap_or_default(),
        None => std::fs::read_to_string(repo.root.join(path)).unwrap_or_default(),
    };
    let lines: Vec<&str> = content.lines().collect();
    let mut step = None;
    let steps = match &branch {
        Some(b) => snapshot_steps(repo, &sessions_of(repo, b, sessions), Some(b)),
        // uncommitted edits outside a task branch: any session's steps outside branches
        None if uncommitted => {
            let all: Vec<String> = journal::sessions(repo).unwrap_or_default().into_iter().map(|(s, _)| s).collect();
            snapshot_steps(repo, &all, None)
        }
        None => vec![],
    };
    {
        let specs: Vec<String> =
            steps.iter().map(|(_, e)| format!("{}:{orig_path}", e.snapshot.as_deref().unwrap_or(""))).collect();
        let files: Vec<String> = repo
            .git
            .read_many(&specs)
            .unwrap_or_default()
            .into_iter()
            .map(|b| b.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default())
            .collect();
        // the narrowest context that still identifies the line
        let short_line = text.trim().chars().filter(|c| c.is_alphanumeric()).count() < 6;
        let tries: Vec<Vec<String>> = if short_line {
            vec![window(&lines, line, 2), window(&lines, line, 1)]
        } else {
            vec![window(&lines, line, 0)]
        };
        'found: for w in tries {
            for (i, f) in files.iter().enumerate() {
                if contains_window(f, &w) {
                    let (s, e) = steps[i].clone();
                    let prompt = prompt_before(repo, &s, &e);
                    step = Some(Step { session: s, event: e, prompt });
                    break 'found;
                }
            }
        }
    }
    Ok(LineOrigin {
        path: path.to_string(),
        line,
        text,
        commit: (!uncommitted).then_some(sha),
        title: (!title.is_empty()).then_some(title),
        branch,
        step,
    })
}

/// Tasks that changed `path`, newest first, with the prompts behind each.
pub fn file(repo: &Repo, rev: Option<&str>, path: &str, limit: usize) -> Result<Vec<Task>> {
    let n = limit.to_string();
    let start = rev.map(String::from).or_else(|| repo.head()).unwrap_or_else(|| "HEAD".into());
    let out = repo.git.run(&["log", "--first-parent", "-n", &n, "--format=%H%x1f%aI", &start, "--", path])?;
    let mut tasks = vec![];
    for l in out.lines() {
        let Some((sha, time)) = l.split_once('\x1f') else { continue };
        let (branch, sessions, title) = task_of(repo, sha);
        let mut prompts = vec![];
        if let Some(b) = &branch {
            for s in sessions_of(repo, b, sessions) {
                for e in journal::prompts_of_branch(repo, &s, b) {
                    prompts.push((s.clone(), e));
                }
            }
        }
        prompts.sort_by_key(|(_, e)| (ts_ms(&e.time), e.seq));
        // checkpoints of the current branch collapse into one task
        if let Some(last) =
            tasks.last_mut().filter(|t: &&mut Task| t.branch.is_some() && t.branch == branch && t.title.is_empty())
        {
            last.commit = sha.to_string();
            continue;
        }
        tasks.push(Task { commit: sha.to_string(), title, branch, time: time.to_string(), prompts });
    }
    Ok(tasks)
}

/// What a step did, in words: the tool's own description when it has one (Bash), else the summary.
pub fn step_label(e: &Event) -> String {
    match e.data["input"]["description"].as_str().filter(|d| !d.is_empty()) {
        Some(d) => format!("{} · {d}", e.data["tool"].as_str().unwrap_or(&e.kind)),
        None => e.summary.clone(),
    }
}

fn sid(s: &str) -> &str {
    s.get(..8).unwrap_or(s)
}

fn step_json(s: &Step) -> Value {
    json!({
        "session": s.session, "seq": s.event.seq, "time": s.event.time, "type": s.event.kind,
        "summary": s.event.summary,
        "prompt": s.prompt.as_ref().map(|p| json!({ "seq": p.seq, "time": p.time, "text": prompt_text(p) })),
    })
}

/// `spruce why PATH[:LINE] [--line N]`
pub fn cmd(repo: &Repo, target: String, line_no: Option<usize>, rev: Option<String>) -> Result<Out> {
    let (path, n) = match (line_no, target.rsplit_once(':')) {
        (Some(n), _) => (target.clone(), Some(n)),
        (None, Some((p, l))) if l.parse::<usize>().is_ok() => (p.to_string(), l.parse().ok()),
        _ => (target.clone(), None),
    };
    // paths are relative to where the user is, git wants them relative to the root
    let abs = repo.cwd.join(&path);
    let rel = abs
        .canonicalize()
        .ok()
        .and_then(|a| a.strip_prefix(repo.root.canonicalize().ok()?).ok().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or(path.clone());
    match n {
        Some(n) => {
            let o = line(repo, rev.as_deref(), &rel, n)?;
            let mut h = vec![format!("{}:{}  {}", o.path, o.line, o.text.trim())];
            match &o.commit {
                Some(c) => h.push(format!(
                    "  commit  {} {}{}",
                    short(c),
                    o.title.as_deref().unwrap_or(""),
                    o.branch.as_ref().map(|b| format!("  (task {b})")).unwrap_or_default()
                )),
                None => h.push("  commit  not committed yet".into()),
            }
            let mut out_next = vec![];
            match &o.step {
                Some(s) => {
                    h.push(format!(
                        "  step    #{} {}  (session {}, {})",
                        s.event.seq,
                        one_line(&step_label(&s.event), 70),
                        sid(&s.session),
                        s.event.time.get(..16).unwrap_or(&s.event.time).replace('T', " ")
                    ));
                    if let Some(p) = &s.prompt {
                        h.push(format!("  prompt  #{} {}", p.seq, one_line(&prompt_text(p), 100)));
                    }
                    out_next.push(format!("spruce journal show {} --session {}", s.event.seq, s.session));
                    out_next.push(format!("spruce journal diff {} --session {}", s.event.seq, s.session));
                }
                None if o.branch.is_some() || o.commit.is_none() => {
                    h.push("  step    not found in the journal (written by hand?)".into())
                }
                None => h.push("  step    no agent journal for this commit".into()),
            }
            let data = json!({
                "path": o.path, "line": o.line, "text": o.text, "commit": o.commit, "title": o.title,
                "branch": o.branch, "step": o.step.as_ref().map(step_json),
            });
            let mut out = Out::new(h.join("\n"), data);
            for n in out_next {
                out = out.next(n);
            }
            Ok(out)
        }
        None => {
            let tasks = file(repo, rev.as_deref(), &rel, 30)?;
            let mut h = vec![];
            for t in &tasks {
                h.push(format!(
                    "{} {}  {}{}",
                    short(&t.commit),
                    t.time.get(..10).unwrap_or(""),
                    if t.title.is_empty() { "(checkpoints)" } else { &t.title },
                    t.branch.as_ref().map(|b| format!("  [{b}]")).unwrap_or_default()
                ));
                for (_, p) in &t.prompts {
                    h.push(format!("    › {}", one_line(&prompt_text(p), 100)));
                }
            }
            if h.is_empty() {
                h.push(format!("no history for {rel}"));
            }
            let rows: Vec<Value> = tasks
                .iter()
                .map(|t| {
                    json!({ "commit": t.commit, "title": t.title, "branch": t.branch, "time": t.time,
                            "prompts": t.prompts.iter().map(|(s, p)| json!({ "session": s, "seq": p.seq, "time": p.time, "text": prompt_text(p) })).collect::<Vec<_>>() })
                })
                .collect();
            Ok(Out::new(h.join("\n"), json!({ "path": rel, "tasks": rows })).next(format!("spruce why {rel}:<line>")))
        }
    }
}
