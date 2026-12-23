//! Auto-pull: after `spruce merge`, bring the new main into the other open branches checked out in local
//! worktrees, so parallel agents keep working on top of what was just merged. Only clean worktrees whose
//! merge is known (via merge-tree) to go through cleanly are touched; a worktree is never left mid-conflict.

use super::{work, worktree};
use crate::error::{Error, Result};
use crate::meta::{self, Status, meta_ref};
use crate::repo::{RefUpdate, Repo};
use crate::util::short;
use serde_json::{Value, json};

pub struct Report {
    pub updated: Vec<Value>,
    pub skipped: Vec<Value>,
}

impl Report {
    pub fn json(&self) -> Value {
        json!({ "updated": self.updated, "skipped": self.skipped })
    }

    /// Lines for the human output of `spruce merge`; empty when nothing was looked at.
    pub fn human(&self) -> String {
        let mut s = String::new();
        for u in &self.updated {
            let sent = match &u["reason"] {
                _ if u["pushed"] == true => ", pushed".to_string(),
                Value::String(_) => format!(", {}", u["note"].as_str().unwrap_or("not pushed")),
                _ => String::new(),
            };
            s.push_str(&format!(
                "\n  pulled {} into {} ({}){sent}",
                u["main"].as_str().unwrap_or("main"),
                u["branch"].as_str().unwrap_or(""),
                u["path"].as_str().unwrap_or(""),
            ));
        }
        for k in &self.skipped {
            s.push_str(&format!(
                "\n  skipped {} ({}): {}",
                k["branch"].as_str().unwrap_or(""),
                k["path"].as_str().unwrap_or(""),
                k["message"].as_str().unwrap_or("")
            ));
        }
        s
    }
}

/// Merge the new main into every clean worktree on another open branch; push the ones that were pushed before.
pub fn after_merge(repo: &Repo, merged: &str) -> Report {
    let mut r = Report { updated: vec![], skipped: vec![] };
    if !repo.config.worktree.auto_pull {
        return r;
    }
    let Some(main) = repo.main_head() else { return r };
    for wt in worktree::all(repo) {
        let Some(b) = wt.branch.clone() else { continue };
        if b == merged || b == repo.main {
            continue;
        }
        // local-only branches have no metadata yet; they are open too
        let m = meta::read(&repo.git, &b).ok().flatten();
        if m.as_ref().is_some_and(|(m, _)| m.status != Status::Open) {
            continue;
        }
        if m.as_ref().is_some_and(|(m, _)| m.parent.is_some()) {
            // stacked branches follow their parent; `spruce pull` restacks them once it lands
            continue;
        }
        let path = wt.path.display().to_string();
        let skip = |r: &mut Report, kind: &str, message: String, extra: Value| {
            let mut v = json!({ "branch": b, "path": path, "reason": kind, "message": message });
            if let (Value::Object(o), Value::Object(e)) = (&mut v, extra) {
                o.extend(e);
            }
            r.skipped.push(v);
        };
        let Ok(w) = repo.open_like(&wt.path) else {
            skip(&mut r, "unavailable", "worktree is not readable".into(), Value::Null);
            continue;
        };
        if w.current_branch().as_deref() != Some(b.as_str()) {
            continue;
        }
        let (pulled, refused) = pull(&w, &b, m, &main);
        match pulled {
            Pulled::UpToDate => {}
            Pulled::Skipped { reason, message, extra } => skip(&mut r, reason, message, extra),
            Pulled::Done { head, pushed, note, .. } => {
                let mut v = json!({ "branch": b, "path": path, "main": repo.main, "head": head, "pushed": pushed });
                if let Some(n) = note {
                    v["note"] = json!(n);
                }
                if let Some(e) = refused {
                    v["reason"] = json!(e.slug);
                }
                r.updated.push(v);
            }
        }
    }
    r
}

/// The branches [`after_merge`] of `merged` may push: published, and checked out in another worktree.
pub(crate) fn published(repo: &Repo, merged: &str) -> Vec<String> {
    let open = |b: &String| {
        let m = meta::read(&repo.git, b).ok().flatten();
        m.is_none_or(|(m, _)| m.status == Status::Open && m.parent.is_none())
    };
    let all = worktree::all(repo).into_iter().filter_map(|w| w.branch);
    let others = all.filter(|b| b != merged && *b != repo.main && repo.has_remote() && repo.remote_head(b).is_some());
    others.filter(open).collect()
}

/// What became of pulling main into one worktree.
pub enum Pulled {
    /// It had main already.
    UpToDate,
    Skipped {
        reason: &'static str,
        message: String,
        extra: Value,
    },
    /// Main merged in: the new head, whether it was pushed (and why not), the subjects of main's new commits.
    Done {
        head: String,
        pushed: bool,
        note: Option<String>,
        subjects: Vec<String>,
    },
}

/// Merge `main` into worktree `w` on branch `b` when it is clean and the merge is known to go through cleanly; push
/// it when everything it had was pushed.
pub fn pull_into(w: &Repo, b: &str, m: Option<(meta::BranchMeta, String)>, main: &str) -> Pulled {
    pull(w, b, m, main).0
}

/// [`pull_into`], and what safe mode refused of it: the merge, or the push after it. That one is asked about before the
/// merge is made; it is still refused after it when the remote is not what it was then.
fn pull(w: &Repo, b: &str, m: Option<(meta::BranchMeta, String)>, main: &str) -> (Pulled, Option<Error>) {
    // (with a local main and no remote the branch here is the published one, and the merge moves it)
    let published = w.remote_head(b);
    let In { old, new, subjects } = match bring_in(w, b, m.as_ref().map(|(m, _)| m), main) {
        Ok(merged) => merged,
        Err(not) => return *not,
    };
    let (pushed, note, refused) = match w.holding(|| push_if_published(w, b, published, (&old, &new), m)) {
        Ok((pushed, note)) => (pushed, note, None),
        Err(e) => (false, Some(format!("not pushed: {}", e.message)), Some(e).filter(crate::safe::is_refusal)),
    };
    (Pulled::Done { head: new, pushed, note, subjects }, refused)
}

/// Main merged into a worktree, not pushed: its head before and after, the subjects of main's new commits.
struct In {
    old: String,
    new: String,
    subjects: Vec<String>,
}

/// The merge of [`pull`]; an error: why there was none.
fn bring_in(
    w: &Repo,
    b: &str,
    m: Option<&meta::BranchMeta>,
    main: &str,
) -> std::result::Result<In, Box<(Pulled, Option<Error>)>> {
    let skipped = |reason, message: &str| {
        Err(Box::new((Pulled::Skipped { reason, message: message.into(), extra: Value::Null }, None)))
    };
    if w.merge_in_progress() {
        return skipped("merge_in_progress", "a pull is in progress");
    }
    if w.is_dirty().unwrap_or(true) {
        return skipped("dirty", "uncommitted changes");
    }
    let up_to_date = || Err(Box::new((Pulled::UpToDate, None)));
    let Some(head) = w.head() else { return up_to_date() };
    if w.git.is_ancestor(main, &head) {
        return up_to_date();
    }
    let conflicts = crate::overlap::conflicts(w, &head, main);
    if !conflicts.is_empty() {
        let message = format!("would conflict in {}; run `spruce pull` there", conflicts.join(", "));
        let extra = json!({ "conflict_paths": conflicts });
        return Err(Box::new((Pulled::Skipped { reason: "conflict", message, extra }, None)));
    }
    let subjects = w
        .git
        .run(&["log", "--first-parent", "--format=%s", &format!("{head}..{main}")])
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default();
    let msg = format!("merge {}", w.main);
    if w.is_safe() {
        let made = check_push(w, b, &head, m)
            .and_then(|()| crate::safe::stage::merge(w, main, &msg, None, false, |_, _| Ok(())));
        if let Err(e) = made {
            let reason = match e.slug.as_str() {
                crate::safe::BLOCKED => crate::safe::BLOCKED,
                crate::safe::NOT_INSPECTED => crate::safe::NOT_INSPECTED,
                _ => return skipped("merge_failed", "git merge failed; left as it was"),
            };
            return Err(Box::new((
                Pulled::Skipped { reason, message: e.message.clone(), extra: e.data.clone() },
                Some(e),
            )));
        }
    } else if !w.git.ok(&["merge", "-q", "--no-edit", "--no-verify", "-m", &msg, main]) {
        if w.merge_in_progress() {
            let _ = w.git.run(&["merge", "--abort"]);
        }
        return skipped("merge_failed", "git merge failed; left as it was");
    }
    Ok(In { new: w.head().unwrap_or_default(), old: head, subjects })
}

/// What [`publish_turn`] did.
pub struct Turn {
    /// As [`end_of_turn`] has it.
    pub pulled: Option<Pulled>,
    /// What safe mode refused of the merge of main.
    pub refused: Option<Error>,
    /// The push of all of it.
    pub pushed: Result<()>,
}

/// The end of an agent's turn on a task branch, its work checkpointed: one fetch, main merged in as [`end_of_turn`]
/// does, and one push of the branch, its record and the journals. Offline there is neither merge nor push. An error:
/// safe mode refuses the push of what the turn left, and nothing was merged.
pub fn publish_turn(w: &Repo) -> Result<Turn> {
    // (what safe mode asks before is part of the publication)
    let _publication = w.publication();
    if let Err(e) = w.fetch() {
        return Ok(Turn { pulled: None, refused: None, pushed: Err(e) });
    }
    let (mut pulled, mut refused, mut ready) = (None, None, None);
    if let Some((b, m)) = follows_main(w)
        && let Some(main) = w.main_head()
    {
        if w.is_safe() && w.head().is_some_and(|h| !w.git.is_ancestor(&main, &h)) {
            work::check_rest(w, true)?;
        }
        let published = w.remote_head(&b);
        match bring_in(w, &b, m.as_ref().map(|(m, _)| m), &main) {
            Ok(In { old, new, subjects }) => {
                // ready before, all of it pushed: ready with main in it too, as `spruce merge` would combine them
                let was = published.as_ref() == Some(&old) && m.is_some_and(|(m, c)| stays_ready(w, &m, &c, &old));
                ready = was.then_some((old, format!("pull {} (auto) {}", w.main, short(&new))));
                pulled = Some(Pulled::Done { head: new, pushed: false, note: None, subjects });
            }
            Err(not) => {
                let (p, r) = *not;
                (pulled, refused) = (Some(p), r);
            }
        }
    }
    let changes: Vec<work::Change> = ready
        .into_iter()
        .map(|(old, event)| work::Change {
            event,
            f: Box::new(move |m, head| {
                // (someone may have taken it back meanwhile)
                if m.ready_head.as_ref() == Some(&old) {
                    m.ready_head = Some(head.to_string());
                }
                Ok(())
            }),
        })
        .collect();
    let sent = work::publish(w, false, true, &changes).map(|_| ());
    if let Some(Pulled::Done { pushed, note, .. }) = &mut pulled {
        *pushed = sent.is_ok();
        *note = sent.as_ref().err().map(|e| format!("not pushed: {}", e.message));
    }
    Ok(Turn { pulled, refused, pushed: sent })
}

/// The task branch checked out here and its record, when main is to follow it: auto-pull is on, the task is open and
/// not stacked.
fn follows_main(w: &Repo) -> Option<(String, Option<(meta::BranchMeta, String)>)> {
    if !w.config.worktree.auto_pull {
        return None;
    }
    let b = w.current_branch().filter(|b| *b != w.main)?;
    let m = meta::read(&w.git, &b).ok().flatten();
    let not = m.as_ref().is_some_and(|(m, _)| m.status != Status::Open || m.parent.is_some());
    (!not).then_some((b, m))
}

/// At the end of an agent's turn (its work just checkpointed): fetch main and pull it into this worktree's task
/// branch as `after_merge` would. None when auto-pull is off, on main, for a stacked branch, or offline.
pub fn at_end_of_turn(w: &Repo) -> Option<Pulled> {
    end_of_turn(w).map(|(pulled, _)| pulled)
}

/// [`at_end_of_turn`], and what safe mode refused of it: the merge, or (main is merged in then) the push after it.
pub fn end_of_turn(w: &Repo) -> Option<(Pulled, Option<Error>)> {
    // (what safe mode asks before is part of the publication)
    let _publication = w.publication();
    let (b, m) = follows_main(w)?;
    if w.has_remote() {
        let spec = format!("+refs/heads/{0}:refs/remotes/{1}/{0}", w.main, w.remote);
        if !w.git.ok(&["fetch", "--quiet", &w.remote, &spec]) {
            return None;
        }
    }
    let main = w.main_head()?;
    Some(pull(w, &b, m, &main))
}

/// A branch that was ready at `head` is ready with main merged in too, unless a change request stands there: that one is
/// about `head` only, and main's changes do not answer it. (A fix requested in a thread needs no care here: it blocks at
/// every head, whatever is marked ready.) `commit`: the metadata commit of `m`.
fn stays_ready(w: &Repo, m: &meta::BranchMeta, commit: &str, head: &str) -> bool {
    m.status == Status::Open
        && m.ready_head.as_deref() == Some(head)
        && crate::review::read_at(&w.git, commit).standing_request(head).is_none()
}

/// Safe mode: what [`push_if_published`] would be refused for when main is merged into `b`, asked before it is.
fn check_push(w: &Repo, b: &str, head: &str, m: Option<&meta::BranchMeta>) -> Result<()> {
    if w.remote_head(b).as_deref() != Some(head) {
        return Ok(());
    }
    if m.is_some_and(|m| meta::is_ready(w, m)) {
        crate::safe::only_refusal(meta::check_next(w, b, None))?;
    }
    w.check_push(&[RefUpdate { src: Some(head.to_string()), dst: format!("refs/heads/{b}"), expect: None }])
}

/// Push the updated branch when everything it had before was pushed (`published`: its published head then): the agent's unpushed checkpoints stay
/// unpublished until it pushes them itself. A branch that was ready stays ready: the merge of main went
/// through cleanly, exactly as `spruce merge` would combine them.
fn push_if_published(
    w: &Repo,
    b: &str,
    published: Option<String>,
    (old_head, new_head): (&str, &str),
    m: Option<(meta::BranchMeta, String)>,
) -> Result<(bool, Option<String>)> {
    let Some(remote) = published else { return Ok((false, None)) };
    if remote != old_head {
        return Ok((false, Some("not pushed: the branch had unpushed or unpulled commits".into())));
    }
    let mut ups = vec![RefUpdate {
        src: Some(new_head.to_string()),
        dst: format!("refs/heads/{b}"),
        expect: Some(remote.clone()),
    }];
    if let Some((mut m, old)) = m.filter(|(m, c)| stays_ready(w, m, c, old_head)) {
        m.ready_head = Some(new_head.to_string());
        m.head = new_head.to_string();
        let parents = [old.clone(), new_head.to_string()];
        let event = format!("pull {} (auto) {}", w.main, short(new_head));
        if let Some(c) = crate::safe::only_refusal(meta::write(&w.git, &m, &parents, &event))? {
            ups.push(RefUpdate { src: Some(c), dst: meta_ref(b), expect: Some(old) });
        }
    }
    w.push(&ups)?;
    Ok((w.has_remote(), None))
}
