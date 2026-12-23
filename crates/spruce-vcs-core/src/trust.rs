//! The policy `verify` judges each landing by: `.spruce/people.toml`, `.spruce/verify.toml` and `[merge] agent` of
//! `.spruce/config.toml`, as the landings before it left them.
//!
//! What main had right below the first spruce landing (the boundary) is trusted as it was. From there on, a landing that
//! changes one of these files is judged by the policy before it, and only when it passes does its change count, for the
//! landings after it. A change that did not pass counts for nothing: the last trusted policy stays, whatever main's files
//! say, until a landing that passes changes the file. Order is the order of main's first parents; times play no part.

use crate::accept::{self, Accepts};
use crate::agent_landing::{self, METHOD, Rules};
use crate::error::{Error, INTEGRITY, Result, USAGE};
use crate::git::Git;
use crate::landing::{Attribution, Landing, PolicyChange, Violation, Warning};
use crate::owners;
use crate::people::{self, People};
use crate::repo::Repo;
use crate::signature::{self, Keys};
use crate::util::short;
use std::cell::OnceCell;
use std::collections::HashMap;

const FILES: [&str; 3] = [people::PATH, accept::PATH, crate::config::PATH];
const PEOPLE: usize = 0;
const ACCEPTS: usize = 1;
const CONFIG: usize = 2;

/// A file of a commit, mode and blob; `None`: the commit has no such file.
type Version = Option<(String, String)>;

fn unreadable(why: String) -> Error {
    Error::new(INTEGRITY, "policy_unreadable", format!("the policy in main's history cannot be read: {why}"))
}

/// Main's first-parent history has to be here whole: what is missing could be what a landing is judged by.
pub(crate) fn whole(repo: &Repo, all: &[Landing]) -> Result<()> {
    let cut = match std::fs::read_to_string(repo.common_dir.join("shallow")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    match all.last() {
        Some(oldest) if cut.lines().any(|l| l.trim() == oldest.commit) => {
            let why = format!(
                "this clone is shallow: the history of {} ends at {}, and what is missing may have rules for what follows",
                repo.main,
                short(&oldest.commit)
            );
            Err(Error::new(INTEGRITY, "incomplete_history", why).next("git fetch --unshallow"))
        }
        _ => Ok(()),
    }
}

/// The versions of the policy files in the checked part of main.
pub(crate) struct History {
    base: [Version; 3],
    tip: [Version; 3],
    changes: HashMap<String, Vec<(usize, Version)>>,
    texts: HashMap<String, Vec<u8>>,
}

impl History {
    /// `checked`: newest first; `below`: the commit under the last one (with nothing checked, main's head).
    pub(crate) fn read(git: &Git, checked: &[Landing], below: Option<&Landing>) -> Result<History> {
        let why = |e: Error| unreadable(e.message.clone());
        let mut base: [Version; 3] = Default::default();
        if let Some(b) = below {
            let args = [&["ls-tree", "-z", "--full-tree", &b.commit, "--"][..], &FILES].concat();
            let out = git.run(&args).map_err(why)?;
            for entry in out.split('\0') {
                // <mode> <type> <id>\t<path>
                let Some((info, path)) = entry.split_once('\t') else { continue };
                let f: Vec<&str> = info.split(' ').collect();
                if let (Some(i), [mode, _, id]) = (FILES.iter().position(|p| *p == path), &f[..]) {
                    base[i] = Some((mode.to_string(), id.to_string()));
                }
            }
        }
        let parents = checked.iter().skip(1).chain(below).map(|l| Some(l.commit.as_str())).chain([None]);
        let pairs: Vec<_> = checked.iter().map(|l| l.commit.as_str()).zip(parents).collect();
        let mut changes: HashMap<String, Vec<(usize, Version)>> = HashMap::new();
        for (commit, changed) in owners::changes_at(git, &pairs, &FILES).map_err(why)? {
            let mut to: [Option<Version>; 3] = Default::default();
            for (path, new) in changed.iter().map(owners::Change::becomes) {
                if let Some(i) = FILES.iter().position(|p| *p == path) {
                    to[i].get_or_insert(new);
                } else if let (Some(i), Some(_)) = (FILES.iter().position(|p| path.starts_with(p)), new) {
                    to[i] = Some(Some(("040000".into(), String::new()))); // a folder in its place
                }
            }
            let to = to.into_iter().enumerate().filter_map(|(i, v)| Some((i, v?))).collect();
            changes.insert(commit, to);
        }
        let mut tip = base.clone();
        for (i, v) in checked.iter().rev().filter_map(|l| changes.get(&l.commit)).flatten() {
            tip[*i] = v.clone();
        }
        // the files, each once, in one process
        let all = base.iter().chain(changes.values().flatten().map(|(_, v)| v)).flatten();
        let mut ids: Vec<String> = all.filter(|(m, _)| m.starts_with("100")).map(|(_, id)| id.clone()).collect();
        ids.sort();
        ids.dedup();
        let mut texts = HashMap::new();
        for (id, text) in ids.iter().zip(git.read_many(&ids)?) {
            let Some(text) = text else {
                return Err(unreadable(format!("the file {id} is missing in this clone")));
            };
            texts.insert(id.clone(), text);
        }
        if texts.len() != ids.len() {
            return Err(unreadable("git cat-file did not answer to the end".into()));
        }
        Ok(History { base, tip, changes, texts })
    }

    /// The text of a version of the file `i`.
    fn text(&self, i: usize, v: &Version) -> Result<Option<String>> {
        let Some((_, id)) = v else { return Ok(None) };
        let slug = if i == ACCEPTS { "bad_verify_toml" } else { "bad_people" };
        let bad = |why: &str| Error::new(USAGE, slug, format!("{}: {why}", FILES[i]));
        let bytes = self.texts.get(id).ok_or_else(|| bad("not a file"))?;
        String::from_utf8(bytes.clone()).map(Some).map_err(|_| bad("not UTF-8"))
    }

    fn people(&self, v: &Version) -> Result<Option<(People, Keys)>> {
        self.text(PEOPLE, v)?.map(|t| signature::parse(&t, people::PATH)).transpose()
    }

    fn accepts(&self, v: &Version) -> Result<Option<Accepts>> {
        self.text(ACCEPTS, v)?.map(|t| Accepts::parse_file(&t, accept::PATH)).transpose()
    }

    /// The config is for everything spruce does; what is wrong with it is said where it is used.
    fn config(&self, v: &Version) -> Option<String> {
        let id = &v.as_ref()?.1;
        Some(self.texts.get(id).map_or("not a file".into(), |b| String::from_utf8_lossy(b).into_owned()))
    }
}

/// What a file says: `Ok(None)`: there is none; `Err`: it cannot be used, and why.
type Said<T> = std::result::Result<Option<T>, String>;

fn said<T>(r: Result<Option<T>>) -> Said<T> {
    r.map_err(|e| e.message.clone())
}

/// The trusted version of a file, and the commit main had it from.
struct Trusted<T> {
    version: Version,
    from: Option<String>,
    said: T,
}

/// The people a landing is judged by.
pub(crate) struct Judges<'a> {
    pub people: &'a People,
    pub keys: &'a Keys,
    /// The file, for messages.
    pub file: &'a str,
}

type Local = Option<(People, Keys, String)>;

/// The policy at one landing after the other, oldest first.
pub(crate) struct Trust<'a> {
    repo: &'a Repo,
    history: &'a History,
    /// The files of main at this landing, trusted or not.
    now: [Version; 3],
    people: Trusted<Said<(People, Keys)>>,
    accepts: Trusted<Said<Accepts>>,
    config: Option<String>,
    /// The newest landing whose change of each file was turned down.
    refused: [Option<String>; 3],
    /// How many landings from this one on bring a people file.
    lists_ahead: usize,
    local: OnceCell<Local>,
}

impl<'a> Trust<'a> {
    /// The policy at the boundary, the commit `below`. Fails when main's files as they are now cannot be used.
    pub(crate) fn start(repo: &'a Repo, history: &'a History, below: Option<&Landing>) -> Result<Trust<'a>> {
        history.people(&history.tip[PEOPLE])?;
        history.accepts(&history.tip[ACCEPTS])?;
        let from = |i: usize| below.filter(|_| history.base[i].is_some()).map(|b| b.commit.clone());
        let version = |i: usize| history.base[i].clone();
        Ok(Trust {
            repo,
            history,
            now: history.base.clone(),
            people: Trusted {
                version: version(PEOPLE),
                from: from(PEOPLE),
                said: said(history.people(&history.base[PEOPLE])),
            },
            accepts: Trusted {
                version: version(ACCEPTS),
                from: from(ACCEPTS),
                said: said(history.accepts(&history.base[ACCEPTS])),
            },
            config: history.config(&history.base[CONFIG]),
            refused: Default::default(),
            lists_ahead: history.changes.values().flatten().filter(|c| brings_people(c)).count(),
            local: OnceCell::new(),
        })
    }

    /// The local people file, which counts only while main has never had one (or a landing took it away).
    fn local(&self) -> Result<Option<Judges<'_>>> {
        if self.local.get().is_none() {
            let found = people::policy_file(self.repo, None, people::PATH, people::LOCAL)?;
            let parsed = found.map(|(t, f)| signature::parse(&t, &f).map(|(p, k)| (p, k, f))).transpose()?;
            let _ = self.local.set(parsed);
        }
        let local = self.local.get().and_then(|l| l.as_ref());
        Ok(local.map(|(people, keys, file)| Judges { people, keys, file }))
    }

    /// Who may land now, and whose signatures count; `None`: nobody says (or the file cannot be used, see
    /// [`Trust::broken`]).
    pub(crate) fn judges(&self) -> Result<Option<Judges<'_>>> {
        match &self.people.said {
            Ok(Some((people, keys))) => Ok(Some(Judges { people, keys, file: people::PATH })),
            Ok(None) => self.local(),
            Err(_) => Ok(None),
        }
    }

    /// Where the people of [`Trust::judges`] come from: a commit, `local`, or nowhere.
    pub(crate) fn judged_by(&self) -> Result<Option<String>> {
        Ok(match &self.people.said {
            Ok(None) => self.local()?.map(|_| "local".to_string()),
            _ => self.people.from.clone(),
        })
    }

    /// The people file at the boundary cannot be used, and nothing was there before it to go by.
    pub(crate) fn broken(&self) -> Option<Violation> {
        let why = self.people.said.as_ref().err()?;
        Some(crate::landing::violation(MALFORMED, format!("who may land could not be read: {why}")))
    }

    /// What this policy says of landings by agents. An agent has to be registered before it lands: where nobody was listed
    /// yet, but main has a people file by now that did not pass, or gets one with this landing or later, the list is empty.
    /// So no landing registers its own agent, and no later file allows what landed before it. (Main without one at all,
    /// and no local file: nobody can tell who the landers are.)
    pub(crate) fn rules(&self) -> Result<Rules> {
        let listed = self.now[PEOPLE].is_some() || self.lists_ahead > 0;
        let (people, file) = match (&self.people.said, self.judges()?) {
            (Err(e), _) => (Err(e.clone()), people::PATH),
            (_, Some(j)) => (Ok(Some(j.people.clone())), j.file),
            (_, None) => (Ok(listed.then(People::default)), people::PATH),
        };
        Ok(Rules::with(self.config.as_deref(), &self.repo.main, people, file.to_string()))
    }

    /// Go past the landing `l`, judged by this policy with `found`: what it changes of the policy counts from now on when
    /// it passed. A file that cannot be used is one more violation.
    pub(crate) fn pass(&mut self, l: &Landing, found: &mut Vec<Violation>) -> Option<PolicyChange> {
        let changes = self.history.changes.get(&l.commit)?;
        let (mut files, mut people, mut accepts, mut config) = (vec![], None, None, None);
        self.lists_ahead -= changes.iter().filter(|c| brings_people(c)).count();
        for (i, v) in changes {
            match *i {
                PEOPLE => people = Some((v, said(self.history.people(v)))),
                ACCEPTS => accepts = Some((v, said(self.history.accepts(v)))),
                _ => {
                    // the rest of the config is no policy of verify's; a landing that leaves this alone says nothing of it
                    let (old, new) = (self.history.config(&self.now[CONFIG]), self.history.config(v));
                    if !agent_landing::same_setting(old.as_deref(), new.as_deref()) {
                        config = Some(new);
                    }
                }
            }
            if *i != CONFIG || config.is_some() {
                files.push(FILES[*i].to_string());
            }
            self.now[*i] = v.clone();
        }
        let errors =
            [people.as_ref().and_then(|p| p.1.as_ref().err()), accepts.as_ref().and_then(|a| a.1.as_ref().err())];
        let malformed: Vec<Violation> =
            errors.into_iter().flatten().map(|e| crate::landing::violation(MALFORMED, e.clone())).collect();
        // (a boundary nobody can read is no reason against the landing that repairs it)
        let trusted = malformed.is_empty() && !found.iter().any(|v| decides(&v.kind) && v.kind != MALFORMED);
        found.extend(malformed);
        if files.is_empty() {
            return None;
        }
        if trusted {
            let from = |v: &Version| v.as_ref().map(|_| l.commit.clone());
            if let Some((v, said)) = people {
                self.people = Trusted { version: v.clone(), from: from(v), said };
            }
            if let Some((v, said)) = accepts {
                self.accepts = Trusted { version: v.clone(), from: from(v), said };
            }
            if let Some(c) = config {
                self.config = c;
            }
        } else {
            for (i, _) in changes.iter().filter(|(i, _)| files.iter().any(|f| f == FILES[*i])) {
                self.refused[*i] = Some(l.commit.clone());
            }
        }
        Some(PolicyChange { files, trusted })
    }

    /// The exceptions in force after the last landing, and the file they are from.
    pub(crate) fn accepted(&self) -> Result<Option<(Accepts, String)>> {
        match &self.accepts.said {
            Ok(Some(a)) => Ok(Some((a.clone(), accept::PATH.to_string()))),
            Ok(None) => people::policy_file(self.repo, None, accept::PATH, accept::LOCAL)?
                .map(|(t, f)| Ok((Accepts::parse_file(&t, &f)?, f)))
                .transpose(),
            Err(_) => Ok(None),
        }
    }

    /// Each file of main that is not the policy, for its last change did not pass.
    pub(crate) fn untrusted(&self) -> Vec<Warning> {
        let config = self.history.config(&self.now[CONFIG]);
        let differs = [
            self.now[PEOPLE] != self.people.version,
            self.now[ACCEPTS] != self.accepts.version,
            !agent_landing::same_setting(config.as_deref(), self.config.as_deref()),
        ];
        let trusted = |i: usize| match i {
            PEOPLE => self.people.from.as_deref(),
            ACCEPTS => self.accepts.from.as_deref(),
            _ => None,
        };
        let refused = (0..FILES.len()).filter(|i| differs[*i]).filter_map(|i| Some((i, self.refused[i].as_ref()?)));
        refused
            .map(|(i, commit)| {
                let what = if i == CONFIG { "merge.agent in .spruce/config.toml" } else { FILES[i] };
                let last = match trusted(i) {
                    Some(c) => format!("the one of {} is still in force", short(c)),
                    None => "what was there before it is still in force".into(),
                };
                let message = format!(
                    "{} changed {what} and did not pass the policy before it, so the change does not count: {last}, until a \
                     landing that passes changes it",
                    short(commit)
                );
                Warning { kind: "policy_not_trusted".into(), commit: commit.clone(), message }
            })
            .collect()
    }
}

fn brings_people((file, to): &(usize, Version)) -> bool {
    *file == PEOPLE && to.is_some()
}

const MALFORMED: &str = "policy_malformed";

/// A violation of this kind keeps a landing from changing the policy. What the task's record says does not: it is in refs
/// that anyone who can push may change or delete at any time. If it counted, they could undo a revocation with that.
fn decides(kind: &str) -> bool {
    !matches!(kind, "no_meta" | "meta_not_merged" | "meta_other_commit")
}

/// The landing says an agent made it with `spruce merge --agent`.
pub(crate) fn is_by_agent(a: &Attribution) -> bool {
    a.landed_via.as_deref() == Some(METHOD)
}
