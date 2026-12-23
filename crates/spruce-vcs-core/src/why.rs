//! `spruce why`: from a line of code back to the agent step that wrote it and the prompt behind that step.
//!
//! blame → commit → task branch (the trailers of the commit or of the merge that landed it, branch metadata, or the
//! current branch) → the branch's journal sessions → the first working-tree snapshot that contains the line → that
//! step and the prompt before it.

use crate::error::{Error, Result, USAGE};
use crate::journal::{self, Event};
use crate::journal_store as store;
use crate::journal_summary::{self as summary, Pruned, windows};
use crate::meta::BranchMeta;
use crate::output::Out;
use crate::repo::Repo;
use crate::util::{one_line, short, ts_ms};
use serde_json::{Value, json};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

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
    /// How the branch was found: `commit`, `merge`, `metadata` or `current_branch`; None with no branch.
    pub branch_from: Option<String>,
    /// The merge commit that brought the line's commit onto main, when it landed by a merge.
    pub merge_commit: Option<String>,
    pub step: Option<Step>,
}

#[derive(Debug)]
pub struct Task {
    pub commit: String,
    pub title: String,
    pub branch: Option<String>,
    /// How the branch was found (see [`LineOrigin::branch_from`]).
    pub branch_from: Option<String>,
    pub merge_commit: Option<String>,
    pub time: String,
    pub prompts: Vec<(String, Event)>,
}

fn prompt_text(e: &Event) -> String {
    e.data["prompt"].as_str().unwrap_or(&e.summary).to_string()
}

/// Where a commit's task came from: its branch, journal sessions and how the branch was found.
struct TaskOf {
    branch: Option<String>,
    sessions: Vec<String>,
    /// The commit's own subject.
    title: String,
    /// `commit`, `merge`, `metadata` or `current_branch`; None when there is no branch.
    from: Option<&'static str>,
    /// The merge commit that brought the commit onto main, when it landed by a merge.
    merge: Option<String>,
}

/// `Spruce-Branch`, `Spruce-Journal` and the subject of a commit, for [`parse_trailers`].
const TRAILERS: &str = "%(trailers:key=Spruce-Branch,valueonly,separator=)%x1f%(trailers:key=Spruce-Journal,valueonly,separator=%x2C)%x1f%s";

type Trailers = (Option<String>, Vec<String>, String);

fn parse_trailers(out: &str) -> Trailers {
    let mut f = out.split('\x1f');
    let branch = f.next().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let sessions: Vec<String> =
        f.next().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    let title = f.next().unwrap_or("").trim().to_string();
    (branch, sessions, title)
}

fn trailers(repo: &Repo, commit: &str) -> Trailers {
    parse_trailers(&repo.git.run(&["log", "-1", &format!("--format={TRAILERS}"), commit]).unwrap_or_default())
}

/// The merge commit on main's first-parent chain that brought `commit` in, or None when `commit` sits on that chain
/// itself (a squash landing or a direct commit). Asks git; [`Graph::landing_merge`] is the same from memory.
///
/// That is the oldest commit of main's first-parent chain that descends from `commit`. Git's own
/// `--first-parent --ancestry-path` follows first-parent edges only, so it misses a commit that came in through a
/// merge's second parent: the two lists are walked apart and intersected.
fn landing_merge(repo: &Repo, commit: &str, main: &str) -> Option<String> {
    let range = format!("{commit}..{main}");
    let descendants = repo.git.run(&["rev-list", "--ancestry-path", &range]).ok()?;
    let descendants: HashSet<&str> = descendants.lines().map(str::trim).collect();
    let chain = repo.git.run(&["rev-list", "--first-parent", &range]).ok()?;
    let m = chain.lines().map(str::trim).rfind(|l| descendants.contains(l))?.to_string();
    let first_parent = repo.git.rev(&format!("{m}^1"))?;
    (!(first_parent == commit || repo.git.is_ancestor(commit, &first_parent))).then_some(m)
}

/// The commits between some old commit and the heads that matter, in memory.
struct Graph {
    ids: Vec<String>,
    index: HashMap<String, usize>,
    first_parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
}

impl Graph {
    /// Everything `tips` reach but the ancestors of `oldest`: enough to tell what descends from `oldest`, or from a
    /// commit that descends from it (no path between two such commits leaves this part). One git process, which
    /// minds shallow boundaries as `merge-base` does. None: git failed (a commit on the way is missing).
    fn read(repo: &Repo, oldest: &str, tips: &[&str]) -> Option<Graph> {
        let mut input = format!("^{oldest}^@\n");
        for t in tips {
            input.push_str(t);
            input.push('\n');
        }
        let out = repo.git.run_input(&["rev-list", "--parents", "--stdin"], Some(input.as_bytes())).ok()?;
        Some(Graph::parse(&out))
    }

    /// Lines `commit parent...`; a parent with no line of its own is outside the graph.
    fn parse(out: &str) -> Graph {
        let ids: Vec<String> = out.lines().filter_map(|l| l.split(' ').next()).map(String::from).collect();
        let index: HashMap<String, usize> = ids.iter().enumerate().map(|(i, id)| (id.clone(), i)).collect();
        let mut first_parent = vec![None; ids.len()];
        let mut children = vec![vec![]; ids.len()];
        for (i, l) in out.lines().enumerate() {
            for (n, p) in l.split(' ').skip(1).enumerate() {
                let Some(&p) = index.get(p) else { continue };
                children[p].push(i);
                if n == 0 {
                    first_parent[i] = Some(p);
                }
            }
        }
        Graph { ids, index, first_parent, children }
    }

    /// For each commit of the graph, whether it is `commit` or descends from it.
    fn descendants(&self, commit: &str) -> Vec<bool> {
        let mut found = vec![false; self.ids.len()];
        let mut todo: Vec<usize> = self.index.get(commit).copied().into_iter().collect();
        while let Some(i) = todo.pop() {
            if !std::mem::replace(&mut found[i], true) {
                todo.extend(&self.children[i]);
            }
        }
        found
    }

    /// See the function [`landing_merge`]; `descendants`: those of `commit`.
    fn landing_merge(&self, descendants: &[bool], commit: &str, main: &str) -> Option<String> {
        let commit = *self.index.get(commit)?;
        let mut at = *self.index.get(main)?;
        if at == commit || !descendants[at] {
            return None;
        }
        // what descends from `commit` is the newest part of the chain, without gaps
        while let Some(p) = self.first_parent[at].filter(|&p| descendants[p]) {
            if p == commit {
                return None;
            }
            at = p;
        }
        Some(self.ids[at].clone())
    }
}

/// The head and the base of a branch record as commits (None: no such commit here).
type Ends = (Option<String>, Option<String>);

/// What finding the tasks of several commits needs, each part read once, when it is first needed.
struct Finder<'a> {
    repo: &'a Repo,
    /// The commits asked about are this one and descendants of it.
    oldest: String,
    main: OnceCell<Option<String>>,
    current: OnceCell<Option<String>>,
    records: OnceCell<Vec<BranchMeta>>,
    ends: OnceCell<Vec<Ends>>,
    graph: OnceCell<Option<Graph>>,
    merges: RefCell<HashMap<String, Trailers>>,
    journals: OnceCell<Vec<(String, journal::Events)>>,
}

impl<'a> Finder<'a> {
    fn new(repo: &'a Repo, oldest: &str) -> Finder<'a> {
        Finder {
            repo,
            oldest: oldest.to_string(),
            main: OnceCell::new(),
            current: OnceCell::new(),
            records: OnceCell::new(),
            ends: OnceCell::new(),
            graph: OnceCell::new(),
            merges: RefCell::default(),
            journals: OnceCell::new(),
        }
    }

    fn main(&self) -> Option<&str> {
        self.main.get_or_init(|| self.repo.main_head()).as_deref()
    }

    /// The current branch, when it is not main.
    fn current(&self) -> Option<&String> {
        self.current.get_or_init(|| self.repo.current_branch().filter(|b| *b != self.repo.main)).as_ref()
    }

    fn records(&self) -> &[BranchMeta] {
        self.records.get_or_init(|| {
            let metas = crate::meta::list(&self.repo.git).unwrap_or_default();
            metas.into_iter().map(|(m, _)| m).collect()
        })
    }

    /// The ends of each of [`Finder::records`].
    fn ends(&self) -> &[Ends] {
        self.ends.get_or_init(|| {
            let git = &self.repo.git;
            let names: Vec<&str> = self.records().iter().flat_map(|m| [m.head.as_str(), m.base.as_str()]).collect();
            let ids = git.revs(&names).unwrap_or_else(|_| names.iter().map(|n| git.rev(n)).collect());
            ids.chunks(2).map(|e| (e[0].clone(), e[1].clone())).collect()
        })
    }

    fn graph(&self) -> Option<&Graph> {
        self.graph
            .get_or_init(|| {
                let of_branches = self.ends().iter().flat_map(|(head, base)| [head.as_deref(), base.as_deref()]);
                let mut tips: Vec<&str> = of_branches.chain([self.main()]).flatten().collect();
                tips.sort_unstable();
                tips.dedup();
                Graph::read(self.repo, &self.oldest, &tips)
            })
            .as_ref()
    }

    fn merge_trailers(&self, merge: &str) -> Trailers {
        self.merges.borrow_mut().entry(merge.to_string()).or_insert_with(|| trailers(self.repo, merge)).clone()
    }

    /// The sessions that worked on `branch`, `known` ones (of the trailers) first.
    fn sessions_of(&self, branch: &str, known: Vec<String>) -> Vec<String> {
        let repo = self.repo;
        let on_branch = || {
            let all = self.journals.get_or_init(|| journal::all_events(repo).unwrap_or_default());
            journal::sessions_on(all, branch)
        };
        if known.is_empty() {
            return on_branch();
        }
        if store::only_project(repo) {
            return known;
        }
        // trailers name sessions of the project's own journal, and only those: the others that worked on the branch too
        let mut all: Vec<String> = known
            .into_iter()
            .map(|s| if store::locate(repo, &s).is_err() { format!("{}:{s}", store::NORMAL) } else { s })
            .collect();
        all.extend(on_branch().into_iter().filter(|s| store::source_of(repo, s) != store::NORMAL));
        all
    }

    /// The prompts of `session` behind `branch`, from the journals read for [`Finder::sessions_of`] when it is there.
    fn prompts(&self, session: &str, branch: &str) -> Vec<Event> {
        match self.journals.get().and_then(|all| all.iter().find(|(s, _)| s == session)) {
            Some((_, events)) => journal::prompts_in(self.repo, events, branch),
            None => journal::prompts_of_branch(self.repo, session, branch),
        }
    }

    /// Branch and journal sessions a commit belongs to, given its own trailers.
    fn task_of(&self, commit: &str, (branch, sessions, title): Trailers) -> TaskOf {
        if branch.is_some() {
            return TaskOf { branch, sessions, title, from: Some("commit"), merge: None };
        }
        let graph = self.graph().map(|g| (g, g.descendants(commit)));
        // whether `commit` is `id` or an ancestor of it
        let within = |id: &str| {
            id == commit
                || match &graph {
                    Some((g, descendants)) => g.index.get(id).is_some_and(|&i| descendants[i]),
                    None => self.repo.git.is_ancestor(commit, id),
                }
        };
        // the branch `n` has `commit` in its base..head
        let holds = |n: usize| {
            let (head, base) = &self.ends()[n];
            head.as_deref().is_some_and(within) && !base.as_deref().is_some_and(within)
        };
        let records = self.records();
        if let Some(main) = self.main().filter(|m| within(m)) {
            // landed by a merge: the trailers sit on the merge commit
            let merge = match &graph {
                Some((g, descendants)) => g.landing_merge(descendants, commit, main),
                None => landing_merge(self.repo, commit, main),
            };
            if let Some(m) = &merge {
                let (b, s, _) = self.merge_trailers(m);
                if b.is_some() {
                    return TaskOf { branch: b, sessions: s, title, from: Some("merge"), merge };
                }
            }
            // no trailers: the branch recorded as landed by that commit, else a landed branch whose base..head holds it
            let landing = merge.as_deref().unwrap_or(commit);
            let is_landing = |ma: &str| !ma.is_empty() && (ma == landing || landing.starts_with(ma));
            let found = records.iter().find(|m| m.merged_as.as_deref().is_some_and(is_landing)).or_else(|| {
                (0..records.len()).find(|&n| records[n].merged_as.is_some() && holds(n)).map(|n| &records[n])
            });
            return match found {
                Some(m) => TaskOf { branch: Some(m.name.clone()), sessions, title, from: Some("metadata"), merge },
                None => TaskOf { branch: None, sessions, title, from: None, merge },
            };
        }
        // a checkpoint: the task branch whose base..head holds it (the current branch first)
        let current = self.current();
        let mut order: Vec<usize> = (0..records.len()).collect();
        order.sort_by_key(|&n| Some(&records[n].name) != current);
        match order.into_iter().find(|&n| holds(n)) {
            Some(n) => {
                let branch = Some(records[n].name.clone());
                TaskOf { branch, sessions, title, from: Some("metadata"), merge: None }
            }
            None => {
                let from = current.is_some().then_some("current_branch");
                TaskOf { branch: current.cloned(), sessions, title, from, merge: None }
            }
        }
    }
}

/// `path` in the snapshot of each step (empty: not there).
fn files_of(repo: &Repo, steps: &[(String, Event)], path: &str) -> Vec<String> {
    let mut out = vec![String::new(); steps.len()];
    let mut by_source: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
    let mut source: std::collections::HashMap<&str, String> = Default::default();
    for (i, (s, _)) in steps.iter().enumerate() {
        let src = source.entry(s).or_insert_with(|| store::source_of(repo, s)).clone();
        by_source.entry(src).or_default().push(i);
    }
    for (src, at) in by_source {
        let snaps: Vec<&str> = at.iter().map(|&i| steps[i].1.snapshot.as_deref().unwrap_or("")).collect();
        let found = store::by_id(repo, &src).and_then(|s| s.read_path(repo, &snaps, path)).unwrap_or_default();
        for (i, b) in at.into_iter().zip(found) {
            out[i] = b.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        }
    }
    out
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

/// The steps of pruned sessions on `branch` (None: outside any task) that wrote lines of `path`, as far as is known.
fn pruned_steps(repo: &Repo, branch: Option<&str>, path: &str) -> Vec<(Pruned, summary::Step)> {
    let mut found = vec![];
    for p in summary::all(repo).into_iter().filter(|p| branch.is_none_or(|b| p.on(b))) {
        for s in p.lines(repo).into_iter().flat_map(|l| l.steps) {
            if s.branch.as_deref() == branch && s.files.contains_key(path) {
                found.push((p.clone(), s));
            }
        }
    }
    found.sort_by_key(|(_, s)| (ts_ms(&s.time), s.seq));
    found
}

/// A step of a pruned session, with what is known of it. Its [`details_removed`].
fn removed(repo: &Repo, p: &Pruned, s: &summary::Step) -> Step {
    let session = p.name(repo);
    let event = Event {
        format: journal::FORMAT,
        seq: s.seq,
        time: s.time.clone(),
        session: session.clone(),
        agent: s.agent.clone(),
        branch: s.branch.clone(),
        kind: s.kind.clone(),
        summary: format!("{} (details removed by journal prune)", s.tool.as_deref().unwrap_or(&s.kind)),
        data: json!({ "tool": s.tool, "source": p.source, REMOVED: true }),
        snapshot: None,
        tree: None,
        changed: true,
        keep: false,
        id: None,
    };
    Step { session, event, prompt: None }
}

const REMOVED: &str = "details_removed";

/// The journal of this step was pruned: which step it was is known, and not what it did or what prompt was behind it.
/// There is nothing to show under its number.
pub fn details_removed(e: &Event) -> bool {
    e.data[REMOVED] == true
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

    let finder = Finder::new(repo, &sha);
    let TaskOf { branch, sessions, title, from, merge } = if uncommitted {
        let branch = repo.current_branch().filter(|b| *b != repo.main);
        let from = branch.is_some().then_some("current_branch");
        TaskOf { branch, sessions: vec![], title: String::new(), from, merge: None }
    } else {
        finder.task_of(&sha, trailers(repo, &sha))
    };
    let content = match rev {
        Some(r) => repo.git.show_file(r, path).unwrap_or_default(),
        None => std::fs::read_to_string(repo.root.join(path)).unwrap_or_default(),
    };
    let lines: Vec<&str> = content.lines().collect();
    let mut step = None;
    let steps = match &branch {
        Some(b) => snapshot_steps(repo, &finder.sessions_of(b, sessions), Some(b)),
        // uncommitted edits outside a task branch: any session's steps outside branches
        None if uncommitted => {
            let all: Vec<String> = journal::sessions(repo).unwrap_or_default().into_iter().map(|(s, _)| s).collect();
            snapshot_steps(repo, &all, None)
        }
        None => vec![],
    };
    {
        let files = files_of(repo, &steps, &orig_path);
        let pruned = match branch.is_some() || uncommitted {
            true => pruned_steps(repo, branch.as_deref(), &orig_path),
            false => vec![],
        };
        for w in windows(&lines, &text, line) {
            let live = files.iter().position(|f| contains_window(f, &w)).map(|i| &steps[i]);
            let key = summary::key(&w);
            let gone = pruned.iter().find(|(_, s)| s.has(&orig_path, &key));
            // whichever was first; of a journal that is here again, the journal
            let before =
                |s: &summary::Step| live.is_none_or(|(_, e)| (ts_ms(&s.time), s.seq) < (ts_ms(&e.time), e.seq));
            step = match (gone.filter(|(_, s)| before(s)), live) {
                (Some((p, s)), _) => Some(removed(repo, p, s)),
                (None, Some((s, e))) => {
                    Some(Step { session: s.clone(), event: e.clone(), prompt: prompt_before(repo, s, e) })
                }
                (None, None) => continue,
            };
            break;
        }
    }
    Ok(LineOrigin {
        path: path.to_string(),
        line,
        text,
        commit: (!uncommitted).then_some(sha),
        title: (!title.is_empty()).then_some(title),
        branch,
        branch_from: from.map(String::from),
        merge_commit: merge,
        step,
    })
}

/// Tasks that changed `path`, newest first, with the prompts behind each.
pub fn file(repo: &Repo, rev: Option<&str>, path: &str, limit: usize) -> Result<Vec<Task>> {
    Ok(tasks_of_file(repo, rev, path, limit)?.0)
}

/// [`file`], with what was read on the way.
fn tasks_of_file<'a>(repo: &'a Repo, rev: Option<&str>, path: &str, limit: usize) -> Result<(Vec<Task>, Finder<'a>)> {
    let n = limit.to_string();
    let start = rev.map(String::from).or_else(|| repo.head()).unwrap_or_else(|| "HEAD".into());
    let format = format!("--format=%H%x1f%aI%x1f{TRAILERS}");
    let out = repo.git.run(&["log", "-z", "--first-parent", "-n", &n, &format, &start, "--", path])?;
    let commits: Vec<(&str, &str, Trailers)> = out
        .split('\0')
        .filter_map(|l| {
            let (sha, rest) = l.split_once('\x1f')?;
            let (time, rest) = rest.split_once('\x1f')?;
            Some((sha, time, parse_trailers(rest)))
        })
        .collect();
    // one first-parent chain, newest first: the last commit that names no branch is an ancestor of the others
    let oldest = commits.iter().rfind(|(_, _, (branch, ..))| branch.is_none()).map_or("", |(sha, ..)| sha);
    let finder = Finder::new(repo, oldest);
    let mut tasks = vec![];
    for (sha, time, own) in commits {
        let TaskOf { branch, sessions, title, from, merge } = finder.task_of(sha, own);
        let mut prompts = vec![];
        if let Some(b) = &branch {
            for s in finder.sessions_of(b, sessions) {
                for e in finder.prompts(&s, b) {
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
        tasks.push(Task {
            commit: sha.to_string(),
            title,
            branch,
            branch_from: from.map(String::from),
            merge_commit: merge,
            time: time.to_string(),
            prompts,
        });
    }
    Ok((tasks, finder))
}

/// What a step did, in words: the tool's own description when it has one (Bash), else the summary.
pub fn step_label(e: &Event) -> String {
    match e.data["input"]["description"].as_str().filter(|d| !d.is_empty()) {
        Some(d) => format!("{} · {d}", e.data["tool"].as_str().unwrap_or(&e.kind)),
        None => e.summary.clone(),
    }
}

/// `, via merge abc1234` / `, from branch metadata`: how a task branch was found, when it is not the obvious way.
pub fn via(branch_from: &Option<String>, merge_commit: &Option<String>) -> String {
    match (branch_from.as_deref(), merge_commit) {
        (Some("merge"), Some(m)) => format!(", via merge {}", short(m)),
        (Some("metadata"), _) => ", from branch metadata".into(),
        _ => String::new(),
    }
}

fn step_json(repo: &Repo, s: &Step) -> Value {
    let source = s.event.data["source"].as_str().filter(|_| details_removed(&s.event)).map(String::from);
    json!({
        "session": s.session, "source": source.unwrap_or_else(|| store::source_of(repo, &s.session)),
        "seq": s.event.seq, "time": s.event.time, "type": s.event.kind,
        "summary": s.event.summary, "details_removed": details_removed(&s.event),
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
                    o.branch
                        .as_ref()
                        .map(|b| format!("  (task {b}{})", via(&o.branch_from, &o.merge_commit)))
                        .unwrap_or_default()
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
                        store::short_id(&s.session),
                        s.event.time.get(..16).unwrap_or(&s.event.time).replace('T', " ")
                    ));
                    if let Some(p) = &s.prompt {
                        h.push(format!("  prompt  #{} {}", p.seq, one_line(&prompt_text(p), 100)));
                    }
                    if details_removed(&s.event) {
                        h.push(
                            "          the journal of this session was pruned: its prompts and steps are gone".into(),
                        );
                    } else {
                        out_next.push(format!("spruce journal show {} --session {}", s.event.seq, s.session));
                        out_next.push(format!("spruce journal diff {} --session {}", s.event.seq, s.session));
                    }
                }
                None if o.branch.is_some() || o.commit.is_none() => {
                    h.push("  step    not found in the journal (written by hand?)".into())
                }
                None => h.push("  step    no agent journal for this commit".into()),
            }
            let pruned = o.branch.as_deref().map(|b| summary::gone(repo, Some(b))).unwrap_or_default();
            if o.step.is_none() && !pruned.is_empty() {
                h.push(format!(
                    "          {} session(s) of this task were pruned: the step may be in one",
                    pruned.len()
                ));
            }
            // the task's PR and what reviewers said on this line
            let pr = o.branch.as_deref().and_then(|b| crate::pr::of_task(repo, b));
            let pr_comments = match &pr {
                Some((_, Some(d))) => crate::pr::comments_on(d, &o.path, o.line),
                _ => vec![],
            };
            if let Some((p, _)) = &pr {
                h.push(format!("  pr      {} {}", p.key(), p.url));
            }
            for c in &pr_comments {
                h.push(format!("  review  @{}: {}", c.author, one_line(&c.body, 90)));
            }
            let data = json!({
                "path": o.path, "line": o.line, "text": o.text, "commit": o.commit, "title": o.title,
                "branch": o.branch, "branch_from": o.branch_from, "merge_commit": o.merge_commit, "step": o.step.as_ref().map(|s| step_json(repo, s)),
                "pr": pr.as_ref().map(|(p, _)| p), "pr_comments": pr_comments,
                "pruned_sessions": pruned.iter().map(|p| p.json(repo)).collect::<Vec<_>>(),
            });
            let mut out = Out::new(h.join("\n"), data);
            for n in out_next {
                out = out.next(n);
            }
            Ok(out)
        }
        None => {
            let (tasks, finder) = tasks_of_file(repo, rev.as_deref(), &rel, 30)?;
            let prs = crate::pr::by_task_in(finder.records().iter());
            let pr_of = |t: &Task| t.branch.as_ref().and_then(|b| prs.get(b));
            let pruned = summary::gone(repo, None);
            let pruned_of = |t: &Task| -> Vec<&Pruned> {
                t.branch.as_deref().map_or(vec![], |b| pruned.iter().filter(|p| p.on(b)).collect())
            };
            let mut h = vec![];
            for t in &tasks {
                h.push(format!(
                    "{} {}  {}{}{}",
                    short(&t.commit),
                    t.time.get(..10).unwrap_or(""),
                    if t.title.is_empty() { "(checkpoints)" } else { &t.title },
                    t.branch.as_ref().map(|b| format!("  [{b}]")).unwrap_or_default(),
                    pr_of(t).map(|p| format!("  {} {}", p.key(), p.url)).unwrap_or_default()
                ));
                for (_, p) in &t.prompts {
                    h.push(format!("    › {}", one_line(&prompt_text(p), 100)));
                }
                if !pruned_of(t).is_empty() {
                    h.push(format!("    ({} session(s) pruned: their prompts are gone)", pruned_of(t).len()));
                }
            }
            if h.is_empty() {
                h.push(format!("no history for {rel}"));
            }
            let rows: Vec<Value> = tasks
                .iter()
                .map(|t| {
                    json!({ "commit": t.commit, "title": t.title, "branch": t.branch, "branch_from": t.branch_from,
                            "merge_commit": t.merge_commit, "time": t.time, "pr": pr_of(t),
                            "pruned_sessions": pruned_of(t).iter().map(|p| p.json(repo)).collect::<Vec<_>>(),
                            "prompts": t.prompts.iter().map(|(s, p)| json!({ "session": s, "source": store::source_of(repo, s), "seq": p.seq, "time": p.time, "text": prompt_text(p) })).collect::<Vec<_>>() })
                })
                .collect();
            let listed: Vec<&crate::pr::PrRef> = tasks.iter().filter_map(pr_of).fold(vec![], |mut v, p| {
                if !v.contains(&p) {
                    v.push(p);
                }
                v
            });
            Ok(Out::new(h.join("\n"), json!({ "path": rel, "tasks": rows, "prs": listed }))
                .next(format!("spruce why {rel}:<line>")))
        }
    }
}

#[cfg(test)]
#[path = "why_tests.rs"]
mod tests;
