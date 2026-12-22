//! A session's history with the paths each step changed, read fast and without opening a [`Repo`](crate::Repo).
//!
//! A history view (CM's `history list` / `history tools`) asks for the same journals again and again. [`Reader`]
//! answers from the repository's files and from memory:
//!
//! - [`Reader::open`] finds the git directory and the common one from the files (`.git` folder, a `.git` file's
//!   `gitdir:`, `commondir`); it starts no git process and reads no git config.
//! - [`Reader::sessions`] lists sessions by prefix from the loose refs and `packed-refs` under
//!   `refs/spruce/journal/` and `refs/spruce/journal-meta/`.
//! - [`Reader::steps`] gives each event of a session with the paths its snapshot changed: compared with the
//!   previous snapshot of the session, else with the snapshot's parent (as [`step_diff`](crate::journal::step_diff)).
//!   The tips and events are read from the ref files and loose objects; the paths of all new steps come from one
//!   `git diff-tree --stdin`. The answer is kept in memory by the journal tip's event blob: a call on a journal
//!   that did not change starts no git process, a grown journal computes only its new steps.
//!
//! Sessions kept outside the project's git objects ([`crate::journal_store`]) are read the same way: `local` ones from
//! their files, those of a journal repository from its own git database. Where several sources have a session, its
//! name has the source in front (`local:<session>`); [`Reader::source_of`] tells the source of any.
//!
//! Where the files cannot tell (packed objects after `git gc`, reftable, SHA-256, `GIT_DIR` and the like in the
//! environment), git is asked, with the same answer.

use crate::error::{Error, GENERAL, Result};
use crate::git::{Files, Git, classify};
use crate::journal::{Event, FORMAT, PREFIX};
use crate::journal_store::{self as store, LocalStore, View};
use crate::journal_sync::META_PREFIX;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// One step of a session: its journal commit, its event and the paths its snapshot changed.
#[derive(Clone, Debug, serde::Serialize)]
pub struct HistoryStep {
    /// The journal commit of the step (in the `local` source, which has no commits: the id of its event).
    pub commit: String,
    pub event: Event,
    /// The paths that differ between the previous snapshot of the session (else the snapshot's parent) and this
    /// step's snapshot, as `git diff --name-only --no-renames` lists them (a rename gives the old and the new path)
    /// but never quoted. Empty for a step without a snapshot, a snapshot that is the first commit of the
    /// repository, and a snapshot whose objects are not in this clone (a fetched metadata copy).
    pub paths: Vec<String>,
}

/// The steps of a session, oldest first, shared with the reader's memory.
pub type HistorySteps = Arc<Vec<HistoryStep>>;

/// Reads journal sessions of one clone; see the [module](self) documentation.
#[derive(Clone, Debug)]
pub struct Reader {
    git: Git,
    /// (git dir, common git dir) found from the files; `None`: only git knows.
    dirs: Option<(PathBuf, PathBuf)>,
    /// The memory's key for this repository: its common git dir (else the clone path).
    key: PathBuf,
    /// The journal store of another repository: git of the project, able to read the store's objects. Snapshots
    /// there have no parent and name the project commit they were taken on.
    private: Option<Git>,
}

/// Where a session is.
enum Place {
    Project,
    Local(LocalStore),
    /// The git database of a journal repository.
    Remote(Box<Reader>),
}

fn unknown_source(id: &str) -> Error {
    Error::new(crate::error::USAGE, "unknown_source", format!("no journal source '{}'", crate::journal_dest::scrub(id)))
        .next("spruce journal sources")
}

impl Reader {
    /// A reader for the clone (or worktree, or bare repository) at `clone`. `git_env` goes to every git process it
    /// starts, as `Options::git_env` does. Never fails: a path the files do not explain is left to git.
    pub fn open(clone: impl AsRef<Path>, git_env: Vec<(String, String)>) -> Reader {
        let clone = clone.as_ref();
        let dirs = git_dirs(clone);
        let key = dirs.as_ref().map(|(_, c)| c.as_path()).unwrap_or(clone);
        let key = key.canonicalize().unwrap_or_else(|_| key.to_path_buf());
        Reader { git: Git::with_envs(clone, git_env), dirs, key, private: None }
    }

    /// The places beside the project's git objects, with their source ids. Costs a look at two folders.
    fn others(&self) -> Vec<(String, Place)> {
        if self.private.is_some() {
            return vec![];
        }
        let asked;
        let common = match &self.dirs {
            Some((_, c)) => c,
            None => match self.git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
                Ok(c) => {
                    asked = PathBuf::from(c);
                    &asked
                }
                Err(_) => return vec![],
            },
        };
        let local = LocalStore::of_common(common).map(|l| (store::LOCAL.to_string(), Place::Local(l)));
        let remotes = store::remote_dirs(common).into_iter().map(|(dir, id, _)| {
            let view = View::of(dir.join("objects"));
            let reader = Reader {
                git: Git::with_envs(&dir, self.git.envs().to_vec()).only_in(&dir),
                private: Some(store::reading(&self.git, &[&view])),
                key: dir.canonicalize().unwrap_or_else(|_| dir.clone()),
                dirs: Some((dir.clone(), dir)),
            };
            (id, Place::Remote(Box::new(reader)))
        });
        local.into_iter().chain(remotes).collect()
    }

    fn has(&self, session: &str) -> Result<bool> {
        let tips = self.tips(&[format!("{PREFIX}{session}"), format!("{META_PREFIX}{session}")])?;
        Ok(tips.iter().any(|t| t.is_some()))
    }

    /// Where `session` (`[<source>:]<session>`) is, with the source's id. One that is nowhere is looked for in the
    /// project; one in several sources is an error that names them.
    fn place(&self, session: &str) -> Result<(String, Place)> {
        let (source, bare) = store::split(session);
        match source {
            Some(store::NORMAL) => return Ok((store::NORMAL.into(), Place::Project)),
            Some(s) => return self.others().into_iter().find(|(id, _)| id == s).ok_or_else(|| unknown_source(s)),
            None => {}
        }
        let mut hits = vec![];
        for (id, p) in self.others() {
            let has = match &p {
                Place::Local(l) => l.last(bare).is_some(),
                Place::Remote(r) => r.has(bare)?,
                Place::Project => false,
            };
            if has {
                hits.push((id, p));
            }
        }
        if !hits.is_empty() && self.has(bare)? {
            hits.insert(0, (store::NORMAL.into(), Place::Project));
        }
        match hits.len() {
            0 => Ok((store::NORMAL.into(), Place::Project)),
            1 => Ok(hits.remove(0)),
            _ => Err(store::ambiguous(bare, &hits.iter().map(|(id, _)| format!("{id}:{bare}")).collect::<Vec<_>>())),
        }
    }

    /// The journal source of a session as [`Reader::sessions`] names it: `normal`, `local` or `remote-<hash>`.
    pub fn source_of(&self, session: &str) -> Result<String> {
        self.place(session).map(|(id, _)| id)
    }

    /// The files reader, when the files can answer for this repository now.
    fn files(&self) -> Option<Files<'_>> {
        let (git_dir, common) = self.dirs.as_ref()?;
        Files::new(git_dir, common, self.git.envs())
    }

    /// The sessions whose name starts with `prefix` (e.g. `<ticket>-run-`), full journals and metadata copies, each
    /// once, sorted by name. Those of every source, with `<source>:` in front where several have the session; with
    /// `<source>:` in front of the prefix, that source's.
    pub fn sessions(&self, prefix: &str) -> Result<Vec<String>> {
        let (source, bare) = store::split(prefix);
        let others = match source {
            Some(store::NORMAL) => vec![],
            _ => self.others(),
        };
        if let Some(s) = source.filter(|s| *s != store::NORMAL && !others.iter().any(|(id, _)| id == s)) {
            return Err(unknown_source(s));
        }
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if source.is_none_or(|s| s == store::NORMAL) {
            for s in self.own_sessions(bare)? {
                found.entry(s).or_default().push(store::NORMAL.into());
            }
        }
        for (id, p) in others.into_iter().filter(|(id, _)| source.is_none_or(|s| s == id)) {
            let names = match p {
                Place::Local(l) => l.names().into_iter().filter(|s| s.starts_with(bare)).collect(),
                Place::Remote(r) => r.own_sessions(bare)?,
                Place::Project => vec![],
            };
            for s in names {
                found.entry(s).or_default().push(id.clone());
            }
        }
        let name = |s: String, ids: Vec<String>| match (source, ids.len()) {
            (None, 1) => vec![s],
            _ => ids.iter().map(|id| format!("{id}:{s}")).collect(),
        };
        Ok(found.into_iter().flat_map(|(s, ids)| name(s, ids)).collect())
    }

    /// The sessions in the refs of this repository.
    fn own_sessions(&self, prefix: &str) -> Result<Vec<String>> {
        let from_files = self.files().and_then(|f| {
            let mut names: Vec<String> = f.refs_under(PREFIX)?.into_keys().collect();
            names.extend(f.refs_under(META_PREFIX)?.into_keys());
            Some(names)
        });
        let names = match from_files {
            Some(n) => n,
            None => self
                .git
                .run(&["for-each-ref", "--format=%(refname)", PREFIX, META_PREFIX])?
                .lines()
                .map(String::from)
                .collect(),
        };
        let found: BTreeSet<String> = names
            .iter()
            .filter_map(|r| r.strip_prefix(PREFIX).or_else(|| r.strip_prefix(META_PREFIX)))
            .filter(|s| s.starts_with(prefix))
            .map(String::from)
            .collect();
        Ok(found.into_iter().collect())
    }

    /// Every step of `session`, oldest first, with the paths it changed. Reads the full journal, or the metadata
    /// copy when that is all there is or it is further along (as [`journal::events`](crate::journal::events)).
    /// Empty when there is no such session; an error when several sources have it and none is named.
    pub fn steps(&self, session: &str) -> Result<HistorySteps> {
        let bare = store::split(session).1;
        match self.place(session)?.1 {
            Place::Project => self.own_steps(bare),
            Place::Remote(r) => r.own_steps(bare),
            Place::Local(l) => self.local_steps(&l, bare),
        }
    }

    /// [`steps`](Self::steps) of a session in ordinary files.
    fn local_steps(&self, l: &LocalStore, session: &str) -> Result<HistorySteps> {
        let evs = l.events(session)?;
        let Some((id, event)) = evs.last() else { return Ok(Arc::new(vec![])) };
        let ckey = (self.key.clone(), format!("{}:{session}", store::LOCAL));
        let known = cache().lock().ok().and_then(|c| c.get(&ckey).cloned());
        if let Some(k) = known.as_ref().filter(|k| k.tip.commit == *id) {
            return Ok(k.steps.clone());
        }
        let grown = known.filter(|k| {
            k.steps.len() < evs.len() && k.steps.iter().zip(evs.iter()).all(|(s, (id, _))| s.commit == *id)
        });
        let mut all = grown.map(|k| k.steps.as_ref().clone()).unwrap_or_default();
        let new = &evs[all.len()..];
        let prev = all.iter().rev().find_map(|s| s.event.snapshot.clone());
        let snaps: Vec<&str> = prev.iter().map(String::as_str).chain(snapshots(new)).collect();
        let paths = if snaps.is_empty() {
            vec![vec![]; new.len()]
        } else {
            let view = l.materialize_trees(&snaps)?;
            let git = store::reading(&self.git, &[&view]);
            let r = Reader { private: Some(git), ..self.clone() };
            r.paths(prev.clone(), new, &|s| l.base_of(s))?
        };
        let step = |((id, e), paths): (&(String, Event), Vec<String>)| HistoryStep {
            commit: id.clone(),
            event: e.clone(),
            paths,
        };
        all.extend(new.iter().zip(paths).map(step));
        let steps = Arc::new(all);
        if let Ok(mut c) = cache().lock() {
            if c.len() >= 512 {
                c.clear();
            }
            let tip = Tip { commit: id.clone(), blob: id.clone(), event: event.clone() };
            c.insert(ckey, Known { tip, steps: steps.clone() });
        }
        Ok(steps)
    }

    /// The project commit a snapshot of this journal store was taken on.
    fn base_of(&self, snapshot: &str) -> Option<String> {
        store::base_line(&self.git.run_bytes(&["cat-file", "commit", snapshot], None).ok()?)
    }

    /// [`steps`](Self::steps) of a session in the refs of this repository.
    fn own_steps(&self, session: &str) -> Result<HistorySteps> {
        let refs = [format!("{PREFIX}{session}"), format!("{META_PREFIX}{session}")];
        let tips = self.tips(&refs)?;
        let pick = match (&tips[0], &tips[1]) {
            (Some(f), Some(m)) if m.event.seq > f.event.seq => 1,
            (None, Some(_)) => 1,
            (Some(_), _) => 0,
            (None, None) => return Ok(Arc::new(vec![])),
        };
        let tip = tips[pick].clone().expect("picked");
        let refname = &refs[pick];
        let ckey = (self.key.clone(), refname.clone());
        let known = cache().lock().ok().and_then(|c| c.get(&ckey).cloned());
        let steps = match known {
            Some(k) if k.tip.blob == tip.blob => return Ok(k.steps),
            Some(k) if k.tip.event.seq < tip.event.seq => match self.grow(&k, &tip)? {
                Some(steps) => steps,
                // a rewritten journal (seq gap or overlap, another chain): read again from scratch
                None => self.read_all(&tip)?,
            },
            _ => self.read_all(&tip)?,
        };
        let steps = Arc::new(steps);
        if let Ok(mut c) = cache().lock() {
            // bounded as `journal::events`: forget everything past what a viewer needs
            if c.len() >= 512 {
                c.clear();
            }
            c.insert(ckey, Known { tip, steps: steps.clone() });
        }
        Ok(steps)
    }

    /// The tip of each ref (`None`: no such ref, or no readable event): from memory when its commit was read
    /// before, else from the loose objects, else from one `git cat-file --batch`.
    fn tips(&self, refs: &[String; 2]) -> Result<[Option<Tip>; 2]> {
        let files = self.files();
        let ids: [Option<Option<String>>; 2] = match &files {
            Some(f) => [f.ref_id(&refs[0]), f.ref_id(&refs[1])],
            None => [None, None],
        };
        let mut tips: [Option<Tip>; 2] = [None, None];
        let mut ask = vec![];
        for i in 0..2 {
            let Some(id) = &ids[i] else {
                ask.push(i);
                continue;
            };
            let Some(commit) = id else { continue };
            let known = tip_cache().lock().ok().and_then(|c| c.get(&(self.key.clone(), commit.clone())).cloned());
            if let Some(t) = known {
                tips[i] = t;
                continue;
            }
            match files.as_ref().and_then(|f| tip_from_files(f, commit)) {
                Some(t) => {
                    self.remember_tip(commit, &t);
                    tips[i] = t;
                }
                None => ask.push(i),
            }
        }
        if ask.is_empty() {
            return Ok(tips);
        }
        // one git process for every tip the files could not give: (index, commit id when known)
        let mut specs = vec![];
        for &i in &ask {
            match &ids[i] {
                Some(Some(c)) => specs.push(format!("{c}:event.json")),
                _ => specs.extend([refs[i].clone(), format!("{}:event.json", refs[i])]),
            }
        }
        let got = self.git.read_many_ids(&specs)?;
        let mut at = 0;
        for i in ask {
            let commit = match &ids[i] {
                Some(Some(c)) => Some(c.clone()),
                _ => {
                    at += 1;
                    got.get(at - 1).cloned().flatten().map(|(id, _)| id)
                }
            };
            let ev = got.get(at).cloned().flatten();
            at += 1;
            tips[i] = match (commit, ev) {
                (Some(commit), Some((blob, bytes))) => {
                    let tip = serde_json::from_slice::<Event>(&bytes).ok().map(|event| Tip {
                        commit: commit.clone(),
                        blob,
                        event,
                    });
                    self.remember_tip(&commit, &tip);
                    tip
                }
                _ => None,
            };
        }
        Ok(tips)
    }

    /// Keeps the tip read for the journal commit `commit` (a commit's event never changes), for both refs of a
    /// session: the one [`steps`](Self::steps) does not pick is looked at again on every call.
    fn remember_tip(&self, commit: &str, tip: &Option<Tip>) {
        if let Ok(mut c) = tip_cache().lock() {
            if c.len() >= 4096 {
                c.clear();
            }
            c.insert((self.key.clone(), commit.to_string()), tip.clone());
        }
    }

    /// The steps of a journal `known` read before and `tip` grew: only the new events are read and diffed.
    /// `None`: the journal does not continue `known` (rewritten).
    fn grow(&self, known: &Known, tip: &Tip) -> Result<Option<Vec<HistoryStep>>> {
        let count = tip.event.seq - known.tip.event.seq;
        let new = self.chain(&tip.commit, count)?;
        let continues = new.len() as u64 == count
            && new.first().is_some_and(|l| l.first_parent.as_deref() == Some(known.tip.commit.as_str()))
            && new.iter().zip(known.tip.event.seq + 1..).all(|(l, seq)| l.event.as_ref().is_some_and(|e| e.seq == seq));
        if !continues {
            return Ok(None);
        }
        let new: Vec<(String, Event)> = new.into_iter().filter_map(|l| Some((l.commit, l.event?))).collect();
        check_formats(&new)?;
        let prev = known.steps.iter().rev().find_map(|s| s.event.snapshot.clone());
        let paths = self.paths(prev, &new, &|s| self.base_of(s))?;
        let mut all = known.steps.as_ref().clone();
        all.extend(new.into_iter().zip(paths).map(|((commit, event), paths)| HistoryStep { commit, event, paths }));
        Ok(Some(all))
    }

    /// Every step of the journal at `tip`.
    fn read_all(&self, tip: &Tip) -> Result<Vec<HistoryStep>> {
        let evs: Vec<(String, Event)> =
            self.chain(&tip.commit, tip.event.seq)?.into_iter().filter_map(|l| Some((l.commit, l.event?))).collect();
        check_formats(&evs)?;
        let paths = self.paths(None, &evs, &|s| self.base_of(s))?;
        Ok(evs.into_iter().zip(paths).map(|((commit, event), paths)| HistoryStep { commit, event, paths }).collect())
    }

    /// The `count` journal commits that end in `tip` along first parents, oldest first. The chain of events is
    /// exactly `seq` long: it stops there instead of walking on from the first event's snapshot parent into the
    /// code history. From the loose objects, else `git rev-list` and one `git cat-file --batch`.
    fn chain(&self, tip: &str, count: u64) -> Result<Vec<Link>> {
        if count == 0 {
            return Ok(vec![]);
        }
        if let Some(links) = self.files().and_then(|f| chain_from_files(&f, tip, count)) {
            return Ok(links);
        }
        let n = format!("--max-count={count}");
        let list = self.git.run(&["rev-list", "--first-parent", "--reverse", "--parents", &n, tip])?;
        let rows: Vec<Vec<&str>> =
            list.lines().filter(|l| !l.is_empty()).map(|l| l.split(' ').collect::<Vec<_>>()).collect();
        let specs: Vec<String> = rows.iter().map(|r| format!("{}:event.json", r[0])).collect();
        let blobs = self.git.read_many(&specs)?;
        Ok(rows
            .into_iter()
            .zip(blobs)
            .map(|(r, b)| Link {
                commit: r[0].to_string(),
                first_parent: r.get(1).map(|p| p.to_string()),
                event: b.and_then(|b| serde_json::from_slice::<Event>(&b).ok()),
            })
            .collect())
    }

    /// The paths each of `evs` changed, `prev` the last snapshot before them in the session: one
    /// `git diff-tree --stdin` for all of them (none when no step needs one). `base`: what the first snapshot of a
    /// journal store is compared with.
    fn paths(
        &self,
        mut prev: Option<String>,
        evs: &[(String, Event)],
        base: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Vec<Vec<String>>> {
        // each step's line of input (`<from> <to>`, or `<to>` for its first parent), the same line asked once
        let mut lines: Vec<String> = vec![];
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut of_step: Vec<Option<usize>> = vec![];
        for (_, e) in evs {
            let Some(snap) = e.snapshot.as_deref().filter(|s| is_hex_id(s)) else {
                of_step.push(None);
                continue;
            };
            let line = match prev.as_deref() {
                Some(p) if p == snap => None, // the snapshot was reused: nothing changed
                Some(p) => Some(format!("{p} {snap}")),
                None if self.private.is_some() => base(snap).map(|b| format!("{b} {snap}")),
                None => Some(snap.to_string()),
            };
            of_step.push(line.map(|l| {
                *index.entry(l.clone()).or_insert_with(|| {
                    lines.push(l);
                    lines.len() - 1
                })
            }));
            prev = Some(snap.to_string());
        }
        let found = self.diff_tree(&lines)?;
        Ok(of_step.into_iter().map(|i| i.map(|i| found[i].clone()).unwrap_or_default()).collect())
    }

    /// `git diff-tree --stdin` of `lines`: the paths of each. A line whose objects this clone lacks (a metadata
    /// copy fetched without its snapshots) gives none; finding them out costs a second and a third process.
    fn diff_tree(&self, lines: &[String]) -> Result<Vec<Vec<String>>> {
        if lines.is_empty() {
            return Ok(vec![]);
        }
        if let Ok(found) = self.diff_tree_once(lines)? {
            return Ok(found);
        }
        let ids: Vec<String> = lines.iter().flat_map(|l| l.split(' ')).map(String::from).collect();
        let input: String = ids.iter().map(|i| format!("{i}\n")).collect();
        let out =
            self.git().output(&["cat-file", "--batch-check=%(objectname) %(objecttype)"], Some(input.as_bytes()))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let present: BTreeSet<&str> =
            text.lines().filter_map(|l| l.split_once(' ')).filter(|(_, t)| *t == "commit").map(|(id, _)| id).collect();
        let kept: Vec<usize> =
            (0..lines.len()).filter(|&i| lines[i].split(' ').all(|id| present.contains(id))).collect();
        let ask: Vec<String> = kept.iter().map(|&i| lines[i].clone()).collect();
        let mut found = vec![vec![]; lines.len()];
        if ask.is_empty() {
            return Ok(found);
        }
        let got = self.diff_tree_once(&ask)??;
        for (i, paths) in kept.into_iter().zip(got) {
            found[i] = paths;
        }
        Ok(found)
    }

    /// One `git diff-tree --stdin`: `Ok(Err)` when git refused (a missing object).
    fn diff_tree_once(&self, lines: &[String]) -> Result<std::result::Result<Vec<Vec<String>>, Error>> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        // --always: a header (the line's first id) for every line, also with no paths; --diff-merges: a snapshot
        // is compared with its first parent, as `<snap>^`; --no-renames: `diff.renames` does not matter
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--always",
            "--diff-merges=first-parent",
            "--stdin",
        ];
        let out = self.git().output(&args, Some(input.as_bytes()))?;
        if !out.status.success() {
            return Ok(Err(classify(&args, &out)));
        }
        let heads: Vec<&str> = lines.iter().map(|l| l.split(' ').next().unwrap_or_default()).collect();
        let mut found = vec![vec![]; lines.len()];
        let mut cur: Option<usize> = None;
        for tok in out.stdout.split(|&b| b == 0).filter(|t| !t.is_empty()) {
            let tok = String::from_utf8_lossy(tok);
            // the next header (a path that is the very id of a later line's snapshot cannot be told apart)
            let next = cur.map_or(0, |c| c + 1);
            if let Some(j) = (next..heads.len()).find(|&j| heads[j] == tok) {
                cur = Some(j);
                continue;
            }
            match cur {
                Some(c) => found[c].push(tok.into_owned()),
                None => {
                    return Err(Error::new(GENERAL, "git", format!("git diff-tree answered {tok} before a header")));
                }
            }
        }
        Ok(Ok(found))
    }

    /// Git for the diff: never fetches a missing object from a promisor remote.
    fn git(&self) -> Git {
        self.private.as_ref().unwrap_or(&self.git).with_env("GIT_NO_LAZY_FETCH", "1")
    }
}

fn snapshots(evs: &[(String, Event)]) -> impl Iterator<Item = &str> {
    evs.iter().filter_map(|(_, e)| e.snapshot.as_deref())
}

/// A journal tip: its commit, the blob of its `event.json` and the event.
#[derive(Clone, Debug)]
struct Tip {
    commit: String,
    blob: String,
    event: Event,
}

/// What memory keeps of a journal.
#[derive(Clone)]
struct Known {
    tip: Tip,
    steps: HistorySteps,
}

/// One journal commit of a chain: its first parent and its event (`None`: unreadable).
struct Link {
    commit: String,
    first_parent: Option<String>,
    event: Option<Event>,
}

type Cache = HashMap<(PathBuf, String), Known>;

/// Journals already read in this process: (common git dir, ref) → tip and steps.
fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

type TipCache = HashMap<(PathBuf, String), Option<Tip>>;

/// Journal tips already read in this process: (common git dir, journal commit) → its tip (`None`: no readable
/// event).
fn tip_cache() -> &'static Mutex<TipCache> {
    static CACHE: OnceLock<Mutex<TipCache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The git dir and the common git dir of `clone` from its files: a `.git` folder, a `.git` file (`gitdir:`),
/// or `clone` itself when it is a git dir; `commondir` in the git dir points to the common one.
fn git_dirs(clone: &Path) -> Option<(PathBuf, PathBuf)> {
    let git_dir = match crate::journal::worktree_git_dir(clone) {
        Some(d) if d.join("HEAD").is_file() => d,
        _ if clone.join("HEAD").is_file() && clone.join("objects").is_dir() => clone.to_path_buf(),
        _ => return None,
    };
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(t) => git_dir.join(t.trim_end_matches(['\n', '\r'])),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(_) => return None,
    };
    Some((git_dir, common))
}

/// The tip event of the journal commit `commit` from the loose objects: `Some(None)` when it has no readable
/// event, `None` when the files cannot tell.
fn tip_from_files(f: &Files, commit: &str) -> Option<Option<Tip>> {
    let tree = f.commit_tree(commit)?;
    let Some(blob) = f.tree_blob(&tree, "event.json")? else { return Some(None) };
    let bytes = f.object(&blob, "blob")?;
    Some(serde_json::from_slice::<Event>(&bytes).ok().map(|event| Tip { commit: commit.to_string(), blob, event }))
}

/// [`Reader::chain`] from the loose objects; `None` when one of them is not loose.
fn chain_from_files(f: &Files, tip: &str, count: u64) -> Option<Vec<Link>> {
    let mut links = vec![];
    let mut at = Some(tip.to_string());
    while let Some(c) = at.take() {
        let (tree, parents) = f.commit_links(&c)?;
        let event = match f.tree_blob(&tree, "event.json")? {
            Some(blob) => serde_json::from_slice::<Event>(&f.object(&blob, "blob")?).ok(),
            None => None,
        };
        let first_parent = parents.into_iter().next();
        links.push(Link { commit: c, first_parent: first_parent.clone(), event });
        if (links.len() as u64) < count {
            at = first_parent;
        }
    }
    links.reverse();
    Some(links)
}

fn check_formats(evs: &[(String, Event)]) -> Result<()> {
    if let Some((c, e)) = evs.iter().find(|(_, e)| e.format > FORMAT) {
        crate::util::check_format("journal event", c, e.format, FORMAT)?;
    }
    Ok(())
}

fn is_hex_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}
