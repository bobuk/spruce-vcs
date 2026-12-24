//! The operation log: every spruce operation that moves refs leaves an entry in `refs/spruce/oplog` (a commit
//! chain; each commit's tree holds `op.json`), so any of them can be looked at and undone (`spruce op undo`).
//!
//! One choke point records it: [`Repo::op`] runs an operation while `Repo::push` / `Repo::update_local` note
//! every compare-and-swap update they make, and `refs/heads/*` is compared before and after (for what plain git
//! moves: commits, new and deleted branches). Journal refs are not recorded: the journal has its own undo.
//! The log is local to the clone: it records what this clone did and is never pushed.

use crate::error::{CONFLICT, DIRTY, Error, LOCKED, Result, USAGE};
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::repo::{RefUpdate, Repo};
use crate::util::{now, short};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const REF: &str = "refs/spruce/oplog";
/// Format of `op.json` this build writes.
pub const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// A ref of this repository.
    Local,
    /// A ref on the remote (`refs/heads/x` there; mirrored here as `refs/remotes/<remote>/x`).
    Remote,
}

/// One ref an operation moved: `before`/`after` are commit ids, `None` = absent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct RefChange {
    #[serde(rename = "ref")]
    pub name: String,
    pub scope: Scope,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// One entry of the operation log.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Op {
    #[serde(default)]
    pub format: u32,
    /// 1, 2, 3, … in the order operations happened.
    pub seq: u64,
    pub op: String,
    /// The command line (or the library call's arguments).
    pub args: Vec<String>,
    /// `Name <email>` of whoever ran it.
    pub actor: String,
    pub time: String,
    /// The branch checked out when it ran.
    pub branch: Option<String>,
    pub refs: Vec<RefChange>,
    /// This operation undid operation N.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undoes: Option<u64>,
}

/// Add an update to the changes of an operation: the first `before` and the last `after` of a ref are kept.
pub(crate) fn note(list: &mut Vec<RefChange>, name: &str, scope: Scope, before: Option<String>, after: Option<String>) {
    match list.iter_mut().find(|c| c.name == name && c.scope == scope) {
        Some(c) => c.after = after,
        None => list.push(RefChange { name: name.to_string(), scope, before, after }),
    }
}

fn heads(repo: &Repo) -> Vec<(String, String)> {
    repo.git
        .run(&["for-each-ref", "--format=%(refname) %(objectname)", "refs/heads/"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(r, c)| (r.to_string(), c.to_string()))
        .collect()
}

/// The branch checked out (`Repo::current_branch`), read from the `HEAD` file when that settles it.
fn checked_out(repo: &Repo) -> Option<String> {
    head_branch_from_files(repo).unwrap_or_else(|| repo.current_branch())
}

/// `git symbolic-ref --short -q HEAD` from the files: `None` when only git can tell (another ref backend, a `HEAD`
/// outside `refs/heads/`, or a name another ref also answers to, which `--short` writes longer).
fn head_branch_from_files(repo: &Repo) -> Option<Option<String>> {
    repo.odb.as_ref()?;
    let files = crate::git::Files::new(&repo.git_dir, &repo.common_dir, repo.git.envs())?;
    let text = std::fs::read_to_string(repo.git_dir.join("HEAD")).ok()?;
    let text = text.trim_end();
    let Some(target) = text.strip_prefix("ref:") else {
        // detached at a commit
        return (text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())).then_some(None);
    };
    let name = target.trim().strip_prefix("refs/heads/").filter(|n| !n.is_empty())?;
    // git shortens only when no other rule of `rev-parse` names another ref with the short name
    for other in [format!("refs/{name}"), format!("refs/tags/{name}"), format!("refs/remotes/{name}")] {
        if files.ref_id(&other)?.is_some() {
            return None;
        }
    }
    if files.ref_id(&format!("refs/remotes/{name}/HEAD"))?.is_some()
        || repo.git_dir.join(name).exists()
        || repo.common_dir.join(name).exists()
    {
        return None;
    }
    Some(Some(name.to_string()))
}

impl Repo {
    /// Run an operation and record the refs it moved in the operation log (nothing is recorded when it moved
    /// none). Operations inside an operation are part of it. The entry is written even when `f` fails part way,
    /// so what it did can still be undone.
    pub fn op<T>(&self, name: &str, args: &[String], f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.op_with(name, args, None, true, f)
    }

    /// [`Repo::op`] for an operation that moves refs only through `Repo::push` / `Repo::update_local` (which note
    /// each change): `refs/heads/*` is not compared before and after, and the branch checked out is read after it
    /// (such an operation does not switch branches).
    pub(crate) fn op_noted<T>(&self, name: &str, args: &[String], f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.op_with(name, args, None, false, f)
    }

    pub(crate) fn op_with<T>(
        &self,
        name: &str,
        args: &[String],
        undoes: Option<u64>,
        scan: bool,
        f: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let outer = match self.recorder.lock() {
            Ok(mut r) if r.is_none() => {
                *r = Some(vec![]);
                true
            }
            _ => false,
        };
        if !outer {
            return f();
        }
        // what the log will say of it, before it does anything
        if let Err(e) = self.check_op(name, args) {
            if let Ok(mut r) = self.recorder.lock() {
                *r = None;
            }
            return Err(e);
        }
        let before = if scan { heads(self) } else { vec![] };
        let branch = if scan { Some(self.current_branch()) } else { None };
        let res = self.holding(f).map_err(|e| if self.is_safe() { crate::safe::scrub_error(e) } else { e });
        let mut changes = self.recorder.lock().ok().and_then(|mut r| r.take()).unwrap_or_default();
        if let Ok(mut s) = self.remote_seen.lock() {
            *s = None;
        }
        if scan {
            let after = heads(self);
            let get = |l: &[(String, String)], r: &str| l.iter().find(|(n, _)| n == r).map(|(_, c)| c.clone());
            let mut names: Vec<&String> = before.iter().chain(after.iter()).map(|(n, _)| n).collect();
            names.sort();
            names.dedup();
            for r in names {
                let (b, a) = (get(&before, r), get(&after, r));
                if b != a && !changes.iter().any(|c| &c.name == r && c.scope == Scope::Local) {
                    changes.push(RefChange { name: r.clone(), scope: Scope::Local, before: b, after: a });
                }
            }
        }
        changes.retain(|c| c.before != c.after);
        if !changes.is_empty() {
            let op = Op {
                format: FORMAT,
                seq: 0,
                op: name.to_string(),
                args: args.to_vec(),
                actor: self.identity_string(),
                time: now(),
                branch: branch.unwrap_or_else(|| checked_out(self)),
                refs: changes,
                undoes,
            };
            // the operation itself happened; a log that cannot be written must not turn it into a failure (safe
            // mode refusing the entry is one: nobody should think it was recorded)
            let logged = crate::safe::only_refusal(self.holding(|| append(self, op)));
            return res.and_then(|v| logged.map(|_| v));
        }
        res
    }

    /// Safe mode: the entry of an operation may be written.
    fn check_op(&self, name: &str, args: &[String]) -> Result<()> {
        let Some(g) = &self.guard else { return Ok(()) };
        let op = Op {
            format: FORMAT,
            seq: 0,
            op: name.to_string(),
            args: args.to_vec(),
            actor: self.identity_string(),
            time: now(),
            branch: checked_out(self),
            refs: vec![],
            undoes: None,
        };
        let mut batch = g.batch();
        batch.record("op.json", serde_json::to_string_pretty(&op)?.as_bytes());
        // `--name=value` or two arguments: what the caller typed, read as one line too
        batch.text("op.json#args", &args.join(" "));
        batch.done(name)
    }
}

fn append(repo: &Repo, mut op: Op) -> Result<Op> {
    for _ in 0..20 {
        // the tip and its entry: from the files, else one git process
        let found = repo.git.read_commit_files(REF, &["op.json"], &[])?;
        let tip = found.as_ref().map(|f| f.commit.clone());
        op.seq = match &found {
            Some(f) => {
                let last = f.files[0].as_ref().and_then(|(_, b)| serde_json::from_slice::<Op>(b).ok());
                last.map(|o| o.seq + 1).unwrap_or(1)
            }
            None => 1,
        };
        let text = serde_json::to_string_pretty(&op)?;
        repo.check_record("op.json", text.as_bytes(), "")?;
        let blob = repo.write_blob(text.as_bytes())?;
        let tree = repo.write_tree(&[("op.json".into(), blob)])?;
        let parents: Vec<String> = tip.iter().cloned().collect();
        let c = repo.write_commit(&tree, &parents, &format!("{} {}", op.seq, op.op))?;
        // the ref file directly when git would do nothing more (no reflog, no hook), else `git update-ref`
        let moved = match repo.git.set_spruce_refs(&[(REF, &c, tip.as_deref())]) {
            Some(r) => r.is_ok(),
            None => repo.git.run(&["update-ref", "-m", "spruce op", REF, &c, tip.as_deref().unwrap_or("")]).is_ok(),
        };
        if moved {
            return Ok(op);
        }
    }
    Err(Error::new(LOCKED, "busy", "the operation log keeps moving; try again"))
}

/// Operations, newest first (at most `limit`).
pub fn list(repo: &Repo, limit: Option<usize>) -> Result<Vec<Op>> {
    if repo.git.rev(REF).is_none() {
        return Ok(vec![]);
    }
    let mut args = vec!["rev-list".to_string(), "--first-parent".into()];
    if let Some(n) = limit {
        args.push(format!("--max-count={n}"));
    }
    args.push(REF.into());
    let commits = repo.git.run_owned(&args)?;
    let specs: Vec<String> = commits.lines().filter(|l| !l.is_empty()).map(|c| format!("{c}:op.json")).collect();
    let ops: Vec<Op> = repo
        .git
        .read_many(&specs)?
        .into_iter()
        .flatten()
        .filter_map(|b| serde_json::from_slice::<Op>(&b).ok())
        .collect();
    if let Some(o) = ops.iter().find(|o| o.format > FORMAT) {
        crate::util::check_format("operation log entry", &o.seq.to_string(), o.format, FORMAT)?;
    }
    Ok(ops)
}

/// Operation N.
pub fn get(repo: &Repo, n: u64) -> Result<Op> {
    list(repo, None)?
        .into_iter()
        .find(|o| o.seq == n)
        .ok_or_else(|| Error::new(USAGE, "unknown_op", format!("no operation {n}")).next("spruce op log"))
}

fn undone_by(all: &[Op], n: u64) -> Option<u64> {
    all.iter().find(|o| o.undoes == Some(n)).map(|o| o.seq)
}

fn op_json(o: &Op, all: &[Op]) -> Value {
    let mut v = serde_json::to_value(o).unwrap_or(json!({}));
    v["undone_by"] = json!(undone_by(all, o.seq));
    v["undoes"] = json!(o.undoes);
    v
}

/// What an operation did to a ref, in words.
fn change_line(c: &RefChange) -> String {
    let at = match c.scope {
        Scope::Local => "",
        Scope::Remote => " (remote)",
    };
    let s = |x: &Option<String>| x.as_deref().map(short).unwrap_or("-").to_string();
    let what = match (&c.before, &c.after) {
        (None, Some(_)) => "created",
        (Some(_), None) => "deleted",
        _ => "moved",
    };
    format!("{}{at} {what} {} → {}", c.name, s(&c.before), s(&c.after))
}

fn op_line(o: &Op, all: &[Op]) -> String {
    let time = o.time.get(..16).unwrap_or(&o.time).replace('T', " ");
    let mut l = format!("{:>4}  {time}  {:<8} {}", o.seq, o.op, o.args.join(" "));
    l.push_str(&format!("  ({} ref{})", o.refs.len(), if o.refs.len() == 1 { "" } else { "s" }));
    if let Some(n) = o.undoes {
        l.push_str(&format!("  undoes {n}"));
    }
    if let Some(n) = undone_by(all, o.seq) {
        l.push_str(&format!("  [undone by {n}]"));
    }
    l
}

/// `spruce op log`.
pub fn log_cmd(repo: &Repo, n: Option<usize>) -> Result<Out> {
    let all = list(repo, None)?;
    let shown: Vec<&Op> = all.iter().take(n.unwrap_or(20)).collect();
    let human = if shown.is_empty() {
        "no operations recorded yet".to_string()
    } else {
        shown.iter().map(|o| op_line(o, &all)).collect::<Vec<_>>().join("\n")
    };
    let out = Out::new(human, json!({ "ops": shown.iter().map(|o| op_json(o, &all)).collect::<Vec<_>>() }));
    Ok(if shown.is_empty() { out } else { out.next("spruce op show <N>").next("spruce op undo [<N>]") })
}

/// `spruce op show N`.
pub fn show_cmd(repo: &Repo, n: u64) -> Result<Out> {
    let all = list(repo, None)?;
    let o = all
        .iter()
        .find(|o| o.seq == n)
        .ok_or_else(|| Error::new(USAGE, "unknown_op", format!("no operation {n}")).next("spruce op log"))?;
    let mut human = format!(
        "operation {} — {} {}\nby {} at {}{}\n",
        o.seq,
        o.op,
        o.args.join(" "),
        o.actor,
        o.time,
        o.branch.as_ref().map(|b| format!(", on {b}")).unwrap_or_default()
    );
    if let Some(u) = o.undoes {
        human.push_str(&format!("undoes operation {u}\n"));
    }
    if let Some(u) = undone_by(&all, o.seq) {
        human.push_str(&format!("undone by operation {u}\n"));
    }
    for c in &o.refs {
        human.push_str(&format!("  {}\n", change_line(c)));
    }
    let out = Out::new(human, json!({ "op": op_json(o, &all) }));
    Ok(if undone_by(&all, o.seq).is_none() { out.next(format!("spruce op undo {n}")) } else { out })
}

/// The value a recorded ref has now (remote refs: their local mirror, after a fetch).
fn current(repo: &Repo, c: &RefChange) -> Option<String> {
    match c.scope {
        Scope::Local => repo.git.rev(&c.name),
        Scope::Remote => repo.git.rev(&repo.local_ref_for(&c.name)),
    }
}

/// Worktree where a local branch is checked out, if any.
pub(crate) fn checked_out_in(repo: &Repo, refname: &str) -> Option<std::path::PathBuf> {
    let out = repo.git.run(&["worktree", "list", "--porcelain"]).ok()?;
    let mut path = None;
    for l in out.lines() {
        if let Some(p) = l.strip_prefix("worktree ") {
            path = Some(std::path::PathBuf::from(p));
        } else if l.strip_prefix("branch ") == Some(refname) {
            return path;
        }
    }
    None
}

/// `spruce op undo [N]`: put every ref operation N moved back where it was. Refuses when one of them moved since
/// (`force`: local refs are put back anyway). Main on the remote is never rewound: its change is undone by landing a
/// revert, and a branch that operation landed is reopened.
pub fn undo(repo: &Repo, n: Option<u64>, force: bool) -> Result<Out> {
    undo_with(repo, n, force, None)
}

/// [`undo`]; `gh`: what spruce said on GitHub about a landing that this takes back is corrected right away.
pub fn undo_with(repo: &Repo, n: Option<u64>, force: bool, gh: Option<&crate::pr::Gh>) -> Result<Out> {
    // (what safe mode asks before is part of the publication)
    let _publication = repo.publication();
    let all = list(repo, None)?;
    let target =
        match n {
            Some(n) => all
                .iter()
                .find(|o| o.seq == n)
                .cloned()
                .ok_or_else(|| Error::new(USAGE, "unknown_op", format!("no operation {n}")).next("spruce op log"))?,
            None => all.iter().find(|o| o.undoes.is_none() && undone_by(&all, o.seq).is_none()).cloned().ok_or_else(
                || Error::new(USAGE, "nothing_to_undo", "no operation left to undo").next("spruce op log"),
            )?,
        };
    if let Some(by) = undone_by(&all, target.seq) {
        return Err(Error::new(USAGE, "already_undone", format!("operation {} was undone by {by}", target.seq))
            .next(format!("spruce op undo {by}   # redo it")));
    }
    let _ = repo.fetch_soft()?;
    let main_remote = format!("refs/heads/{}", repo.main);
    let main_change = target
        .refs
        .iter()
        .find(|c| c.scope == Scope::Remote && c.name == main_remote && !repo.is_local_main())
        .cloned();
    // that a landing reverted another task stays in that task's record: main keeps both commits
    let mut target = target;
    if let Some(by) = main_change.as_ref().and_then(|c| c.after.as_deref()) {
        target.refs.retain(|c| {
            let sides = c.before.as_deref().zip(c.after.as_deref());
            let noted = |(b, a): (&str, &str)| crate::ops::revert::is_note(repo, b, a, by);
            !(c.name.starts_with("refs/spruce/branches/") && sides.is_some_and(noted))
        });
    }
    // every ref must still be where the operation left it
    let moved: Vec<String> = target
        .refs
        .iter()
        .filter(|c| Some(*c) != main_change.as_ref())
        .filter(|c| current(repo, c) != c.after)
        .filter(|c| !(force && c.scope == Scope::Local))
        .map(|c| {
            format!(
                "{}{} is at {}, the operation left it at {}",
                c.name,
                if c.scope == Scope::Remote { " (remote)" } else { "" },
                current(repo, c).as_deref().map(short).unwrap_or("nothing"),
                c.after.as_deref().map(short).unwrap_or("nothing")
            )
        })
        .collect();
    if !moved.is_empty() {
        return Err(Error::new(
            CONFLICT,
            "moved_since",
            format!("operation {} cannot be undone: refs moved since\n  {}", target.seq, moved.join("\n  ")),
        )
        .data(json!({ "moved": moved }))
        .next("spruce op log")
        .next(format!("spruce op undo {} --force   # local refs only", target.seq)));
    }
    // branches checked out in a worktree move with it: those worktrees must be clean
    for c in target.refs.iter().filter(|c| c.scope == Scope::Local && c.name.starts_with("refs/heads/")) {
        if let Some(wt) = checked_out_in(repo, &c.name) {
            let g = repo.git.at(&wt);
            if !g.run(&["status", "--porcelain", "--untracked-files=no"]).unwrap_or_default().trim().is_empty() {
                return Err(Error::new(
                    DIRTY,
                    "dirty",
                    format!("{} is checked out in {} with uncommitted changes", c.name, wt.display()),
                )
                .next("spruce commit"));
            }
        }
    }
    let args = vec!["op".to_string(), "undo".into(), target.seq.to_string()];
    let mut notes = vec![];
    repo.op_with("undo", &args, Some(target.seq), true, || {
        // what it puts back, before it does anything
        let back = |scope: Scope| -> Vec<RefUpdate> {
            let refs = target.refs.iter().filter(|c| c.scope == scope && Some(*c) != main_change.as_ref());
            let up = |c: &RefChange| RefUpdate { src: c.before.clone(), dst: c.name.clone(), expect: c.after.clone() };
            refs.map(up).collect()
        };
        repo.check_push(&back(Scope::Remote))?;
        crate::safe::history::publish(repo, None, &back(Scope::Local), "undo")?;
        let mut skip_meta: Vec<String> = vec![];
        if let Some(mc) = &main_change {
            // metadata of branches this operation landed: reopened (or closed when it made them) instead of rewound
            let mut landed = vec![];
            for c in target.refs.iter().filter(|c| c.name.starts_with("refs/spruce/branches/")) {
                let Some(after) = &c.after else { continue };
                let m = meta::read_commit(&repo.git, after)?;
                if m.status == Status::Merged && m.merged_as.as_deref() == mc.after.as_deref() {
                    // that, and the journals that go with a landing, before the reverse is landed
                    meta::check_next(repo, &m.name, None)?;
                    repo.check_push(&branch_back(repo, &m, c.before.is_some()))?;
                    landed.push((c, after, m));
                }
            }
            crate::journal_sync::check(repo)?;
            let landing = revert_on_main(repo, &target, mc)?;
            notes.push(format!("landed {} on {}", short(&landing), repo.main));
            for (c, _, m) in landed {
                let reopen = c.before.is_some();
                // (its record says already that it was reverted, since the push that did it)
                let now = meta::read(&repo.git, &m.name)?.ok_or_else(|| meta::not_found(&m.name))?;
                reopen_reverted(repo, &m, now, &landing, reopen)?;
                notes.push(format!("{} {}", if reopen { "reopened" } else { "closed" }, m.name));
                skip_meta.push(c.name.clone());
            }
        }
        let todo: Vec<&RefChange> =
            target.refs.iter().filter(|c| Some(*c) != main_change.as_ref() && !skip_meta.contains(&c.name)).collect();
        for c in &todo {
            notes.push(change_line(&RefChange { before: c.after.clone(), after: c.before.clone(), ..(*c).clone() }));
        }
        let remote: Vec<RefUpdate> = todo
            .iter()
            .filter(|c| c.scope == Scope::Remote)
            .map(|c| RefUpdate { src: c.before.clone(), dst: c.name.clone(), expect: c.after.clone() })
            .collect();
        if !remote.is_empty() {
            repo.push(&remote)?;
        }
        // local refs: checked-out branches move with their worktree (reset --keep), others by compare-and-swap
        let mut plain = vec![];
        for c in todo.iter().filter(|c| c.scope == Scope::Local) {
            let expect = if force { repo.git.rev(&c.name) } else { c.after.clone() };
            match checked_out_in(repo, &c.name) {
                Some(wt) => {
                    let g = repo.git.at(&wt);
                    match &c.before {
                        Some(b) => {
                            g.run(&["reset", "-q", "--keep", b])?;
                        }
                        None => {
                            let to = repo.main_head().or_else(|| c.after.clone()).unwrap_or_default();
                            g.run(&["switch", "-q", "--detach", &to])?;
                            plain.push(RefUpdate { src: None, dst: c.name.clone(), expect });
                        }
                    }
                }
                None => plain.push(RefUpdate { src: c.before.clone(), dst: c.name.clone(), expect }),
            }
        }
        repo.update_local(&plain)?;
        Ok(())
    })?;
    let completed = match gh {
        Some(gh) if main_change.is_some() => {
            crate::pr::close::complete(repo, gh, crate::pr::close::Which::All { own: &[] })
        }
        _ => vec![],
    };
    let mut human = format!("undid operation {} ({} {})", target.seq, target.op, target.args.join(" "));
    for n in &notes {
        human.push_str(&format!("\n  {n}"));
    }
    human.push_str(&crate::pr::close::lines(&completed));
    let data = json!({ "undid": target.seq, "op": target.op, "notes": notes, "pr_completion": completed });
    Ok(crate::ops::merge::retries(Out::new(human, data), &completed).next("spruce op log"))
}

/// Undo a change of main on the remote by landing its reverse as a task of its own (a proper landing: trailers,
/// metadata, `verify` stays clean). Returns the landing commit.
fn revert_on_main(repo: &Repo, op: &Op, mc: &RefChange) -> Result<String> {
    let (Some(before), Some(after)) = (&mc.before, &mc.after) else {
        return Err(Error::new(USAGE, "cannot_undo", format!("operation {} created or deleted main", op.seq)));
    };
    let main_now = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main"))?;
    let out = crate::safe::quarantine::merge_tree(
        &repo.git,
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            &format!("--merge-base={after}"),
            &main_now,
            before,
        ],
        "undo",
    )?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let tree = text.lines().next().unwrap_or("").to_string();
    if out.status.code() != Some(0) {
        let paths: Vec<String> = text.lines().skip(1).filter(|l| !l.is_empty()).map(String::from).collect();
        return Err(Error::new(
            CONFLICT,
            "conflict",
            format!("undoing operation {} conflicts with later work", op.seq),
        )
        .data(json!({ "conflict_paths": paths }))
        .next(format!("spruce revert {}", short(after))));
    }
    let title = repo.git.run(&["log", "-1", "--format=%s", after]).unwrap_or_default();
    let landed_branch = repo
        .git
        .run(&["log", "-1", "--format=%(trailers:key=Spruce-Branch,valueonly,separator=)", after])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let name = {
        let base = format!("undo-op-{}", op.seq);
        let mut n = base.clone();
        let mut i = 1;
        while repo.git.rev(&meta_ref(&n)).is_some() {
            i += 1;
            n = format!("{base}-{i}");
        }
        n
    };
    let headline = match title.strip_prefix("Revert \"").and_then(|t| t.strip_suffix('"')) {
        Some(inner) => format!("Reapply \"{inner}\""),
        None => format!("Revert \"{title}\""),
    };
    let description = format!(
        "{headline}\n\nUndoes operation {} ({}){}: this reverts {after}.",
        op.seq,
        op.op,
        landed_branch.as_ref().map(|b| format!(", task {b}")).unwrap_or_default()
    );
    let commit = repo.git.commit_tree(&tree, std::slice::from_ref(&main_now), &repo.config.checkpoint.message)?;
    let m = BranchMeta {
        format: meta::FORMAT,
        name: name.clone(),
        author: repo.user(),
        created: now(),
        base: main_now.clone(),
        status: Status::Open,
        head: commit.clone(),
        ready_head: Some(commit.clone()),
        description,
        ..Default::default()
    };
    // the reverse is a landing like any other; where that needs approvals or checks, nothing of it is published to wait for them
    let required = crate::policy::required_approvals(repo, Some(&main_now));
    let mut blockers = crate::policy::blockers(&m, &Default::default(), &commit, required);
    let own = crate::review::Own::default();
    blockers.extend(crate::policy::check_blockers(repo, &m, None, &commit, Some(&main_now), &own));
    let owners = crate::owners::evaluate(&repo.git, &name, None, &main_now, &tree, &own)?;
    blockers.extend(crate::policy::owner_blockers(repo, &m, None, &commit, owners.as_ref(), &own));
    if !blockers.is_empty() {
        let has = |kind| blockers.iter().any(|b| b.kind == kind);
        let who = if has(crate::BlockerKind::MissingApprovals) {
            format!("{required} approval(s)")
        } else if has(crate::BlockerKind::MissingChecks) {
            "the results of required checks".to_string()
        } else {
            "the approval of path owners".to_string()
        };
        for b in &mut blockers {
            b.next = vec![format!("spruce revert {}", short(after))];
        }
        let mut e = crate::policy::refusal(blockers);
        e.message =
            format!("undoing operation {} changes {}, which needs {who}: revert it as a task", op.seq, repo.main);
        return Err(e);
    }
    let reverts = crate::ops::revert::names(repo, after)?;
    let mc = meta::write_with(&repo.git, &m, std::slice::from_ref(&commit), "start", &[reverts])?;
    repo.push(&[
        RefUpdate { src: Some(commit.clone()), dst: format!("refs/heads/{name}"), expect: None },
        RefUpdate { src: Some(mc), dst: meta_ref(&name), expect: None },
    ])?;
    let out = crate::ops::merge::merge_in(repo, name, &crate::ops::merge::MergeOpts::default())?;
    Ok(out.data["commit"].as_str().unwrap_or_default().to_string())
}

/// A branch whose landing was reverted: open again (or closed, when the undone operation made it), with the
/// reverted landing remembered so `verify` accepts it.
fn reopen_reverted(
    repo: &Repo,
    m: &BranchMeta,
    (now, old): (BranchMeta, String),
    revert: &str,
    reopen: bool,
) -> Result<()> {
    let mut nm = now;
    let merged_as = m.merged_as.clone().unwrap_or_default();
    if !nm.reverted.iter().any(|r| r.merged_as == merged_as) {
        nm.reverted.push(meta::Reverted { merged_as, reverted_by: revert.to_string() });
    }
    nm.merged_as = None;
    nm.merged_by = None;
    nm.ready_head = None;
    nm.policy_override = None;
    nm.landed_review = None;
    let mut ups = branch_back(repo, m, reopen);
    if reopen {
        nm.status = Status::Open;
    } else {
        nm.status = Status::Closed;
        nm.closed_reason = Some("its landing was undone".into());
    }
    let c = meta::write(&repo.git, &nm, &[old.clone(), m.head.clone()], &format!("reverted by {}", short(revert)))?;
    ups.insert(0, RefUpdate { src: Some(c), dst: meta_ref(&m.name), expect: Some(old) });
    repo.push(&ups)
}

/// The published branch a reopened task needs, when it is gone.
fn branch_back(repo: &Repo, m: &BranchMeta, reopen: bool) -> Vec<RefUpdate> {
    let up = || RefUpdate { src: Some(m.head.clone()), dst: format!("refs/heads/{}", m.name), expect: None };
    (reopen && repo.remote_head(&m.name).is_none()).then(up).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The branch read from the `HEAD` file is what `git symbolic-ref --short -q HEAD` says, or git is asked.
    #[test]
    fn head_branch_from_files_agrees_with_git() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(d, &["commit", "-q", "--allow-empty", "-m", "a"]);
        let opts =
            crate::Options { git_env: vec![("GIT_CONFIG_GLOBAL".into(), "/dev/null".into())], ..Default::default() };
        let check = |what: &str, fast_expected: bool| {
            let repo = Repo::open(d, opts.clone()).unwrap();
            let fast = head_branch_from_files(&repo);
            assert_eq!(fast.is_some(), fast_expected, "{what}: {fast:?}");
            let git_says = Some(git(d, &["symbolic-ref", "--short", "-q", "HEAD"])).filter(|s| !s.is_empty());
            if let Some(f) = fast {
                assert_eq!(f, git_says, "{what}");
            }
            assert_eq!(checked_out(&repo), git_says, "{what}");
        };
        check("on main", true);
        git(d, &["switch", "-q", "-c", "feature/x"]);
        check("on a branch with a slash", true);
        git(d, &["switch", "-q", "--detach"]);
        check("detached", true);
        git(d, &["switch", "-q", "-c", "v1"]);
        git(d, &["tag", "v1"]);
        check("a tag of the same name", false);
        git(d, &["switch", "-q", "-c", "origin"]);
        git(d, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
        check("a remote of the same name", false);
        git(d, &["switch", "-q", "main"]);
        git(d, &["pack-refs", "--all"]);
        check("packed refs", true);
    }
}
