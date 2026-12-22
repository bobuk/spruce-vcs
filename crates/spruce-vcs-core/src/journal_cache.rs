//! Reading whole journals out of git: many at once, and only what was not read before.
//!
//! What a journal's commits hold is kept in `<git common dir>/spruce/journal-cache/`, one file for each local journal
//! ref (`<session>.full`, `<session>.meta` for the metadata copy), and in memory for long-lived readers. The store of a
//! journal repository keeps such a folder of its own; journals in ordinary files need none. Nothing of it is a git
//! object, and only the owner can read it.
//!
//! A file names the commit it was read up to and holds, for each event, its commit and the bytes of `event.json`, with
//! a checksum over them. It answers only for a commit that is in it, so a rewritten or diverged journal is never
//! answered with old events; a grown one is read from where the file ends, once git says that commit is where it was.
//! A file that is cut short, altered or of another version is no file, and is written again.
//!
//! The rest is read with a fixed number of git processes, whatever the number of sessions. A session that is not as
//! expected (a commit or an event is missing, damaged or of a newer format) is read by itself, as ever.
//!
//! A prune deletes the refs first and the files here after them; a reader looks at the ref again after it wrote a
//! file, and takes the file back when the journal is gone. So whoever comes last, nothing of a pruned session stays.

use crate::error::Result;
use crate::git::Git;
use crate::journal::{self, Event, Events, FORMAT, PREFIX};
use crate::journal_store::private_dir;
use crate::journal_sync::{BOTH, META_PREFIX};
use crate::repo::Repo;
use sha2::Digest;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const MAGIC: &str = "spruce-journal-cache 1";
/// More new events than this are listed by a `git rev-list` of their own: `<tip>~<n>` walks from the tip each time.
const LONG: u64 = 2000;
const TMP: &str = "tmp-";

/// A journal to read: a ref of it, the commit it is at, and the number of its last event when that is known.
pub(crate) struct Want {
    pub refname: String,
    pub commit: String,
    pub seq: Option<u64>,
}

/// The events of each journal, oldest first, with their commit ids.
pub(crate) fn read(repo: &Repo, wants: &[Want]) -> Vec<Result<Events>> {
    // the local ref whose file may have the events, and whether it is this very ref: only then they are kept
    let locals: Vec<Option<(String, bool)>> = wants.iter().map(|w| local_ref(repo, &w.refname)).collect();
    let mut asked: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (w, l) in wants.iter().zip(&locals) {
        if let Some((name, _)) = l {
            asked.entry(name).or_default().push(&w.commit);
        }
    }
    let mut known: HashMap<&str, Vec<Events>> = HashMap::new();
    if let Ok(m) = memory().lock() {
        for name in asked.keys() {
            known.insert(name, m.get(&(repo.common_dir.clone(), name.to_string())).cloned().into_iter().collect());
        }
    }
    let on_disk: Vec<&str> = asked
        .iter()
        .filter(|(name, commits)| commits.iter().any(|c| !known[**name].iter().any(|e| at(e, c).is_some())))
        .map(|(name, _)| *name)
        .collect();
    for (name, evs) in on_disk.iter().zip(load(repo, &on_disk)) {
        known.entry(name).or_default().extend(evs);
    }

    let mut done: HashMap<&str, Events> = HashMap::new();
    // files to look at again: (ref, commit it has to be at or after; false: exactly at it)
    let mut check: Vec<(&str, &str, bool)> = vec![];
    let mut todo: Vec<Todo> = vec![];
    for (w, l) in wants.iter().zip(&locals) {
        let has = l.as_ref().and_then(|(name, own)| {
            let (i, evs) = known[name.as_str()].iter().find_map(|e| Some((at(e, &w.commit)?, e)))?;
            if i + 1 == evs.len() {
                return Some(evs.clone());
            }
            if *own {
                check.push((name, &w.commit, false));
            }
            Some(Arc::new(evs[..=i].to_vec()))
        });
        match has {
            Some(evs) => {
                done.insert(&w.commit, evs);
            }
            None if todo.iter().any(|t| t.commit == w.commit) => {}
            None => {
                let bases = l.as_ref().map(|(name, _)| known[name.as_str()].clone()).unwrap_or_default();
                todo.push(Todo { commit: &w.commit, seq: w.seq, bases });
            }
        }
    }
    let new = read_new(&repo.git, todo);

    for (w, l) in wants.iter().zip(&locals) {
        let (Some((name, true)), Some(n)) = (l, new.get(w.commit.as_str())) else { continue };
        if keep(repo, name, n) {
            check.push((name, &w.commit, true));
        }
    }
    recheck(repo, &check);
    done.extend(new.into_iter().map(|(c, n)| (c, n.events)));
    if let Ok(mut m) = memory().lock() {
        for (w, l) in wants.iter().zip(&locals) {
            let (Some((name, true)), Some(evs)) = (l, done.get(w.commit.as_str())) else { continue };
            // bounded: forget everything when it grows past what a viewer needs
            if m.len() >= 512 {
                m.clear();
            }
            m.insert((repo.common_dir.clone(), name.clone()), evs.clone());
        }
    }
    wants
        .iter()
        .map(|w| match done.get(w.commit.as_str()) {
            Some(evs) => Ok(evs.clone()),
            None => journal::read_events_uncached(repo, &w.commit).map(Arc::new),
        })
        .collect()
}

type Memory = HashMap<(PathBuf, String), Events>;

/// Journals already read in this process: (common git dir, local ref) → events.
fn memory() -> &'static Mutex<Memory> {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    MEMORY.get_or_init(Default::default)
}

/// Where `commit` is among the events.
fn at(evs: &Events, commit: &str) -> Option<usize> {
    evs.iter().rposition(|(c, _)| c == commit)
}

/// The local ref of the journal `refname` is a ref of (a remote-tracking one has the same commits, mostly), and
/// whether that is `refname` itself.
fn local_ref(repo: &Repo, refname: &str) -> Option<(String, bool)> {
    if refname.starts_with(PREFIX) || refname.starts_with(META_PREFIX) {
        return Some((refname.to_string(), true));
    }
    let of =
        |ns: &crate::journal_sync::Ns| Some(format!("{}{}", ns.local(), refname.strip_prefix(&ns.tracking(repo))?));
    BOTH.iter().find_map(of).map(|r| (r, false))
}

// ---- git ----

struct Todo<'a> {
    commit: &'a str,
    seq: Option<u64>,
    /// Events that may be the beginning of it.
    bases: Vec<Events>,
}

struct New {
    events: Events,
    /// The commit after which the events were read (`None`: all of them were).
    after: Option<String>,
    /// What was read.
    raw: Vec<(String, Vec<u8>)>,
}

/// Read what is not known. A journal that is not as expected is left out.
fn read_new<'a>(git: &Git, mut todo: Vec<Todo<'a>>) -> HashMap<&'a str, New> {
    let mut out = HashMap::new();
    let ask: Vec<usize> = (0..todo.len()).filter(|&i| todo[i].seq.is_none()).collect();
    let tips: Vec<String> = ask.iter().map(|&i| format!("{}:event.json", todo[i].commit)).collect();
    let tips = git.read_many(&tips).unwrap_or_default();
    for (i, b) in ask.into_iter().zip(tips) {
        todo[i].seq = b.and_then(|b| serde_json::from_slice::<Event>(&b).ok()).map(|e| e.seq);
    }
    // (commit, the events before, the commits after them)
    let mut parts: Vec<(&str, Option<Events>, Vec<String>)> = vec![];
    let mut next: Vec<(&str, u64, Option<Events>)> = todo
        .into_iter()
        .filter_map(|t| {
            let seq = t.seq.filter(|s| *s > 0)?;
            let base = t.bases.into_iter().filter(|b| last_seq(b) < seq).max_by_key(last_seq);
            Some((t.commit, seq, base.filter(|b| !b.is_empty())))
        })
        .collect();
    // a second time without what turned out not to be the beginning
    while !next.is_empty() {
        let (mut names, mut spans) = (vec![], vec![]);
        for (commit, seq, base) in &next {
            let count = seq - base.as_ref().map_or(0, last_seq);
            let from = names.len();
            if base.is_some() {
                names.push(format!("{commit}~{count}"));
            }
            if count <= LONG {
                names.extend((0..count).rev().map(|n| format!("{commit}~{n}")));
            }
            spans.push((from..names.len(), count));
        }
        let Ok(ids) = git.revs(&names.iter().map(String::as_str).collect::<Vec<_>>()) else { return out };
        let mut again = vec![];
        for ((commit, seq, base), (span, count)) in next.into_iter().zip(spans) {
            let mut ids = &ids[span];
            if let Some(b) = &base {
                if ids[0].as_deref() != b.last().map(|(c, _)| c.as_str()) {
                    again.push((commit, seq, None));
                    continue;
                }
                ids = &ids[1..];
            }
            let ids: Option<Vec<String>> = if count <= LONG {
                ids.iter().cloned().collect()
            } else {
                let n = format!("--max-count={count}");
                let list = git.run(&["rev-list", "--first-parent", "--reverse", &n, commit]);
                list.ok().map(|l| l.lines().map(String::from).collect())
            };
            if let Some(ids) = ids.filter(|v| v.len() as u64 == count) {
                parts.push((commit, base, ids));
            }
        }
        next = again;
    }
    let specs: Vec<String> = parts.iter().flat_map(|(_, _, ids)| ids).map(|c| format!("{c}:event.json")).collect();
    let mut blobs = match git.read_many(&specs) {
        Ok(b) if b.len() == specs.len() => b.into_iter(),
        _ => return out,
    };
    for (commit, base, ids) in parts {
        let raw: Vec<(String, Option<Vec<u8>>)> = ids.into_iter().zip(blobs.by_ref()).collect();
        let Some(raw) = raw.into_iter().map(|(c, b)| Some((c, b?))).collect::<Option<Vec<_>>>() else { continue };
        let first = base.as_ref().map_or(0, last_seq) + 1;
        let Some(new) = parse(raw.iter().map(|(c, b)| (c.as_str(), b.as_slice())), first) else { continue };
        let after = base.as_ref().and_then(|b| b.last()).map(|(c, _)| c.clone());
        let events = match base {
            Some(b) => b.iter().cloned().chain(new).collect(),
            None => new,
        };
        out.insert(commit, New { events: Arc::new(events), after, raw });
    }
    out
}

fn last_seq(evs: &Events) -> u64 {
    evs.last().map_or(0, |(_, e)| e.seq)
}

/// The events numbered from `first` on without a gap, none of a newer format.
fn parse<'a>(raw: impl Iterator<Item = (&'a str, &'a [u8])>, first: u64) -> Option<Vec<(String, Event)>> {
    raw.zip(first..)
        .map(|((c, b), seq)| {
            let e: Event = serde_json::from_slice(b).ok()?;
            (e.seq == seq && e.format <= FORMAT).then(|| (c.to_string(), e))
        })
        .collect()
}

// ---- files ----

fn dir(common_dir: &Path) -> PathBuf {
    common_dir.join("spruce/journal-cache")
}

/// The file of a local journal ref; none for a session whose name is not one spruce gives.
fn file(common_dir: &Path, refname: &str) -> Option<PathBuf> {
    let (s, kind) = match refname.strip_prefix(PREFIX) {
        Some(s) => (s, "full"),
        None => (refname.strip_prefix(META_PREFIX)?, "meta"),
    };
    (journal::sanitize_session(s) == s).then(|| dir(common_dir).join(format!("{s}.{kind}")))
}

/// The local journal ref a file here is of.
fn ref_of(file: &Path) -> Option<String> {
    let (s, kind) = file.file_name()?.to_str()?.split_once('.')?;
    match kind {
        "full" => Some(format!("{PREFIX}{s}")),
        "meta" => Some(format!("{META_PREFIX}{s}")),
        _ => None,
    }
}

fn paths(common_dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir(common_dir)).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

fn is_tmp(p: &Path) -> bool {
    p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(TMP))
}

fn sum(body: &[u8]) -> String {
    sha2::Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect()
}

/// The last commit and the events' part of a file that is whole.
fn whole(data: &[u8]) -> Option<(&str, &[u8])> {
    let end = data.iter().position(|&b| b == b'\n')?;
    let (tip, check) = std::str::from_utf8(&data[..end]).ok()?.strip_prefix(MAGIC)?.trim_start().split_once(' ')?;
    let body = &data[end + 1..];
    (sum(body) == check).then_some((tip, body))
}

/// (commit, `event.json`) of each event in the events' part of a file.
fn entries(mut body: &[u8]) -> Option<Vec<(&str, &[u8])>> {
    let mut out = vec![];
    while !body.is_empty() {
        let end = body.iter().position(|&b| b == b'\n')?;
        let (commit, len) = std::str::from_utf8(&body[..end]).ok()?.split_once(' ')?;
        let to = (end + 1).checked_add(len.parse().ok()?)?;
        out.push((commit, body.get(end + 1..to)?));
        body = body.get(to + 1..)?;
    }
    Some(out)
}

fn load_one(path: &Path) -> Option<Events> {
    let data = std::fs::read(path).ok()?;
    let (tip, body) = whole(&data)?;
    let evs = parse(entries(body)?.into_iter(), 1)?;
    (evs.last()?.0 == tip).then(|| Arc::new(evs))
}

/// What the files of these refs hold, read side by side.
fn load(repo: &Repo, refs: &[&str]) -> Vec<Option<Events>> {
    let files: Vec<Option<PathBuf>> = refs.iter().map(|r| file(&repo.common_dir, r)).collect();
    let one = |f: &Option<PathBuf>| f.as_deref().and_then(load_one);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(files.len());
    if threads < 2 {
        return files.iter().map(one).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<Mutex<Option<Events>>> = files.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(i) =
                    Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|i| *i < files.len())
                {
                    let evs = one(&files[i]);
                    if let Ok(mut o) = out[i].lock() {
                        *o = evs;
                    }
                }
            });
        }
    });
    out.into_iter().map(|o| o.into_inner().unwrap_or_default()).collect()
}

/// Write the file of a journal; `false`: there is none now, or it stays as it was. The cache is best effort: without
/// it the journal is read from git.
fn keep(repo: &Repo, refname: &str, new: &New) -> bool {
    let Some(path) = file(&repo.common_dir, refname) else { return false };
    let mut body = vec![];
    if let Some(after) = &new.after {
        let old = std::fs::read(&path).unwrap_or_default();
        match whole(&old) {
            Some((tip, b)) if tip == after => body.extend_from_slice(b),
            // another process was here, or the beginning came from memory
            _ => return false,
        }
    }
    for (c, b) in &new.raw {
        body.extend_from_slice(format!("{c} {}\n", b.len()).as_bytes());
        body.extend_from_slice(b);
        body.push(b'\n');
    }
    // safe mode: a journal from before it may hold what may not be stored now, and gets no second copy
    if repo.is_safe() {
        let ok = |b: &[u8]| repo.check_record("event.json", b, "").is_ok();
        if !entries(&body).is_some_and(|all| all.iter().all(|(_, b)| ok(b))) {
            let _ = std::fs::remove_file(&path);
            return false;
        }
    }
    let Some((tip, _)) = new.events.last() else { return false };
    let mut data = format!("{MAGIC} {tip} {}\n", sum(&body)).into_bytes();
    data.append(&mut body);
    private_dir(&dir(&repo.common_dir)).and_then(|()| crate::git::write_new(&path, &data)).is_ok()
}

/// Look at the refs again: the file of a journal that is gone, or not what the file says any more, goes.
fn recheck(repo: &Repo, files: &[(&str, &str, bool)]) {
    if files.is_empty() {
        return;
    }
    let names: Vec<&str> = files.iter().map(|(r, _, _)| *r).collect();
    let now = repo.git.revs(&names).unwrap_or_else(|_| vec![None; names.len()]);
    for ((refname, commit, written), now) in files.iter().zip(now) {
        let fine = match now.as_deref() {
            None => false,
            // (a file that goes on after the journal's end: the journal was cut)
            Some(n) if n == *commit => *written,
            Some(n) => !*written || repo.git.is_ancestor(commit, n),
        };
        if !fine && let Some(f) = file(&repo.common_dir, refname) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// Forget the journals that are not among the refs `live`, and what a killed process left half written.
pub(crate) fn forget_gone(repo: &Repo, live: &HashSet<&str>) {
    let old = |p: &Path| {
        let age = p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        age.is_some_and(|a| a > Duration::from_secs(3600))
    };
    for p in paths(&repo.common_dir) {
        let gone = if is_tmp(&p) { old(&p) } else { ref_of(&p).is_none_or(|r| !live.contains(r.as_str())) };
        if gone {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// What has to go with these sessions: their files, and everything half written (a writer that loses its file writes
/// none).
pub(crate) fn files_of<'a>(repo: &Repo, sessions: impl Iterator<Item = &'a String>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = sessions
        .flat_map(|s| [format!("{PREFIX}{s}"), format!("{META_PREFIX}{s}")])
        .filter_map(|r| file(&repo.common_dir, &r))
        .collect();
    out.extend(paths(&repo.common_dir).into_iter().filter(|p| is_tmp(p)));
    out
}

/// What is kept here and in no journal of the repository `git` reads: (file name, the events or the file as it is).
/// `Err`: a file that cannot be read.
pub(crate) fn leftovers(common_dir: &Path, git: &Git) -> Vec<(String, std::io::Result<Vec<Vec<u8>>>)> {
    let mut out = vec![];
    for p in paths(common_dir) {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let data = match std::fs::read(&p) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                out.push((name, Err(e)));
                continue;
            }
        };
        let events = whole(&data).and_then(|(tip, body)| {
            let now = ref_of(&p).and_then(|r| git.rev(&r));
            let there = now.is_some_and(|n| n == tip || git.is_ancestor(tip, &n));
            Some((there, entries(body)?.into_iter().map(|(_, b)| b.to_vec()).collect::<Vec<_>>()))
        });
        match events {
            Some((true, _)) => {}
            Some((false, all)) => out.push((name, Ok(all))),
            None => out.push((name, Ok(vec![data]))),
        }
    }
    out
}
