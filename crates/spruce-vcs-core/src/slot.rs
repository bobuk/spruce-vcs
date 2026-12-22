//! The repeat of a CM slot in spruce mode in one call: [`reuse`].
//!
//! A slot is a git worktree that runs one Ticket after another. Before a Run, CM frees the Ticket's branch in the other
//! slots, ends an operation the last Run left unfinished, sets the branch to its start, makes the index and the files
//! match it, removes untracked and ignored files, and gives the branch its spruce record. [`reuse`] does all of it:
//!
//! - The worktrees of the repository and their `HEAD`s are read from `<common>/worktrees/*`: a slot under
//!   [`Reuse::slots`] that has the branch checked out (or is rebasing it) gets a detached `HEAD`, and so does a
//!   record whose folder is gone (`git worktree prune` would remove it). A worktree outside the slots that holds the
//!   branch is an error (`branch_checked_out`), as git refuses it; nothing is changed then.
//! - An unfinished merge, rebase, cherry-pick or revert is found from its state files; only then git runs, with the
//!   commands CM runs (`merge --abort`, `rebase --abort`, `cherry-pick --quit`, ... then `reset --hard HEAD` where
//!   CM resets).
//! - The branch, the record and the `HEAD`s of the slots that give the branch up move in one `git update-ref
//!   --stdin`; then `git switch -q --force --no-guess <branch>` puts this slot's `HEAD`, index and files on it, and
//!   `git clean -q -d -x --force --force [-e <keep>]...` removes the rest. In the usual case these are the only git
//!   processes: 3. Each runs with `-c core.hooksPath=/dev/null`, as cm-git's `Git` runs with hooks off.
//! - The record is the one cm-git `Spruce::write_adopt` writes (`meta::write`, `adopt`), written straight into the
//!   object store; a branch that has a record keeps it, as cm-git `Spruce::adopt` leaves it.
//!
//! Where the files cannot give a sure answer (reftable, SHA-256, `core.worktree`, `GIT_DIR` and other `GIT_*`
//! variables that change what git reads, a config the reader does not understand), the same repeat runs through git,
//! command by command as CM did it before: the result is the same. An `i18n.commitencoding` anywhere
//! in the config files, or no [`Reuse::identity`], sends only the record's commit through git (`commit-tree`); its
//! blobs and tree are still written straight into the object store. Signing settings (`commit.gpgsign`,
//! `user.signingkey`, a key in [`Reuse::identity`]) change nothing: `git commit-tree` does not sign without `-S`, so
//! the record, unsigned, is written in process as without them.
//!
//! With safe mode on (`git_env`, the slot's or the personal config; see `safe.rs`) the record and the commits the
//! branch would bring are checked before anything changes: a few git processes more.

use crate::error::{Error, GENERAL, Result, USAGE};
use crate::git::{Fast, Files, Git, Odb};
use crate::meta::{self, BranchMeta, Status};
use crate::repo::{Identity, Main, Options, RefUpdate, Repo};
use std::path::{Component, Path, PathBuf};

/// What [`reuse`] is asked to do.
#[derive(Clone, Debug, Default)]
pub struct Reuse {
    /// The slot: a worktree of the repository.
    pub slot: PathBuf,
    /// The folder of the slots: worktrees under it give the branch up; others are never touched. `None`: the slot's
    /// parent folder.
    pub slots: Option<PathBuf>,
    /// The branch (`cm/<ticket>`), without `refs/heads/`.
    pub branch: String,
    /// Where the branch starts: a revision (`main`, the branch itself, a commit id).
    pub start: String,
    /// Paths `git clean` leaves (`-e <pattern>`).
    pub keep: Vec<String>,
    /// The record's `external_id` (the Ticket's name).
    pub external_id: Option<String>,
    /// The record's description (trimmed, as cm-git writes it).
    pub description: String,
    /// The record's author and committer. `None`: git's `user.name` / `user.email` (then the record's commit goes
    /// through git, `commit-tree`).
    pub identity: Option<Identity>,
    /// Extra environment for every git process, as `Options::git_env`.
    pub git_env: Vec<(String, String)>,
}

/// An operation a slot was left in, ended by [`reuse`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SlotOp {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

/// A worktree whose unfinished operation was ended.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Settled {
    pub path: PathBuf,
    pub op: SlotOp,
    /// A `reset --hard HEAD` followed (the abort was refused, or a cherry-pick or revert was quit).
    pub reset: bool,
}

/// What [`reuse`] did.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Reused {
    pub branch: String,
    /// The commit the branch, `HEAD`, the index and the files are at now.
    pub head: String,
    /// The record commit written now; `None` when the branch had a record, which is left as it is.
    pub record: Option<String>,
    /// Other worktrees whose `HEAD` was detached from the branch.
    pub freed: Vec<PathBuf>,
    /// Operations ended, in this slot and in the freed ones.
    pub settled: Vec<Settled>,
    /// `true`: decided from the files (the usual case, at most 3 git processes); `false`: through git.
    pub by_files: bool,
}

/// Repeats the slot `req.slot` for `req.branch` from `req.start`; see the [module](self) documentation.
pub fn reuse(req: &Reuse) -> Result<Reused> {
    if req.branch.is_empty() || req.start.is_empty() {
        return Err(Error::new(USAGE, "bad_args", "slot::reuse needs a branch and a start"));
    }
    let opts = Options { identity: req.identity.clone(), git_env: req.git_env.clone(), ..Options::default() };
    let env = crate::repo::base_env(&opts);
    match Plan::read(req) {
        Some(plan) => by_files(req, &plan, env),
        None => by_git(req, env),
    }
}

/// What the files say about the slot's repository, when they can say it surely.
struct Plan {
    git_dir: PathBuf,
    common: PathBuf,
    slots: Vec<PathBuf>,
    /// The repository's config entries (`section[.subsection].key`, as `git config -l`), for the record writer.
    config: Vec<(String, String)>,
    /// The main worktree is a checkout (not a bare repository).
    main_checkout: bool,
}

/// `GIT_*` variables that leave what the files say as it is (the config ones are read here).
fn harmless(k: &str) -> bool {
    const SAME: [&str; 19] = [
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_TERMINAL_PROMPT",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "GIT_SSH_VARIANT",
        "GIT_ASKPASS",
        "GIT_NO_LAZY_FETCH",
        "GIT_PAGER",
        "GIT_EDITOR",
        "GIT_SEQUENCE_EDITOR",
        "GIT_EXEC_PATH",
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "GIT_PROTOCOL",
        "GIT_FLUSH",
    ];
    !k.starts_with("GIT_")
        || SAME.contains(&k)
        || k.starts_with("GIT_TRACE")
        || k.starts_with("GIT_HTTP_")
        || k.starts_with("GIT_LFS_")
}

/// The value of a variable for git processes: the request's last, else the process's.
fn env_value(git_env: &[(String, String)], k: &str) -> Option<String> {
    git_env.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.clone()).or_else(|| std::env::var(k).ok())
}

impl Plan {
    fn read(req: &Reuse) -> Option<Plan> {
        if std::env::vars_os().any(|(k, _)| k.to_str().is_none_or(|k| !harmless(k)))
            || req.git_env.iter().any(|(k, _)| !harmless(k))
        {
            return None;
        }
        if !plain_branch(&req.branch) {
            return None;
        }
        let git_dir = crate::journal::worktree_git_dir(&req.slot)?;
        if !git_dir.join("HEAD").is_file() {
            return None;
        }
        let common = match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(t) => git_dir.join(t.trim_end_matches(['\n', '\r'])),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
            Err(_) => return None,
        };
        // `commondir` is `../..` in a linked worktree: the real path names the main worktree (its parent) rightly
        let common = common.canonicalize().ok()?;
        if common.join("reftable").exists() {
            return None;
        }
        // the repository's own config decides its format; includes are not followed for it, as git does not
        let local = parse_config(&std::fs::read_to_string(common.join("config")).ok()?)?;
        let last = |key: &str| local.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.to_ascii_lowercase());
        if last("extensions.objectformat").is_some_and(|f| f != "sha1")
            || last("extensions.refstorage").is_some_and(|f| f != "files")
            || last("core.repositoryformatversion").is_some_and(|v| v != "0" && v != "1")
            || last("core.worktree").is_some()
        {
            return None;
        }
        let truthy = |v: &str| matches!(v, "" | "true" | "yes" | "on" | "1");
        let worktree_config = last("extensions.worktreeconfig").is_some_and(|v| truthy(&v));
        let main_checkout = !last("core.bare").is_some_and(|v| truthy(&v));

        let mut config = vec![];
        for f in config_files(&req.git_env)? {
            read_config_file(&f, 0, &mut config)?;
        }
        read_config_file(&common.join("config"), 0, &mut config)?;
        if worktree_config {
            let wt = git_dir.join("config.worktree");
            let before = config.len();
            read_config_file(&wt, 0, &mut config)?;
            if config[before..].iter().any(|(k, _)| k == "core.worktree") {
                return None;
            }
        }
        // the record writer reads `config`: an `i18n.commitencoding` anywhere sends the record's commit through git
        // (`commit-tree`); signing settings do not, as `git commit-tree` does not sign without `-S`

        Some(Plan { git_dir, common, slots: slot_folders(req), config, main_checkout })
    }

    fn files(&self, env: &[(String, String)]) -> Option<Files<'_>> {
        Files::new(&self.git_dir, &self.common, env)
    }

    /// `path` is [`normal`].
    fn under_slots(&self, path: &Path) -> bool {
        under(&self.slots, path)
    }

    /// The worktree gives the branch up: a slot, or a record `git worktree prune` would remove.
    fn frees(&self, w: &Worktree) -> bool {
        !w.own && (w.stale || self.under_slots(&w.path))
    }
}

/// A path made absolute, with `.` and `..` taken away by the names alone.
fn lexical(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// The real path of `p`; [`lexical`] when it is not there.
fn normal(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| lexical(p))
}

/// The folder of the slots ([`Reuse::slots`], else the parent of the slot's real path), as given (absolute) and as
/// its real path. Never an empty path, which every path would start with.
fn slot_folders(req: &Reuse) -> Vec<PathBuf> {
    let given = match &req.slots {
        Some(s) => lexical(s),
        None => normal(&req.slot).parent().map(Path::to_path_buf).unwrap_or_default(),
    };
    let mut all = vec![];
    for p in [given.clone(), normal(&given)] {
        if !p.as_os_str().is_empty() && !all.contains(&p) {
            all.push(p);
        }
    }
    all
}

/// `path` ([`normal`]) is in one of the `folders`.
fn under(folders: &[PathBuf], path: &Path) -> bool {
    folders.iter().any(|s| path.starts_with(s))
}

/// A branch name the transaction can carry as it is (git checks the rest).
fn plain_branch(b: &str) -> bool {
    b.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'.' | b'_' | b'-' | b'+' | b'='))
        && b.split('/').all(|c| !c.is_empty() && !c.starts_with('.') && !c.ends_with(".lock"))
        && !b.contains("..")
        && !b.ends_with('.')
}

/// One worktree of the repository, from the files.
struct Worktree {
    /// The ref of its `HEAD` for `update-ref`: `HEAD` (this slot), `worktrees/<id>/HEAD`, `main-worktree/HEAD`.
    head_ref: String,
    path: PathBuf,
    git_dir: PathBuf,
    own: bool,
    /// Its folder is gone: `git worktree prune` would remove the record (git still counts its HEAD).
    stale: bool,
}

/// Every worktree that has a checkout: the main one (unless bare) and `<common>/worktrees/*`. `None`: unclear.
fn worktrees(plan: &Plan) -> Option<Vec<Worktree>> {
    let own = plan.git_dir.canonicalize().ok()?;
    let mut out = vec![];
    let mut add = |head_ref: String, path: PathBuf, git_dir: PathBuf, stale: bool| {
        let is_own = git_dir.canonicalize().is_ok_and(|d| d == own);
        let head_ref = if is_own { "HEAD".to_string() } else { head_ref };
        out.push(Worktree { head_ref, path, git_dir, own: is_own, stale });
    };
    if plan.main_checkout {
        // `common` is a real path: its parent is the main worktree
        let path = plan.common.parent().map(Path::to_path_buf).unwrap_or_default();
        add("main-worktree/HEAD".into(), path, plan.common.clone(), false);
    }
    match std::fs::read_dir(plan.common.join("worktrees")) {
        Ok(dir) => {
            for e in dir {
                let e = e.ok()?;
                let id = e.file_name().into_string().ok()?;
                let git_dir = e.path();
                if !git_dir.join("HEAD").is_file() {
                    continue;
                }
                // `gitdir` names the worktree's `.git` file; a record without it is git's to prune
                let Ok(dot) = std::fs::read_to_string(git_dir.join("gitdir")) else { continue };
                let dot = PathBuf::from(dot.trim_end_matches(['\n', '\r']));
                // relative with `worktree.useRelativePaths`: from the record's folder
                let dot = if dot.is_absolute() { dot } else { git_dir.join(dot) };
                let path = normal(&dot.parent().map(Path::to_path_buf).unwrap_or_default());
                if !plain_branch(&id) {
                    return None;
                }
                let stale = !dot.exists() && !git_dir.join("locked").exists();
                add(format!("worktrees/{id}/HEAD"), path, git_dir, stale);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    if !out.iter().any(|w| w.own) {
        return None;
    }
    Some(out)
}

/// The branch a worktree's `HEAD` names (`refs/heads/...`), if any.
fn head_symref(git_dir: &Path) -> Option<String> {
    let t = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    t.trim_end().strip_prefix("ref:").map(|r| r.trim().to_string())
}

/// The full ref of the branch a worktree is rebasing (`rebase-merge/head-name`, `rebase-apply/head-name`).
fn rebasing(git_dir: &Path) -> Option<String> {
    ["rebase-merge", "rebase-apply"]
        .iter()
        .filter_map(|d| std::fs::read_to_string(git_dir.join(d).join("head-name")).ok())
        .map(|s| s.trim().to_string())
        .find(|s| s.starts_with("refs/heads/"))
}

/// The worktree has `full` checked out or is rebasing it.
fn holds(git_dir: &Path, full: &str) -> bool {
    head_symref(git_dir).as_deref() == Some(full) || rebasing(git_dir).as_deref() == Some(full)
}

/// The unfinished operation of a worktree, from its state files (cm-git `settle_slot`'s rule).
fn op_in(git_dir: &Path) -> Option<SlotOp> {
    // `rebase-apply` with `applying` is a `git am`, not a rebase
    let apply = git_dir.join("rebase-apply");
    if git_dir.join("rebase-merge").is_dir() || (apply.is_dir() && !apply.join("applying").exists()) {
        Some(SlotOp::Rebase)
    } else if git_dir.join("MERGE_HEAD").is_file() {
        Some(SlotOp::Merge)
    } else if git_dir.join("CHERRY_PICK_HEAD").is_file() {
        Some(SlotOp::CherryPick)
    } else if git_dir.join("REVERT_HEAD").is_file() {
        Some(SlotOp::Revert)
    } else {
        None
    }
}

/// Ends `op` in the worktree of `git` as cm-git `settle_slot` does; `true` when it reset to `HEAD`.
fn settle(git: &Git, op: SlotOp) -> Result<bool> {
    let reset = match op {
        SlotOp::Merge => run(git, &["merge", "--abort"], None).is_err(),
        SlotOp::Rebase => {
            let refused = run(git, &["rebase", "--abort"], None).is_err();
            if refused {
                let _ = run(git, &["rebase", "--quit"], None);
            }
            refused
        }
        SlotOp::CherryPick => {
            let _ = run(git, &["cherry-pick", "--quit"], None);
            true
        }
        SlotOp::Revert => {
            let _ = run(git, &["revert", "--quit"], None);
            true
        }
    };
    if reset {
        run(git, &["reset", "-q", "--hard", "HEAD"], None)?;
    }
    Ok(reset)
}

fn checked_out_elsewhere(branch: &str, path: &Path) -> Error {
    Error::new(
        USAGE,
        "branch_checked_out",
        format!("{branch} is checked out in {}, outside the slots: it is left there", path.display()),
    )
}

/// Safe mode, asked before anything changes: the record may be written, and the commits the branch would bring over
/// where it stands and over main are clean. `git` comes back checked by the policy; as it was with safe mode off (then
/// two config files are looked for and no git process runs).
fn guarded(req: &Reuse, git: Git, common: &Path) -> Result<Git> {
    let Some(guard) = crate::safe::Guard::of_dirs(Some(&req.slot), common, git.envs())? else { return Ok(git) };
    let git = git.with_guard(guard.clone());
    let author = req.identity.as_ref().map(|i| i.name.as_str()).unwrap_or_default();
    let mut batch = guard.batch();
    let m = record_meta(req, author, "");
    batch.record("branch.toml", toml::to_string(&m)?.as_bytes());
    batch.record("description.md", m.description.as_bytes());
    batch.text("ref-name", &req.branch);
    let full = format!("refs/heads/{}", req.branch);
    if let Some(start) = git.rev(&format!("{}^{{commit}}", req.start)) {
        let bases: Vec<String> = [full.as_str(), "refs/heads/main"].iter().filter_map(|r| git.rev(r)).collect();
        crate::safe::history::walk(&git, &[(full, start)], &bases, &mut batch)?;
    }
    batch.done("slot reuse")?;
    Ok(git)
}

fn by_files(req: &Reuse, plan: &Plan, env: Vec<(String, String)>) -> Result<Reused> {
    let Some(trees) = worktrees(plan) else { return by_git(req, env) };
    let full = format!("refs/heads/{}", req.branch);
    let git = guarded(req, Git::with_envs(&req.slot, env.clone()), &plan.common)?;
    if let Some(w) = trees.iter().find(|w| !w.own && !plan.frees(w) && holds(&w.git_dir, &full)) {
        return Err(checked_out_elsewhere(&req.branch, &w.path));
    }

    // unfinished operations: in the slots that hold the branch, then in this one (git runs only here)
    let mut settled = vec![];
    for w in trees.iter().filter(|w| plan.frees(w) && holds(&w.git_dir, &full)) {
        if let Some(op) = op_in(&w.git_dir)
            && !w.stale
        {
            let reset = settle(&git.at(&w.path), op)?;
            settled.push(Settled { path: w.path.clone(), op, reset });
        }
    }
    if let Some(op) = op_in(&plan.git_dir) {
        let reset = settle(&git, op)?;
        settled.push(Settled { path: req.slot.clone(), op, reset });
    }

    let Some(files) = plan.files(&env) else { return by_git_after(req, env, settled) };
    let objects = plan.common.join("objects");
    let start = match resolve(&files, &objects, &req.start) {
        Some(id) => id,
        None => git.rev(&req.start).ok_or_else(|| Error::not_found("commit", format!("no commit {}", req.start)))?,
    };

    // the record, unless the branch has one (cm-git `adopt` leaves it)
    let record_ref = meta::meta_ref(&req.branch);
    let has_record = match files.ref_id(&record_ref) {
        Some(found) => found.is_some(),
        None => git.rev(&record_ref).is_some(),
    };
    let record = if has_record {
        None
    } else {
        let author = match &req.identity {
            Some(i) => i.name.clone(),
            None => {
                git.run(&["config", "user.name"]).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "unknown".into())
            }
        };
        let writer = git.clone().with_fast(Fast::with_config(
            Odb::new(objects.clone()),
            plan.git_dir.clone(),
            plan.common.clone(),
            plan.config.clone(),
        ));
        Some(meta::write(&writer, &record_meta(req, &author, &start), std::slice::from_ref(&start), "adopt")?)
    };

    // one transaction: the branch, the record, the HEADs of the slots that give the branch up
    let mut script = String::from("start\n");
    script.push_str(&format!("update {full} {start}\n"));
    if let Some(c) = &record {
        script.push_str(&format!("update {record_ref} {c} {}\n", "0".repeat(40)));
    }
    let mut freed = vec![];
    for w in trees.iter().filter(|w| plan.frees(w) && holds(&w.git_dir, &full)) {
        // a rebase that was quit leaves HEAD detached already
        if head_symref(&w.git_dir).as_deref() != Some(full.as_str()) {
            continue;
        }
        // where the branch stands now (an operation ended above may have moved it)
        let Some(Some(at)) = files.ref_id(&full) else { return by_git_after(req, env, settled) };
        script.push_str(&format!("option no-deref\nupdate {} {at}\n", w.head_ref));
        freed.push(w.path.clone());
    }
    script.push_str("prepare\ncommit\n");
    let msg = format!("slot reuse: {} at {}", req.branch, req.start);
    run(&git, &["update-ref", "-m", &msg, "--stdin"], Some(script.as_bytes()))?;
    // HEAD, the index and the files to the branch (already at the start): a two-way checkout, faster than
    // `reset --hard`, which compares every entry
    run(&git, &["switch", "-q", "--force", "--no-guess", &req.branch], None)?;
    clean(&git, &req.keep)?;
    Ok(Reused { branch: req.branch.clone(), head: start, record, freed, settled, by_files: true })
}

/// A git command with hooks off, as cm-git's `Git` runs every command (`-c core.hooksPath=`): the slot's hooks are
/// the Worker's, not for CM's own moves.
fn run(git: &Git, args: &[&str], input: Option<&[u8]>) -> Result<String> {
    let mut all = vec!["-c", "core.hooksPath=/dev/null"];
    all.extend_from_slice(args);
    git.run_input(&all, input)
}

/// `git clean` as cm-git `reuse_slot` runs it: untracked and ignored files and folders, `--force` twice (so
/// `clean.requireForce` and nested repositories do not matter), `-e` for each kept path.
fn clean(git: &Git, keep: &[String]) -> Result<()> {
    let mut args = vec!["clean", "-q", "-d", "-x", "--force", "--force"];
    for k in keep {
        args.push("-e");
        args.push(k);
    }
    run(git, &args, None).map(drop)
}

/// The record cm-git `write_adopt` writes for a branch at `head` that started at `head`.
fn record_meta(req: &Reuse, author: &str, head: &str) -> BranchMeta {
    BranchMeta {
        format: meta::FORMAT,
        name: req.branch.clone(),
        author: author.to_string(),
        created: crate::util::now(),
        base: head.to_string(),
        status: Status::Open,
        head: head.to_string(),
        external_id: req.external_id.clone(),
        description: req.description.trim().to_string(),
        ..Default::default()
    }
}

/// A revision to a commit from the files, as `git rev-parse <rev>^{commit}` gives it; `None`: git must say.
fn resolve(files: &Files, objects: &Path, rev: &str) -> Option<String> {
    if rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return crate::git::is_commit(objects, rev)?.then(|| rev.to_ascii_lowercase());
    }
    let plain = rev.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'.' | b'_' | b'-' | b'+' | b'='));
    // `HEAD`, `FETCH_HEAD` and other names of the git dir come first in git's order: left to git
    if !plain || rev.bytes().all(|c| c.is_ascii_uppercase() || c == b'_') || rev.contains("..") {
        return None;
    }
    let candidates: Vec<String> = if rev.starts_with("refs/") {
        vec![rev.to_string()]
    } else {
        ["refs/", "refs/tags/", "refs/heads/", "refs/remotes/"]
            .iter()
            .map(|p| format!("{p}{rev}"))
            .chain([format!("refs/remotes/{rev}/HEAD")])
            .collect()
    };
    let mut found = vec![];
    for c in candidates {
        if let Some(id) = files.ref_id(&c)? {
            found.push((c, id));
        }
    }
    // none (an abbreviated id?) or more than one (git warns and picks): git says
    let [(name, id)] = &found[..] else { return None };
    // a branch holds a commit; anything else may be a tag to peel
    if name.starts_with("refs/heads/") || crate::git::is_commit(objects, id)? { Some(id.clone()) } else { None }
}

/// The config files git reads besides the repository's: system, then global. `None`: unclear.
fn config_files(git_env: &[(String, String)]) -> Option<Vec<PathBuf>> {
    let mut out = vec![];
    let off = |v: &str| matches!(v.to_ascii_lowercase().as_str(), "" | "0" | "false" | "no" | "off");
    if env_value(git_env, "GIT_CONFIG_NOSYSTEM").is_none_or(|v| off(&v)) {
        match env_value(git_env, "GIT_CONFIG_SYSTEM") {
            Some(p) => out.push(PathBuf::from(p)),
            // where git was built to look is not in the files: every usual place (more files only means the record
            // goes through git more often, never a different result)
            None => {
                out.push("/etc/gitconfig".into());
                if let Some(prefix) = which_git().and_then(|g| g.parent()?.parent().map(Path::to_path_buf)) {
                    out.push(prefix.join("etc/gitconfig"));
                    out.push(prefix.join("share/git-core/gitconfig"));
                }
                for p in [
                    "/usr/local/etc/gitconfig",
                    "/opt/homebrew/etc/gitconfig",
                    "/Library/Developer/CommandLineTools/usr/share/git-core/gitconfig",
                    "/Applications/Xcode.app/Contents/Developer/usr/share/git-core/gitconfig",
                ] {
                    out.push(p.into());
                }
            }
        }
    }
    match env_value(git_env, "GIT_CONFIG_GLOBAL") {
        Some(p) => out.push(PathBuf::from(p)),
        None => {
            let home = env_value(git_env, "HOME").map(PathBuf::from);
            match env_value(git_env, "XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
                Some(x) => out.push(PathBuf::from(x).join("git/config")),
                None => out.extend(home.as_ref().map(|h| h.join(".config/git/config"))),
            }
            out.extend(home.map(|h| h.join(".gitconfig")));
        }
    }
    out.dedup();
    Some(out)
}

/// The `git` program on `PATH`, links followed.
fn which_git() -> Option<PathBuf> {
    let prog = PathBuf::from(crate::git::program());
    if prog.is_absolute() {
        return prog.canonicalize().ok();
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(&prog))
        .find(|p| p.is_file())
        .and_then(|p| p.canonicalize().ok())
}

/// The entries of a config file and of every file it includes (conditional ones too: a superset), appended to
/// `out`. A missing file adds nothing; `None` when a file cannot be read or understood.
fn read_config_file(path: &Path, depth: usize, out: &mut Vec<(String, String)>) -> Option<()> {
    if depth > 10 {
        return None;
    }
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8(b).ok()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(()),
        // `/dev/null` and the like read as empty; a folder or a closed file is unclear
        Err(_) => return None,
    };
    for (k, v) in parse_config(&text)? {
        let include = k == "include.path" || (k.starts_with("includeif.") && k.ends_with(".path"));
        if include {
            if v.contains("%(") {
                return None;
            }
            let p = match v.strip_prefix("~/") {
                Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
                None => PathBuf::from(&v),
            };
            let p = if p.is_absolute() { p } else { path.parent()?.join(p) };
            read_config_file(&p, depth + 1, out)?;
        }
        out.push((k, v));
    }
    Some(())
}

/// The entries of a git config text as `git config -l` names them (`section[.subsection].key`, section and key in
/// lower case, an implicit `true` as an empty value). `None` for what the reader does not understand.
fn parse_config(text: &str) -> Option<Vec<(String, String)>> {
    let mut out = vec![];
    let mut section: Option<String> = None;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    loop {
        // the start of a line, maybe after blanks
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let Some(&c) = chars.peek() else { break };
        if c == '#' || c == ';' {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if c == '[' {
            chars.next();
            let mut name = String::new();
            let mut sub: Option<String> = None;
            loop {
                match chars.next()? {
                    ']' => break,
                    c if c.is_ascii_alphanumeric() || c == '-' || c == '.' => name.push(c.to_ascii_lowercase()),
                    c if c == ' ' || c == '\t' => {
                        while chars.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
                            chars.next();
                        }
                        if chars.next()? != '"' {
                            return None;
                        }
                        let mut s = String::new();
                        loop {
                            match chars.next()? {
                                '"' => break,
                                '\\' => s.push(chars.next()?),
                                '\n' => return None,
                                c => s.push(c),
                            }
                        }
                        if chars.next()? != ']' {
                            return None;
                        }
                        sub = Some(s);
                        break;
                    }
                    _ => return None,
                }
            }
            if name.is_empty() {
                return None;
            }
            section = Some(match sub {
                Some(s) => format!("{name}.{s}"),
                None => name,
            });
            continue;
        }
        // a key
        let sec = section.as_ref()?;
        let mut key = String::new();
        while chars.peek().is_some_and(|c| c.is_ascii_alphanumeric() || *c == '-') {
            key.push(chars.next()?.to_ascii_lowercase());
        }
        if key.is_empty() || !key.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        while chars.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
            chars.next();
        }
        let mut value = String::new();
        match chars.peek() {
            None | Some('\n') | Some('\r') | Some('#') | Some(';') => {
                // no `=`: true; the rest of the line is a comment or nothing
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            Some('=') => {
                chars.next();
                let mut quoted = false;
                // blanks are kept only between other characters, as git trims them
                let mut pending = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '\n' => break,
                        '\r' if chars.peek() == Some(&'\n') => {}
                        '"' => {
                            value.push_str(&std::mem::take(&mut pending));
                            quoted = !quoted;
                        }
                        '\\' => {
                            value.push_str(&std::mem::take(&mut pending));
                            match chars.next()? {
                                '\n' => {}
                                '\r' if chars.peek() == Some(&'\n') => {
                                    chars.next();
                                }
                                'n' => value.push('\n'),
                                't' => value.push('\t'),
                                'b' => value.push('\u{8}'),
                                '\\' => value.push('\\'),
                                '"' => value.push('"'),
                                _ => return None,
                            }
                        }
                        '#' | ';' if !quoted => {
                            for c in chars.by_ref() {
                                if c == '\n' {
                                    break;
                                }
                            }
                            break;
                        }
                        c if (c == ' ' || c == '\t') && !quoted => {
                            if !value.is_empty() {
                                pending.push(' ');
                            }
                        }
                        c => {
                            value.push_str(&std::mem::take(&mut pending));
                            value.push(c);
                        }
                    }
                }
                if quoted {
                    return None;
                }
            }
            _ => return None,
        }
        out.push((format!("{sec}.{key}"), value));
    }
    Some(out)
}

/// The repeat through git, as CM ran it before (cm-git `release_branch`, `reuse_slot`, `Spruce::adopt`).
fn by_git(req: &Reuse, env: Vec<(String, String)>) -> Result<Reused> {
    by_git_after(req, env, vec![])
}

fn by_git_after(req: &Reuse, env: Vec<(String, String)>, mut settled: Vec<Settled>) -> Result<Reused> {
    let git = Git::with_envs(&req.slot, env.clone());
    let common = git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let git = guarded(req, git, Path::new(&common))?;
    let slots = slot_folders(req);
    let own = normal(&req.slot);
    let full = format!("refs/heads/{}", req.branch);
    let wanted = format!("branch {full}");
    run(&git, &["worktree", "prune"], None)?;
    let list = run(&git, &["worktree", "list", "--porcelain"], None)?;
    // the worktrees that hold the branch, with their git dirs; one outside the slots is refused before any change
    let mut holding = vec![];
    for entry in list.split("\n\n") {
        let Some(path) = entry.lines().next().and_then(|l| l.strip_prefix("worktree ")) else { continue };
        let path = PathBuf::from(path);
        let checked_out = entry.lines().any(|l| l == wanted);
        // a rebase leaves HEAD detached: its state files name the branch
        let git_dir = if checked_out || entry.lines().any(|l| l == "detached") {
            git.at(&path).run(&["rev-parse", "--absolute-git-dir"]).map(PathBuf::from).ok()
        } else {
            None
        };
        let rebases = git_dir.as_deref().and_then(rebasing);
        if !(checked_out || rebases.as_deref() == Some(full.as_str())) {
            continue;
        }
        let mine = normal(&path) == own;
        if !mine && !under(&slots, &normal(&path)) {
            return Err(checked_out_elsewhere(&req.branch, &path));
        }
        holding.push((path, git_dir, mine));
    }
    let mut freed = vec![];
    for (path, git_dir, mine) in holding {
        let here = git.at(&path);
        if let Some(op) = git_dir.as_deref().and_then(op_in) {
            let reset = settle(&here, op)?;
            settled.push(Settled { path: path.clone(), op, reset });
        }
        run(&here, &["switch", "-q", "--detach"], None)?;
        if !mine {
            freed.push(path);
        }
    }
    let own_dir = git.run(&["rev-parse", "--absolute-git-dir"]).map(PathBuf::from)?;
    if let Some(op) = op_in(&own_dir) {
        let reset = settle(&git, op)?;
        settled.push(Settled { path: req.slot.clone(), op, reset });
    }
    // the start as a commit before HEAD moves (`HEAD~1` is the slot's, as it is now), for the switch and the base
    let base = git
        .rev(&format!("{}^{{commit}}", req.start))
        .ok_or_else(|| Error::not_found("commit", format!("no commit {}", req.start)))?;
    run(&git, &["switch", "-q", "--force", "-C", &req.branch, &base], None)?;
    clean(&git, &req.keep)?;

    // the record, as cm-git `Spruce::adopt` / `write_adopt` writes it
    let r = Repo::open(
        &req.slot,
        Options {
            identity: req.identity.clone(),
            git_env: req.git_env.clone(),
            main: Some(Main::Local("main".into())),
            ..Options::default()
        },
    )?;
    let head = r
        .local_head(&req.branch)
        .ok_or_else(|| Error::new(GENERAL, "no_branch", format!("{} is not there after the switch", req.branch)))?;
    let record = if r.git.rev(&meta::meta_ref(&req.branch)).is_some() {
        None
    } else {
        let m = BranchMeta { base, ..record_meta(req, &r.user(), &head) };
        let c = meta::write(&r.git, &m, std::slice::from_ref(&head), "adopt")?;
        r.update_local(&[RefUpdate { src: Some(c.clone()), dst: meta::meta_ref(&req.branch), expect: None }])?;
        Some(c)
    };
    Ok(Reused { branch: req.branch.clone(), head, record, freed, settled, by_files: false })
}

#[cfg(test)]
mod tests {
    use super::parse_config;

    #[test]
    fn config_entries_read_as_git_lists_them() {
        let text = "\u{feff}# c\n[core]\n\tbare = false ; x\n\tFileMode\n[remote \"Origin\"]\n url = \"a b\" # c\n\
                    [user]\n\tname = A  \\\n B\n[Commit]GpgSign=true\n[x.Y]\nk = \"q\\\"\\\\\"\n";
        let got = parse_config(text).unwrap();
        let want: Vec<(String, String)> = [
            ("core.bare", "false"),
            ("core.filemode", ""),
            ("remote.Origin.url", "a b"),
            ("user.name", "A   B"),
            ("commit.gpgsign", "true"),
            ("x.y.k", "q\"\\"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(got, want);
        assert!(parse_config("[core\n").is_none());
        assert!(parse_config("key = 1\n").is_none());
        assert!(parse_config("[a]\nk = \"open\n").is_none());
        assert!(parse_config("[a]\nk = \\q\n").is_none());
    }
}
