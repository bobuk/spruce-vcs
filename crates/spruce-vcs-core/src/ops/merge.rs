use super::cleanup_local;
use crate::error::{CONFLICT, DIRTY, Error, GENERAL, Result, USAGE};
use crate::git::Git;
use crate::journal;
use crate::meta::{self, BranchMeta, Status, meta_ref};
use crate::output::Out;
use crate::owners::{self, PathOwners};
use crate::policy::{self, PolicyOverride};
use crate::repo::{RefUpdate, Repo};
use crate::safe::quarantine::Quarantine;
use crate::util::{first_line, short};
use serde_json::{Value, json};

/// How [`merge_in`] lands a branch. The default is what `spruce merge` does: fetch, land the branch's published
/// head, push main, the record and the branch delete in one atomic push, retry when the remote moves, auto-pull.
#[derive(Clone, Debug)]
pub struct MergeOpts {
    /// Only say whether it would merge cleanly (and into what tree); nothing is written.
    pub dry_run: bool,
    /// Do not fetch first (with `dry_run`: an uncertified answer).
    pub offline: bool,
    /// Land this commit (any git name of one) instead of the branch's published head: a branch that was never
    /// pushed can land. `None`: the published head (with `local_only`: the local branch, else the published one).
    pub head: Option<String>,
    /// Main must be this commit, else `main_moved` at once (no retry onto a new main), with the new main and the
    /// tree the merge gives on it in the error data (`main`, `tree`).
    pub expect_main: Option<String>,
    /// The merged tree must be this one, else `main_moved` at once, as for `expect_main`.
    pub expect_tree: Option<String>,
    /// Bring the new main into the other clean worktrees afterwards (`worktree.auto_pull` must allow it too).
    pub auto_pull: bool,
    /// More trailers for the squash commit, after spruce's own, e.g. (`Committed-By`, `CM`).
    pub trailers: Vec<(String, String)>,
    /// Land with no network (a local main only): main, the record and the branch delete in one local ref
    /// transaction; no fetch, nothing pushed, locks not released (the caller publishes the record later).
    pub local_only: bool,
    /// Sync the task's PR (`spruce pr sync`) through this gh before landing; `None`: no sync (the PR trailers
    /// come from what was synced before). Skipped for `dry_run`, `offline` and `local_only`; a failed sync does not
    /// stop the landing.
    pub gh: Option<crate::pr::Gh>,
    /// Land although the merge policy (see [`crate::policy`]) does not allow it: why, in one line. Only a missing ready,
    /// an open change request and missing general approvals are let past, never the path owners; the reason and which of
    /// them it was go into the record of the landing.
    pub override_reason: Option<String>,
}

impl Default for MergeOpts {
    fn default() -> Self {
        MergeOpts {
            dry_run: false,
            offline: false,
            head: None,
            expect_main: None,
            expect_tree: None,
            auto_pull: true,
            trailers: vec![],
            local_only: false,
            gh: None,
            override_reason: None,
        }
    }
}

/// What a landing (or a dry run) gave.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Merged {
    pub branch: String,
    /// The squash commit on main; `None` for a dry run.
    pub commit: Option<String>,
    /// The merged tree (the squash commit's tree).
    pub tree: String,
    /// Main the branch was merged into (the squash commit's parent).
    pub main_before: String,
    /// The branch head that was landed.
    pub head: String,
    /// Files merged by declarations (the structural merge driver).
    pub structural: Vec<String>,
    /// The branch was marked ready at `head`.
    pub ready: bool,
    /// Checked against a fresh main (not `offline`).
    pub certified: bool,
    /// `git diff --shortstat` of main → the merged tree.
    pub stat: String,
    /// Journal sessions named in the squash commit (`Spruce-Journal`).
    pub journals: Vec<String>,
    /// What auto-pull did (`updated`, `skipped`); `null` for a dry run.
    pub auto_pull: Value,
    /// The merge policy did not allow it and `override_reason` let it past (in a dry run: would); `None`: allowed.
    pub policy_override: Option<PolicyOverride>,
    /// What path owners said to exactly this change of main; `None`: main has no `.spruce/owners`.
    pub path_owners: Option<PathOwners>,
}

pub fn merge(repo: &Repo, branch: Option<String>, dry_run: bool, offline: bool) -> Result<Out> {
    merge_with(repo, branch, dry_run, offline, None)
}

/// `merge`, syncing the task's PR through `gh` first (see [`MergeOpts::gh`]).
pub fn merge_with(
    repo: &Repo,
    branch: Option<String>,
    dry_run: bool,
    offline: bool,
    gh: Option<crate::pr::Gh>,
) -> Result<Out> {
    let name = match branch {
        Some(b) => b,
        None => repo.require_branch()?,
    };
    merge_in(repo, name, &MergeOpts { dry_run, offline, gh, ..MergeOpts::default() })
}

pub fn merge_in(repo: &Repo, name: String, opts: &MergeOpts) -> Result<Out> {
    let (r, title, pulled) = land(repo, &name, opts)?;
    let over = |what: &str| {
        let o = r.policy_override.as_ref();
        o.map(|o| format!("\n{what} the merge policy ({})", o.human())).unwrap_or_default()
    };
    let Some(squash) = r.commit.clone() else {
        let mut human = format!(
            "{name} merges cleanly into {} ({}){}{}{}",
            repo.main,
            r.stat,
            if r.ready { ", ready" } else { ", not marked ready" },
            if r.certified { "" } else { " — uncertified (offline)" },
            over("would override")
        );
        for l in r.path_owners.iter().flat_map(PathOwners::lines) {
            human.push_str(&format!("\n{l}"));
        }
        // (offline nothing is known of the remote, and nobody is asked)
        let asked = !opts.offline && !opts.local_only;
        let (sent, refusal) = match asked.then(|| would_send(repo, opts, &r)).transpose()? {
            Some(Ok(p)) => (Some(p), None),
            Some(Err(e)) => (None, Some(e)),
            None => (None, None),
        };
        let more = match (&sent, &refusal) {
            (Some(p), _) => format!("\nthe landing would send:\n{}", p.human()),
            (_, Some(e)) => format!("\nnothing would be sent, the landing would be refused: {}", e.message),
            _ => String::new(),
        };
        human.push_str(&more);
        let refusal = refusal.map(|e| json!({ "kind": e.slug, "message": e.message }));
        return Ok(Out::new(
            human,
            json!({ "mergeable": true, "certified": r.certified, "ready": r.ready, "tree": r.tree, "stat": r.stat,
                    "main": r.main_before, "head": r.head, "structural": r.structural,
                    "policy_override": r.policy_override, "path_owners": r.path_owners,
                    "would_send": sent.map(|p| p.json()), "would_refuse": refusal }),
        )
        .next(match &r.policy_override {
            Some(_) => format!("spruce merge {name} --override \"<reason>\""),
            None => format!("spruce merge {name}"),
        }));
    };
    Ok(Out::new(
        format!(
            "merged {name} into {} as {}: {title}{}{}{}",
            repo.main,
            short(&squash),
            if r.structural.is_empty() {
                String::new()
            } else {
                format!("\nmerged by declarations (structural merge): {}", r.structural.join(", "))
            },
            over("overrode"),
            pulled.map(|p| p.human()).unwrap_or_default()
        ),
        json!({ "merged": name, "commit": squash, "was_ready": r.ready, "stat": r.stat, "journals": r.journals,
                "auto_pull": r.auto_pull, "structural": r.structural, "tree": r.tree, "main_before": r.main_before,
                "head": r.head, "policy_override": r.policy_override, "path_owners": r.path_owners }),
    )
    .next("spruce start \"<summary>\""))
}

/// A trailer git reads as one: a key of letters, digits and `-`; a value on one line.
fn check_trailers(t: &[(String, String)]) -> Result<()> {
    for (k, v) in t {
        let key_ok = !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !key_ok || v.trim().is_empty() || v.contains(['\n', '\r']) {
            return Err(Error::new(USAGE, "bad_trailer", format!("not a trailer: '{k}: {v}'")));
        }
    }
    Ok(())
}

fn main_moved(main: &str, tree: &str, opts: &MergeOpts) -> Error {
    Error::new(CONFLICT, "main_moved", "main is not what the caller expected; check the new merge and try again")
        .data(json!({ "main": main, "tree": tree, "expected_main": opts.expect_main,
                      "expected_tree": opts.expect_tree }))
}

fn delete_branch(name: &str, head: &str) -> RefUpdate {
    RefUpdate { src: None, dst: format!("refs/heads/{name}"), expect: Some(head.to_string()) }
}

/// The landing itself: the typed result, the description's first line and the auto-pull report.
pub(crate) fn land(
    repo: &Repo,
    name: &str,
    opts: &MergeOpts,
) -> Result<(Merged, String, Option<super::autopull::Report>)> {
    if name == repo.main {
        return Err(Error::new(USAGE, "usage", "name the branch to merge into main"));
    }
    if opts.local_only && !repo.is_local_main() {
        return Err(Error::new(USAGE, "remote_main", "a local landing needs a local main (`main = \"local\"`)"));
    }
    check_trailers(&opts.trailers)?;
    policy::check_reason(repo, opts.override_reason.as_deref())?;
    let name = name.to_string();
    repo.holding(|| land_now(repo, name, opts))
}

/// What a landing writes: the squash commit, the refs that change (main, the record and, unless it is local only, the
/// published branch), and the sessions the commit names.
struct Landing {
    squash: String,
    ups: Vec<RefUpdate>,
    sessions: Vec<String>,
}

/// The landing `r` of the task `m`, whose record is the commit `old`. No ref moves.
fn landing(repo: &Repo, opts: &MergeOpts, m: &BranchMeta, old: &str, r: &Merged) -> Result<Landing> {
    let (name, head) = (&r.branch, &r.head);
    // only sessions of the project's own journal are named in the commit
    let sessions = crate::journal_store::project_sessions(repo, name);
    // (the record its path owners were asked about)
    let review = r.path_owners.as_ref().filter(|o| !o.paths.is_empty()).map(|_| old.to_string());
    let msg = message(repo, m, old, head, &sessions, review.as_deref(), opts);
    let squash = repo.git.commit_tree(&r.tree, std::slice::from_ref(&r.main_before), &msg)?;
    let mut nm = m.clone();
    nm.status = Status::Merged;
    nm.merged_as = Some(squash.clone());
    nm.merged_by = Some(repo.identity_string());
    nm.head = head.clone();
    nm.parent = None;
    nm.parent_head = None;
    nm.structural = r.structural.clone();
    nm.policy_override = r.policy_override.clone();
    nm.landed_review = review;
    let event = format!("merge {}", short(&squash));
    let record = meta::write(&repo.git, &nm, &[old.to_string(), head.clone()], &event)?;
    let main = format!("refs/heads/{}", repo.main);
    let mut ups = vec![
        RefUpdate { src: Some(squash.clone()), dst: main, expect: Some(r.main_before.clone()) },
        RefUpdate { src: Some(record), dst: meta_ref(name), expect: Some(old.to_string()) },
    ];
    // the published branch is deleted when it is the landed head (a given head may be unpublished)
    if !opts.local_only && (opts.head.is_none() || repo.remote_head(name).as_ref() == Some(head)) {
        ups.push(delete_branch(name, head));
    }
    Ok(Landing { squash, ups, sessions })
}

/// Who would get what from the landing `r`, or why it would be refused after all (a dry run says only whether it merges
/// and the policy allows it).
fn would_send(
    repo: &Repo,
    opts: &MergeOpts,
    r: &Merged,
) -> Result<std::result::Result<crate::preview::Preview, Error>> {
    let (m, old) = meta::read(&repo.git, &r.branch)?.ok_or_else(|| meta::not_found(&r.branch))?;
    if let Err(e) = landable(repo, opts, &m, &r.head) {
        return Ok(Err(e));
    }
    let q = Quarantine::new(&repo.git)?;
    let look = repo.aside(&q);
    let mut ups = landing(&look, opts, &m, &old, r)?.ups;
    ups.extend(crate::locks::would_release(&look, &r.branch)?);
    let mut sent = crate::preview::of(&look, ups, None)?;
    if m.pr.is_some() && opts.gh.is_some() {
        sent.note("what is new in the task's PR on GitHub is taken into its record first");
    }
    if opts.auto_pull && repo.config.worktree.auto_pull {
        let open = super::autopull::published(repo, &r.branch);
        if !open.is_empty() {
            let what =
                "the new main is merged into other worktrees when they are clean, and their branches are pushed again";
            sent.note(format!("{what}: {}", open.join(", ")));
        }
    }
    Ok(Ok(sent))
}

/// A landing that is no dry run also wants a description, and of the current branch nothing left behind.
fn landable(repo: &Repo, opts: &MergeOpts, m: &BranchMeta, head: &str) -> Result<()> {
    if repo.current_branch().as_deref() == Some(m.name.as_str()) {
        nothing_left(repo, opts, head)?;
    }
    described(m)
}

/// The worktree of the branch that lands at `head` has nothing that would be left out.
fn nothing_left(repo: &Repo, opts: &MergeOpts, head: &str) -> Result<()> {
    if opts.offline || opts.head.is_some() {
        return Ok(());
    }
    if repo.is_dirty()? {
        return Err(Error::new(DIRTY, "dirty", "uncommitted changes would be left out of the merge")
            .next("spruce commit --push"));
    }
    let local = repo.head().expect("HEAD");
    if !opts.local_only && !repo.git.is_ancestor(&local, head) {
        return Err(Error::new(DIRTY, "unpushed", "local commits are not pushed").next("spruce push"));
    }
    Ok(())
}

fn described(m: &BranchMeta) -> Result<()> {
    if m.description.trim().is_empty() {
        return Err(Error::new(USAGE, "no_description", format!("{} has no description", m.name))
            .next("spruce desc \"<what and why>\""));
    }
    Ok(())
}

fn land_now(repo: &Repo, name: String, opts: &MergeOpts) -> Result<(Merged, String, Option<super::autopull::Report>)> {
    // (one publication for all of its tries)
    let _publication = repo.publication();
    let no_fetch = opts.offline || opts.local_only;
    let current = repo.current_branch().as_deref() == Some(name.as_str());
    // the PR's last word goes into the record before it lands; GitHub out of reach changes nothing
    if let Some(gh) = opts.gh.as_ref().filter(|_| !opts.dry_run && !no_fetch)
        && meta::read(&repo.git, &name).ok().flatten().is_some_and(|(m, _)| m.pr.is_some() && m.status == Status::Open)
    {
        if repo.is_safe() {
            // refused for something else, the landing does not leave the PR's news in the record
            repo.fetch()?;
            check_landings(repo, std::slice::from_ref(&name), opts)?;
        }
        crate::safe::only_refusal(crate::pr::sync_quietly(repo, gh, &name))?;
    }
    let mut last = None;
    for _ in 0..3 {
        if !no_fetch {
            repo.fetch()?;
        }
        let (m, old) = meta::read(&repo.git, &name)?.ok_or_else(|| meta::not_found(&name))?;
        check_open(&m)?;
        // a stacked branch lands its own changes: replayed from the parent head it last took in
        let replay_base = match crate::stack::parent(repo, &m)? {
            Some(p) if p.status == Status::Open => {
                return Err(Error::new(
                    USAGE,
                    "parent_open",
                    format!("{name} is stacked on {}, which is not merged yet", p.name),
                )
                .data(json!({ "parent": p.name }))
                .next(format!("spruce merge --stack {name}   # {} first, then {name}", p.name))
                .next(format!("spruce merge {}", p.name)));
            }
            Some(_) => m.parent_head.clone(),
            None => None,
        };
        let head = head_to_land(repo, &name, opts, current)?;
        if current && !opts.dry_run {
            nothing_left(repo, opts, &head)?;
        }
        let main_old = repo.main_head().ok_or_else(|| Error::new(USAGE, "no_main", "no main yet"))?;
        // on the very record the landing replaces: a verdict that comes later moves it, and the push below fails
        let mut blockers = policy::blockers_at(repo, &m, &old, &head, Some(&main_old));
        if !blockers.is_empty() && opts.override_reason.is_none() {
            // refused already: with everything there is
            let owners = owners_ahead(repo, &m, &old, &head).unwrap_or_default();
            blockers.extend(policy::owner_blockers(repo, &m, Some(&old), &head, owners.as_ref()));
        }
        let policy_override = policy::settle(blockers, opts.override_reason.as_deref())?;
        crate::locks::check(repo, &name, &crate::locks::branch_files(repo, &m, &head))?;
        check_source(repo, &name, &head, &old, &main_old)?;
        let onto = Onto { main: &main_old, base: replay_base.as_deref(), certified: !opts.offline };
        let (tree, structural) = merged_tree(repo, &repo.git, &name, &head, onto)?;
        let main_tree = repo.git.run(&["rev-parse", &format!("{main_old}^{{tree}}")])?;
        if tree == main_tree {
            return Err(changes_nothing(repo, &name));
        }
        if opts.expect_main.as_ref().is_some_and(|e| *e != main_old)
            || opts.expect_tree.as_ref().is_some_and(|e| *e != tree)
        {
            return Err(main_moved(&main_old, &tree, opts));
        }
        // the owners are asked about what this very merge changes on this very main
        let path_owners = owners::evaluate(&repo.git, &name, Some(&old), &main_old, &tree)?;
        policy::settle(
            policy::owner_blockers(repo, &m, Some(&old), &head, path_owners.as_ref()),
            opts.override_reason.as_deref(),
        )?;
        let stat = repo.git.run(&["diff", "--shortstat", &main_old, &tree])?.trim().to_string();
        let mut r = Merged {
            branch: name.clone(),
            commit: None,
            tree: tree.clone(),
            main_before: main_old.clone(),
            head: head.clone(),
            structural,
            ready: m.ready_head.as_ref() == Some(&head),
            certified: !opts.offline,
            stat,
            journals: vec![],
            auto_pull: Value::Null,
            policy_override,
            path_owners,
        };
        let title = first_line(&m.description).to_string();
        if opts.dry_run {
            return Ok((r, title, None));
        }
        described(&m)?;
        if !opts.local_only {
            // the journals go to their remote and the task's locks are released right after the landing: refused, they
            // stop it
            crate::journal_sync::check(repo)?;
            crate::locks::check_release(repo, std::slice::from_ref(&name))?;
        }
        let Landing { squash, mut ups, sessions } = landing(repo, opts, &m, &old, &r)?;
        let written = if opts.local_only {
            // the local branch goes in the same transaction when it is the landed head and no worktree has it
            let checked_out = || super::worktree::all(repo).iter().any(|w| w.branch.as_deref() == Some(name.as_str()));
            if repo.local_head(&name).as_deref() == Some(head.as_str()) && !checked_out() {
                ups.push(delete_branch(&name, &head));
            }
            repo.update_local(&ups)
        } else {
            repo.push(&ups)
        };
        match written {
            Ok(()) => {
                cleanup_local(repo, &name, &head);
                if !opts.local_only {
                    crate::locks::try_release(repo, &name)?;
                    journal::try_push_journals(repo)?;
                }
                let pulled = if opts.auto_pull {
                    super::autopull::after_merge(repo, &name)
                } else {
                    super::autopull::Report { updated: vec![], skipped: vec![] }
                };
                r.commit = Some(squash);
                r.journals = sessions;
                r.auto_pull = pulled.json();
                return Ok((r, title, Some(pulled)));
            }
            Err(e) if e.slug == "remote_moved" => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    let main = repo.main_head();
    Err(last
        .map(|e| {
            let mut data = e.0.data;
            if let Value::Object(o) = &mut data {
                o.insert("main".into(), json!(main));
            }
            Error::new(CONFLICT, "main_moved", "main kept moving; try again").data(data)
        })
        .expect("retried"))
}

/// A branch that can land at all: open, with no files left conflicted.
fn check_open(m: &BranchMeta) -> Result<()> {
    let name = &m.name;
    match m.status {
        Status::Open if m.conflicts.is_empty() => Ok(()),
        Status::Open => Err(meta::unresolved(m)),
        Status::Merged => Err(Error::new(USAGE, "already_merged", format!("{name} is already merged"))),
        Status::Closed => {
            Err(Error::new(USAGE, "closed", format!("{name} is closed")).next(format!("spruce branch reopen {name}")))
        }
    }
}

fn changes_nothing(repo: &Repo, name: &str) -> Error {
    Error::new(USAGE, "empty", format!("{name} changes nothing relative to {}", repo.main))
        .next(format!("spruce close {name}"))
}

/// Main as it will be while branches land on it one after the other. What that takes is written to a folder of its own,
/// gone in the end: no ref and no object of the repository changes.
struct Ahead {
    q: Quarantine,
    main: String,
}

impl Ahead {
    fn new(repo: &Repo, main: &str) -> Result<Ahead> {
        Ok(Ahead { q: Quarantine::to_look(&repo.git)?, main: main.to_string() })
    }

    /// The tree `head` of the task `m` merges to, as its landing would compute it; a stacked one after its parent.
    fn tree(&self, repo: &Repo, m: &BranchMeta, head: &str) -> Result<String> {
        let base = crate::stack::parent(repo, m)?.and(m.parent_head.clone());
        let onto = Onto { main: &self.main, base: base.as_deref(), certified: true };
        Ok(merged_tree(repo, self.q.git(), &m.name, head, onto)?.0)
    }

    fn land(&mut self, tree: &str) -> Result<()> {
        self.main = self.q.git().commit_tree(tree, std::slice::from_ref(&self.main), "ahead")?;
        Ok(())
    }

    /// The tree of main.
    fn now(&self) -> Result<String> {
        self.q.git().run(&["rev-parse", &format!("{}^{{tree}}", self.main)])
    }
}

/// What path owners say to landing `head` of the task `m`, whose record is the commit `record`, on main as it is here,
/// after the open branches it is stacked on. `None`: there are no rules, neither on main nor in the branch.
pub(crate) fn owners_ahead(repo: &Repo, m: &BranchMeta, record: &str, head: &str) -> Result<Option<PathOwners>> {
    let Some(main) = repo.main_head() else { return Ok(None) };
    let rules = |c: &str| Ok::<_, Error>(owners::Source::of(&repo.git, c)?.protects());
    if !rules(&main)? && !rules(head).unwrap_or(false) {
        return Ok(None);
    }
    let mut ahead = Ahead::new(repo, &main)?;
    // a conflict: what would land is not known before it is resolved
    let tree = |ahead: &Ahead, m: &BranchMeta, head: &str| match ahead.tree(repo, m, head) {
        Err(e) if e.slug == "conflict" => {
            let paths = match &e.kind {
                crate::ErrorKind::Conflict { paths } => paths.join(", "),
                _ => String::new(),
            };
            Ok(Err(format!("{} in {paths}", e.message)))
        }
        t => t.map(Ok),
    };
    let chain = crate::stack::chain(repo, &m.name)?;
    for below in &chain[..chain.len() - 1] {
        let (p, _) = meta::read(&repo.git, below)?.ok_or_else(|| meta::not_found(below))?;
        match tree(&ahead, &p, &crate::stack::head_of(repo, &p))? {
            Ok(t) => ahead.land(&t)?,
            Err(why) => return Ok(Some(PathOwners::unknown(&m.name, why))),
        }
    }
    match tree(&ahead, m, head)? {
        Ok(t) => owners::evaluate(ahead.q.git(), &m.name, Some(record), &ahead.main, &t),
        Err(why) => Ok(Some(PathOwners::unknown(&m.name, why))),
    }
}

/// The merge policy allows every branch of `chain`, else what is in the way of any of them is one refusal: asked before
/// the first of them lands, of path owners on main as the ones before would leave it. Each landing asks again.
fn check_policy(repo: &Repo, chain: &[String], opts: &MergeOpts) -> Result<()> {
    let main = repo.main_head();
    let (mut found, mut stack, mut rules) = (vec![], vec![], false);
    for name in chain {
        let (m, record) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
        check_open(&m)?;
        let head = head_to_land(repo, name, opts, false)?;
        found.extend(policy::blockers_at(repo, &m, &record, &head, main.as_deref()));
        rules |= owners::Source::of(&repo.git, &head)?.protects();
        stack.push((m, record, head));
    }
    let mut stop = None;
    if let Some(main) = main {
        let mut protected = owners::Source::of(&repo.git, &main)?.protects();
        if protected || rules {
            let mut ahead = Ahead::new(repo, &main)?;
            for (m, record, head) in &stack {
                let tree = match ahead.tree(repo, m, head) {
                    Ok(t) if t == ahead.now()? => Err(changes_nothing(repo, &m.name)),
                    t => t,
                };
                let tree = match tree {
                    Ok(t) => t,
                    // the owners of what comes after cannot be asked: with rules nothing of the stack lands, without
                    // them it lands up to here, as it always did
                    Err(e) => {
                        stop = protected.then_some(e);
                        break;
                    }
                };
                let owners = owners::evaluate(ahead.q.git(), &m.name, Some(record), &ahead.main, &tree)?;
                found.extend(policy::owner_blockers(repo, m, Some(record), head, owners.as_ref()));
                ahead.land(&tree)?;
                protected |= owners::Source::of(ahead.q.git(), &ahead.main)?.protects();
            }
        }
    }
    policy::settle(found, opts.override_reason.as_deref())?;
    stop.map_or(Ok(()), Err)
}

/// Safe mode: every commit `head` has over `main`, and the records of the branch (their history too), are clean. What
/// was pushed before is looked at as well: the landing vouches for it, and a secret taken out before the tip is still
/// one.
fn check_source(repo: &Repo, name: &str, head: &str, record: &str, main: &str) -> Result<()> {
    let Some(g) = &repo.guard else { return Ok(()) };
    let mut batch = g.batch();
    let sources = [(format!("refs/heads/{name}"), head.to_string()), (meta_ref(name), record.to_string())];
    crate::safe::history::walk(&repo.git, &sources, &[main.to_string()], &mut batch)?;
    batch.done("landing")
}

/// Safe mode: the branches of `chain` could be landed now, one after the other, each onto what the one before leaves.
/// Asked before the first of them (or the news of its PR) is written: what the last one would be refused for then
/// refuses them all. Where a landing would stop for another reason, a conflict say, it says so itself, and what comes
/// after it is not landed.
fn check_landings(repo: &Repo, chain: &[String], opts: &MergeOpts) -> Result<()> {
    let Some(before) = repo.main_head().filter(|_| repo.is_safe()) else { return Ok(()) };
    crate::journal_sync::check(repo)?;
    crate::locks::check_release(repo, chain)?;
    let q = Quarantine::new(&repo.git)?;
    let mut main = before.clone();
    for name in chain {
        let (m, record) = meta::read(&repo.git, name)?.ok_or_else(|| meta::not_found(name))?;
        let current = repo.current_branch().as_deref() == Some(name.as_str());
        let Ok(head) = head_to_land(repo, name, opts, current) else { break };
        check_source(repo, name, &head, &record, &before)?;
        // (its parent has landed by then)
        let base = crate::stack::parent(repo, &m)?.and(m.parent_head.clone());
        let onto = Onto { main: &main, base: base.as_deref(), certified: true };
        let (tree, _) = match merged_tree(repo, q.git(), name, &head, onto) {
            Err(e) if !crate::safe::is_refusal(&e) => break,
            merged => merged?,
        };
        let sessions = crate::journal_store::project_sessions(repo, name);
        let msg = message(repo, &m, &record, &head, &sessions, None, opts);
        main = q.git().commit_tree(&tree, &[main], &msg)?;
    }
    Ok(())
}

/// The commit of `name` a landing takes: the one the caller named, else what is published (see [`MergeOpts::head`]).
fn head_to_land(repo: &Repo, name: &str, opts: &MergeOpts, current: bool) -> Result<String> {
    if let Some(h) = &opts.head {
        let found = repo.git.rev(&format!("{h}^{{commit}}"));
        return found.ok_or_else(|| Error::not_found("commit", format!("no commit {h}")));
    }
    let found = if opts.local_only {
        repo.local_head(name).or_else(|| repo.remote_head(name))
    } else if opts.offline && current {
        repo.head()
    } else {
        repo.remote_head(name)
    };
    found.ok_or_else(|| Error::new(USAGE, "unpublished", format!("{name} has no pushed commits")).next("spruce push"))
}

/// The message of the squash commit that lands `head` of the task `m`, whose record is the commit `record`. `review`:
/// the record again, when path owners had a say by it ([`landing::REVIEW`](crate::landing::REVIEW)).
fn message(
    repo: &Repo,
    m: &BranchMeta,
    record: &str,
    head: &str,
    sessions: &[String],
    review: Option<&str>,
    opts: &MergeOpts,
) -> String {
    let by = repo.identity_string();
    let landed = BranchMeta { ready_head: Some(head.to_string()), merged_by: Some(by.clone()), ..m.clone() };
    let mut msg = format!("{}\n\n{}", m.description.trim(), meta::trailers(&landed));
    if let Some(r) = review {
        msg.push_str(&format!("{}: {r}\n", crate::landing::REVIEW));
    }
    for s in sessions {
        msg.push_str(&format!("Spruce-Journal: {s}\n"));
    }
    if let Some(pr) = &m.pr {
        let d = crate::pr::discussion_at(repo, record);
        for (k, v) in crate::pr::trailers_of(pr, d.as_ref(), &crate::pr::email_of(&by)) {
            if !opts.trailers.iter().any(|(ok, ov)| ok.eq_ignore_ascii_case(&k) && ov.trim() == v) {
                msg.push_str(&format!("{k}: {v}\n"));
            }
        }
    }
    for (k, v) in &opts.trailers {
        msg.push_str(&format!("{k}: {}\n", v.trim()));
    }
    msg
}

/// What a branch is merged into.
struct Onto<'a> {
    main: &'a str,
    /// The merge base to use, for a stacked branch.
    base: Option<&'a str>,
    certified: bool,
}

/// The tree of `head` merged into main, written by `git`, and the files the structural driver merged; a conflict is an
/// error with its paths and the main it was merged with.
fn merged_tree(repo: &Repo, git: &Git, name: &str, head: &str, onto: Onto) -> Result<(String, Vec<String>)> {
    let Onto { main, base, certified } = onto;
    // the lock-file merge driver regenerates locks from this merge's two sides
    let mut mt = vec!["merge-tree".to_string(), "--write-tree".into(), "--name-only".into(), "--no-messages".into()];
    if let Some(b) = base {
        mt.push(format!("--merge-base={b}"));
    }
    mt.push(main.to_string());
    mt.push(head.to_string());
    let mt: Vec<&str> = mt.iter().map(String::as_str).collect();
    // the code merge driver lists the files it merged by declarations
    let log = crate::lockmerge::StructuralLog::new(repo);
    let git = git
        .with_env(crate::lockmerge::OURS_ENV, main)
        .with_env(crate::lockmerge::THEIRS_ENV, head)
        .with_env(crate::lockmerge::STRUCTURAL_ENV, &log.path());
    let out = crate::safe::quarantine::merge_tree(&git, &mt, "merge")?;
    let structural = log.take();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines();
    let tree = lines.next().unwrap_or("").to_string();
    match out.status.code() {
        Some(0) => Ok((tree, structural)),
        Some(1) => {
            let mut paths: Vec<String> = lines.filter(|l| !l.is_empty()).map(String::from).collect();
            paths.dedup();
            let data = json!({ "conflict_paths": paths, "certified": certified, "main": main });
            Err(Error::conflict(paths, format!("{name} conflicts with {}", repo.main))
                .data(data)
                .next(format!("spruce switch {name}"))
                .next("spruce pull")
                .next("spruce push"))
        }
        _ => Err(Error::new(GENERAL, "merge_tree", String::from_utf8_lossy(&out.stderr).trim().to_string())),
    }
}

/// `spruce merge --stack NAME`: land the open branches it is stacked on, bottom first, then NAME.
pub fn merge_stack(repo: &Repo, name: String) -> Result<Out> {
    merge_stack_with(repo, name, None)
}

/// [`merge_stack`] with an [override](MergeOpts::override_reason) of the merge policy for every branch that needs one.
pub fn merge_stack_with(repo: &Repo, name: String, override_reason: Option<String>) -> Result<Out> {
    let opts = MergeOpts { override_reason, ..MergeOpts::default() };
    policy::check_reason(repo, opts.override_reason.as_deref())?;
    repo.fetch()?;
    let chain = crate::stack::chain(repo, &name)?;
    // the whole stack before the first of it lands
    check_policy(repo, &chain, &opts)?;
    check_landings(repo, &chain, &opts)?;
    let mut lines = vec![];
    let mut landed = vec![];
    for b in &chain {
        let out = merge_in(repo, b.clone(), &opts)?;
        lines.push(out.human.lines().next().unwrap_or_default().to_string());
        let over = &out.data["policy_override"];
        if let Ok(o) = serde_json::from_value::<PolicyOverride>(over.clone()) {
            lines.push(format!("overrode the merge policy ({})", o.human()));
        }
        landed.push(json!({ "branch": b, "commit": out.data["commit"], "policy_override": over,
                            "path_owners": out.data["path_owners"] }));
    }
    Ok(Out::new(lines.join("\n"), json!({ "merged": chain, "landings": landed })).next("spruce start \"<summary>\""))
}
