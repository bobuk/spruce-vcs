//! What a set of refs would publish: every commit reachable from the sources and not from the bases, with its
//! message, the names and blobs it brought against each of its parents (so also files deleted before the tip), and the
//! tags on the way. History that is not all here is a failure, never clean.

use super::hold::{Place, Target};
use super::{Batch, cannot};
use crate::error::Result;
use crate::git::{Git, Odb};
use crate::journal_store::{GITLINK, View, reading};
use crate::repo::{RefUpdate, Repo};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Bytes of blobs read from git at a time.
const CHUNK: u64 = 64 * 1024 * 1024;

/// Git that reads the objects as they are: no replacements (a push sends the originals), no fetching of missing ones,
/// no refreshed index.
pub(super) fn plain(git: &Git) -> Git {
    git.with_env("GIT_NO_REPLACE_OBJECTS", "1").with_env("GIT_NO_LAZY_FETCH", "1").with_env("GIT_OPTIONAL_LOCKS", "0")
}

/// (id, type, contents) of objects; a missing one is a refusal.
pub(super) fn read_objects(git: &Git, ids: &[String]) -> Result<Vec<(String, String, Vec<u8>)>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let input: String = ids.iter().map(|i| format!("{i}\n")).collect();
    let out = git.output(&["cat-file", "--batch"], Some(input.as_bytes()))?;
    let (mut at, b, mut found) = (0, &out.stdout[..], vec![]);
    for id in ids {
        let missing = || cannot("operation", id, "the object is missing or cannot be read");
        let end = at + b.get(at..).and_then(|r| r.iter().position(|&c| c == b'\n')).ok_or_else(missing)?;
        let head = String::from_utf8_lossy(&b[at..end]).into_owned();
        let f: Vec<&str> = head.split(' ').collect();
        let [got, kind, size] = f[..] else { return Err(missing()) };
        let size: usize = size.parse().map_err(|_| missing())?;
        let data = b.get(end + 1..end + 1 + size).filter(|_| got == id).ok_or_else(missing)?;
        found.push((id.clone(), kind.to_string(), data.to_vec()));
        at = end + 2 + size;
    }
    Ok(found)
}

/// (type, size) of each object; `None`: missing.
pub(super) fn sizes(git: &Git, ids: &[String]) -> Result<Vec<Option<(String, u64)>>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let input: String = ids.iter().map(|i| format!("{i}\n")).collect();
    let out =
        git.output(&["cat-file", "--batch-check=%(objectname) %(objecttype) %(objectsize)"], Some(input.as_bytes()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    Ok(ids
        .iter()
        .map(|id| {
            let mut f = lines.next()?.split(' ');
            (f.next() == Some(id)).then_some(())?;
            Some((f.next()?.to_string(), f.next()?.parse().ok()?))
        })
        .collect())
}

/// A blob at a path of a commit (`rev`), of the index or of a tree (`None`).
pub(super) struct Placed {
    pub path: Vec<u8>,
    pub id: String,
    pub rev: Option<String>,
}

/// Where the records of the tasks are (see [`meta_ref`](crate::meta::meta_ref)).
const BRANCHES: &str = "refs/spruce/branches/";

/// Check the names and contents of `files`: names always, contents unless the same object was found clean before.
pub(super) fn files(git: &Git, files: Vec<Placed>, batch: &mut Batch<'_>) -> Result<()> {
    let mut todo: BTreeMap<String, Vec<Placed>> = BTreeMap::new();
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut records: HashMap<String, bool> = HashMap::new();
    for f in files {
        let clean = *known.entry(f.id.clone()).or_insert_with(|| batch.guard().object_is_clean("file", &f.id));
        if clean && !batch.name_needs_content(&f.path) {
            batch.at(f.rev.as_deref());
            batch.file_name(&f.path, None);
        } else {
            todo.entry(f.id.clone()).or_default().push(f);
        }
    }
    let all: Vec<String> = todo.keys().cloned().collect();
    let (mut ids, mut sized) = (vec![], vec![]);
    for (id, size) in all.iter().zip(sizes(git, &all)?) {
        // git does not have it: a journal store of ordinary files may
        let Some(data) = size.is_none().then(|| batch.in_files(id)).flatten() else {
            ids.push(id.clone());
            sized.push(size);
            continue;
        };
        for f in &todo[id] {
            batch.at(f.rev.as_deref());
            batch.file_name(&f.path, Some(&data));
            batch.file_content(&f.path, &data, Some(id));
        }
    }
    // a partial clone has some contents only on the remote: they are looked at outside the store, and dropped
    let missing: Vec<&str> = ids.iter().zip(&sized).filter(|(_, s)| s.is_none()).map(|(i, _)| i.as_str()).collect();
    let borrowed = if missing.is_empty() { None } else { borrow(git, &missing)? };
    let seeing = borrowed.as_ref().map(|p| git.clone().seeing(&p.dir));
    let git = seeing.as_ref().unwrap_or(git);
    if borrowed.is_some() {
        sized = sizes(git, &ids)?;
    }
    let mut group: (Vec<String>, u64) = (vec![], 0);
    let mut groups = vec![];
    for (id, found) in ids.iter().zip(sized) {
        let places = &todo[id];
        match found {
            Some((kind, size)) if kind == "blob" => {
                let mut read = false;
                for f in places {
                    batch.at(f.rev.as_deref());
                    // the limit is for files: a long transcript is read whole. Too big and not excepted at every
                    // place it stands: not read, only its names are checked
                    let record = f.rev.as_ref().is_some_and(|r| {
                        batch.over_limit(size) && *records.entry(r.clone()).or_insert_with(|| is_record(git, r))
                    });
                    if !record && batch.too_big(&f.path, size) {
                        batch.file_name(&f.path, None);
                    } else {
                        read = true;
                    }
                }
                if !read {
                    continue;
                }
                if group.1 + size > CHUNK && !group.0.is_empty() {
                    groups.push(std::mem::take(&mut group.0));
                    group.1 = 0;
                }
                group.0.push(id.clone());
                group.1 += size;
            }
            _ => {
                for f in places {
                    batch.at(f.rev.as_deref());
                    batch.failed(&f.path, "the object is missing");
                }
            }
        }
    }
    groups.push(group.0);
    for ids in groups {
        for (id, _, data) in read_objects(git, &ids)? {
            for f in &todo[&id] {
                batch.at(f.rev.as_deref());
                let record = f.rev.as_ref().is_some_and(|r| {
                    (batch.over_limit(data.len() as u64) || !batch.guard().content(&data).is_empty())
                        && *records.entry(r.clone()).or_insert_with(|| is_record(git, r))
                });
                if record {
                    batch.record(&String::from_utf8_lossy(&f.path), &data);
                } else {
                    batch.file_name(&f.path, Some(&data));
                    batch.file_content(&f.path, &data, Some(&id));
                }
            }
        }
    }
    batch.at(None);
    Ok(())
}

/// Objects a partial clone left on its remote, fetched into a folder of their own. `None`: not a partial clone, or the
/// remote did not give them (they are missing then).
fn borrow(git: &Git, ids: &[&str]) -> Result<Option<Place>> {
    let list = git.output(&["config", "--get-regexp", r"^remote\..*\.promisor$"], None)?;
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    let remote = list.lines().find_map(|l| {
        let (key, on) = l.split_once(' ')?;
        crate::fsmonitor::truthy(on).then(|| key.strip_prefix("remote.")?.strip_suffix(".promisor"))?
    });
    let Some(remote) = remote else { return Ok(None) };
    let place = Place::new(&super::quarantine::scratch_dir(git)?, super::quarantine::objects_dir(git)?)?;
    // as git itself fetches them when they are asked for, but all at once
    let args = [
        "-c",
        "fetch.negotiationAlgorithm=noop",
        "-c",
        "fetch.writeCommitGraph=false",
        "fetch",
        "-q",
        "--no-tags",
        "--no-write-fetch-head",
        "--no-auto-maintenance",
        "--recurse-submodules=no",
        "--filter=blob:none",
        "--stdin",
        remote,
    ];
    let input: String = ids.iter().map(|i| format!("{i}\n")).collect();
    let fetch = git.vetted().with_env("GIT_OBJECT_DIRECTORY", &place.dir.to_string_lossy());
    let _ = fetch.output(&args, Some(input.as_bytes()))?;
    Ok(Some(place))
}

/// The tree of a commit of spruce's own refs: a branch's metadata, a journal step, an operation, a mark, the locks.
/// What it holds are records, not files of the project.
fn is_record(git: &Git, commit: &str) -> bool {
    if !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false; // a step of a journal in ordinary files, whose records are looked at apart
    }
    let list = git.run(&["ls-tree", commit]).unwrap_or_default();
    let names: Option<Vec<&str>> = list
        .lines()
        .map(|l| l.split_once('\t').filter(|(info, _)| info.starts_with("100644 blob")).map(|(_, name)| name))
        .collect();
    // spruce's records are flat
    let Some(names) = names else { return false };
    let of_branch = |n: &&str| {
        matches!(*n, "branch.toml" | "description.md" | crate::review::FILE | crate::pr::FILE)
            || n.starts_with(crate::pr::FILE_PREFIX)
    };
    matches!(names[..], ["op.json" | "mark.toml" | "locks.toml"])
        || names.contains(&"event.json")
        || (names.contains(&"branch.toml") && names.iter().all(of_branch))
}

/// The files (path, blob) of a snapshot's index, whose objects are in the store of `odb` (or in the project's).
pub(crate) fn placed(
    git: &Git,
    odb: &Odb,
    list: impl Iterator<Item = (Vec<u8>, String)>,
    batch: &mut Batch<'_>,
) -> Result<()> {
    batch.also_in(odb);
    let git = match odb.target() {
        Target::Journal { dir, plain: false } => reading(git, &[&View::of(dir)]),
        _ => git.clone(),
    };
    files(&plain(&git), list.map(|(path, id)| Placed { path, id, rev: None }).collect(), batch)
}

/// Files of an earlier record that go into the next one by their ids (name, id): checked as the new ones are.
pub(crate) fn carried<'e>(
    git: &Git,
    files: impl Iterator<Item = &'e (String, String)>,
    batch: &mut Batch<'_>,
) -> Result<()> {
    let files: Vec<&(String, String)> = files.filter(|(_, id)| !batch.guard().object_is_clean("record", id)).collect();
    let ids: Vec<String> = files.iter().map(|(_, id)| id.clone()).collect();
    for ((name, id), (_, _, data)) in files.iter().zip(read_objects(&plain(git), &ids)?) {
        let n = batch.report.findings.len();
        batch.record(name, &data);
        if batch.report.findings.len() == n {
            batch.guard().object_set_clean("record", id);
        }
    }
    Ok(())
}

/// Every file of a tree, and the names of its folders with them.
pub(crate) fn tree(git: &Git, tree: &str, batch: &mut Batch<'_>) -> Result<()> {
    let git = plain(git);
    let out = git.output(&["ls-tree", "-r", "-z", "--full-tree", tree], None)?;
    if !out.status.success() {
        batch.failed(tree.as_bytes(), "the tree cannot be read");
        return Ok(());
    }
    let mut found = vec![];
    for l in out.stdout.split(|&b| b == 0).filter(|l| !l.is_empty()) {
        let tab = l.iter().position(|&b| b == b'\t').unwrap_or(l.len());
        let head = String::from_utf8_lossy(&l[..tab]).into_owned();
        let f: Vec<&str> = head.split(' ').collect();
        let path = l.get(tab + 1..).unwrap_or_default().to_vec();
        match f[..] {
            [GITLINK, ..] => batch.file_name(&path, None),
            [_, "blob", id] => found.push(Placed { path, id: id.into(), rev: None }),
            _ => batch.failed(&path, "an entry that is neither a file nor a submodule"),
        }
    }
    files(&git, found, batch)
}

/// The commits whose parents are cut off here (a shallow clone).
fn shallow(common_dir: &Path) -> std::io::Result<HashSet<String>> {
    match std::fs::read_to_string(common_dir.join("shallow")) {
        Ok(t) => Ok(t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(e) => Err(e),
    }
}

/// Check everything reachable from `sources` (name for messages, object id) and not from `bases` (commits known to be
/// where the sources go). A base that is not here is left out: more is checked then, never less.
pub(crate) fn walk(git: &Git, sources: &[(String, String)], bases: &[String], batch: &mut Batch<'_>) -> Result<()> {
    let git = plain(git);
    let common = PathBuf::from(git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
    let mut commits = vec![];
    let mut loose = vec![];
    // what each source names: a commit, or a tag to look at and follow
    let mut todo: Vec<(String, String)> = sources.to_vec();
    let mut seen = HashSet::new();
    while !todo.is_empty() {
        todo.retain(|(_, id)| seen.insert(id.clone()));
        let ids: Vec<String> = todo.iter().map(|(_, id)| id.clone()).collect();
        let mut tags = vec![];
        for ((name, id), found) in todo.iter().zip(sizes(&git, &ids)?) {
            match found.as_ref().map(|(k, _)| k.as_str()) {
                Some("commit") => commits.push(id.clone()),
                Some("tag") => tags.push((name.clone(), id.clone())),
                Some("tree") => tree(&git, id, batch)?,
                Some("blob") => {
                    loose.push(Placed { path: name.clone().into_bytes(), id: id.clone(), rev: Some(id.clone()) })
                }
                _ => batch.failed(name.as_bytes(), "the object it names is missing"),
            }
        }
        todo.clear();
        let ids: Vec<String> = tags.iter().map(|(_, id)| id.clone()).collect();
        for ((name, _), (id, _, data)) in tags.into_iter().zip(read_objects(&git, &ids)?) {
            batch.at(Some(&id));
            batch.commit(&data);
            let target = data.split(|&b| b == b'\n').next().and_then(|l| l.strip_prefix(b"object "));
            if let Some(t) = target {
                todo.push((name, String::from_utf8_lossy(t).into_owned()));
            }
        }
        batch.at(None);
    }
    files(&git, loose, batch)?;
    if commits.is_empty() {
        return Ok(());
    }
    if common.join("info/grafts").exists() {
        batch.failed(b"history", "info/grafts changes what git says the parents are");
        return Ok(());
    }
    let cut = shallow(&common)?;
    let here = sizes(&git, bases)?;
    let bases = bases.iter().zip(here).filter(|(_, s)| s.as_ref().is_some_and(|(k, _)| k == "commit")).map(|(b, _)| b);
    let input: String = commits.iter().map(|c| format!("{c}\n")).chain(bases.map(|b| format!("^{b}\n"))).collect();
    let out = git.output(&["rev-list", "--stdin"], Some(input.as_bytes()))?;
    if !out.status.success() {
        batch.failed(b"history", "commits are missing here");
        return Ok(());
    }
    let list: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect();
    for c in list.iter().filter(|c| cut.contains(*c)) {
        batch.at(Some(c));
        batch.failed(b"history", "a shallow clone: what came before this commit is unknown (git fetch --unshallow)");
    }
    // messages, unless this very commit was checked before
    let fresh: Vec<String> = list.iter().filter(|c| !batch.guard().object_is_clean("commit", c)).cloned().collect();
    for ids in fresh.chunks(5000) {
        for (id, _, data) in read_objects(&git, ids)? {
            batch.at(Some(&id));
            let n = batch.report.findings.len();
            let excepted = batch.commit(&data);
            if batch.report.findings.len() == n && !excepted {
                batch.guard().object_set_clean("commit", &id);
            }
        }
    }
    batch.at(None);
    let input: String = list.iter().map(|c| format!("{c}\n")).collect();
    let args = ["diff-tree", "--stdin", "-r", "-m", "--root", "-z", "--raw", "--no-abbrev", "--no-renames"];
    let out = git.output(&args, Some(input.as_bytes()))?;
    if !out.status.success() {
        batch.failed(b"history", "trees are missing here");
        return Ok(());
    }
    // `<commit> NUL (:<mode> <mode> <id> <id> <status> NUL <path> NUL)*`
    let (mut rev, mut placed, mut seen) = (String::new(), vec![], HashSet::new());
    let mut parts = out.stdout.split(|&b| b == 0).filter(|p| !p.is_empty());
    while let Some(p) = parts.next() {
        let Some(head) = p.strip_prefix(b":") else {
            rev = String::from_utf8_lossy(p).trim().to_string();
            continue;
        };
        let head = String::from_utf8_lossy(head).into_owned();
        let f: Vec<&str> = head.split(' ').collect();
        let (Some(path), [_, mode, _, id, _]) = (parts.next(), &f[..]) else {
            batch.failed(b"history", "git diff-tree answered something else");
            return Ok(());
        };
        if *mode == "000000" || !seen.insert((path.to_vec(), id.to_string())) {
            continue;
        }
        if *mode == GITLINK {
            batch.at(Some(&rev));
            batch.file_name(path, None);
        } else {
            placed.push(Placed { path: path.to_vec(), id: id.to_string(), rev: Some(rev.clone()) });
        }
    }
    files(&git, placed, batch)
}

/// The refs `updates` would create or move are clean, all of them, before any of them is touched: on the remote
/// `remote` (what it has now is asked from it), or here (`None`).
pub(crate) fn publish(repo: &Repo, remote: Option<&str>, updates: &[RefUpdate], what: &str) -> Result<()> {
    let sources: Vec<(String, String)> = updates.iter().filter_map(|u| Some((u.dst.clone(), u.src.clone()?))).collect();
    let Some(mut batch) = repo.batch().filter(|_| !sources.is_empty()) else { return Ok(()) };
    let sources = resolve(&repo.git, sources, &mut batch)?;
    for (dst, _) in &sources {
        // a branch named after a secret: the name is published too
        batch.text("ref-name", dst);
    }
    let main = format!("refs/heads/{}", repo.main);
    // the record of a task has the head of its branch for a parent: the branch as it is there is known there
    let branches: Vec<String> = sources
        .iter()
        .filter_map(|(d, _)| d.strip_prefix(BRANCHES))
        .map(|b| format!("refs/heads/{b}"))
        .filter(|b| !sources.iter().any(|(d, _)| d == b))
        .collect();
    let bases: Vec<String> = match remote {
        Some(r) => {
            let mut args = vec!["ls-remote", "--quiet", r, &main];
            args.extend(sources.iter().map(|(d, _)| d).chain(&branches).map(String::as_str));
            let have = repo.git.run(&args)?;
            // patterns match the ends of names: only the refs named count
            let named = |n: &str| n == main || sources.iter().map(|(d, _)| d).chain(&branches).any(|d| d == n);
            have.lines()
                .filter_map(|l| l.split_once('\t'))
                .filter(|(_, n)| named(n))
                .map(|(id, _)| id.to_string())
                .collect()
        }
        None => {
            let old = updates.iter().filter(|u| u.src.is_some()).filter_map(|u| u.expect.clone());
            let main = (!sources.iter().any(|(d, _)| *d == repo.main_ref())).then(|| repo.main_head()).flatten();
            old.chain(main).chain(branches.iter().filter_map(|b| repo.git.rev(b))).collect()
        }
    };
    walk(&repo.git, &sources, &bases, &mut batch)?;
    batch.done(what)
}

/// Sources as object ids: what is checked is what is pushed.
fn resolve(git: &Git, sources: Vec<(String, String)>, batch: &mut Batch<'_>) -> Result<Vec<(String, String)>> {
    let mut found = vec![];
    for (dst, src) in sources {
        if matches!(src.len(), 40 | 64) && src.bytes().all(|b| b.is_ascii_hexdigit()) {
            found.push((dst, src));
            continue;
        }
        match git.run(&["rev-parse", "--verify", "-q", &src]) {
            Ok(id) => found.push((dst, id)),
            Err(_) => batch.failed(dst.as_bytes(), "what it would be set to is not here"),
        }
    }
    Ok(found)
}
