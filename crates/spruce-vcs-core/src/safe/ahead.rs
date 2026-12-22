//! What `git add` is about to read, looked at before it does ([`stage`](super::stage) runs it, with the store hidden and
//! the programs of filters off):
//!
//! - a file over the limit is refused by its size, not copied first;
//! - a file with a filter that nobody changed is left out, though git, which would read it again (it is as new as the
//!   index), could only take it for changed with the filter off; any other file with a filter is refused;
//! - what git would look up in the store is lent to it: the committed content of a file with CRLF line ends, which
//!   decides whether they stay, and the attribute and ignore files that only the index has.

use super::quarantine::Quarantine;
use super::stage::{Entry, in_commit, os, records};
use super::{Batch, cannot, history};
use crate::error::Result;
use crate::git::Git;
use crate::snapshot::Stat;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(super) const FILTERED: &str =
    "a filter of .gitattributes changes it: its program may keep the file, and is not run";
/// Its times are those of the index, which says nothing on this file system; git with the filter on can tell.
const FILTERED_UNSURE: &str = "a filter of .gitattributes changes it, and it is as new as the index: it may have been \
     changed in the same moment (when it was not, `git status` settles it)";

/// More files than this to keep from git: it is not run at all.
const MANY: usize = 500;

/// The index file of `git`, a git of `q`.
fn index_of(q: &Quarantine, git: &Git) -> PathBuf {
    let own = git.envs().iter().rev().find(|(k, _)| k == "GIT_INDEX_FILE");
    own.map_or(q.index.clone(), |(_, v)| git.dir.join(v))
}

/// Every entry of the index of `git`: (path, entry, not a side of a conflict). Read in this process when it can be: a
/// commit asks several times.
pub(super) fn entries(q: &Quarantine, git: &Git) -> Result<Vec<(Vec<u8>, Entry, bool)>> {
    match std::fs::read(index_of(q, git)) {
        Ok(data) => parsed(q, git, &data),
        Err(_) => super::stage::listed_all(git),
    }
}

fn parsed(q: &Quarantine, git: &Git, data: &[u8]) -> Result<Vec<(Vec<u8>, Entry, bool)>> {
    let read = (!q.sha256).then(|| crate::snapshot::index_files(data)).flatten();
    read.map_or_else(|| super::stage::listed_all(git), Ok)
}

/// The private index as it is before `git add`.
pub(super) struct Index {
    path: PathBuf,
    /// `None`: there is no file yet.
    was: Option<(Vec<u8>, SystemTime)>,
    /// What it holds of each path, in any stage.
    pub files: HashMap<Vec<u8>, Vec<Entry>>,
}

impl Index {
    pub(super) fn read(q: &Quarantine, git: &Git) -> Result<Index> {
        let path = index_of(q, git);
        let was = match std::fs::metadata(&path) {
            Ok(m) => Some((std::fs::read(&path)?, m.modified()?)),
            Err(_) => None,
        };
        let mut files: HashMap<Vec<u8>, Vec<Entry>> = HashMap::new();
        if let Some((data, _)) = &was {
            for (path, entry, _) in parsed(q, git, data)? {
                files.entry(path).or_default().push(entry);
            }
        }
        Ok(Index { path, was, files })
    }

    /// Put it back as it was, time included.
    pub(super) fn restore(&self) -> Result<()> {
        match &self.was {
            Some((data, time)) => {
                std::fs::write(&self.path, data)?;
                set_time(&self.path, *time)
            }
            None => Ok(std::fs::remove_file(&self.path)?),
        }
    }

    /// Run a git command that writes this index and needs no file of the worktree. Git, with the filters off, would
    /// take an unchanged file as new as the index for a changed one, and note that: it is shown a worktree with no
    /// files, and the index keeps its time, by which git goes on asking about files as new as it.
    pub(super) fn only(&self, q: &Quarantine, git: &Git, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        let time = std::fs::metadata(&self.path)?.modified()?;
        let nothing = q.folder().join("nothing");
        std::fs::create_dir_all(&nothing)?;
        let git = git
            .at(&nothing)
            .with_env("GIT_DIR", &q.git_dir.to_string_lossy())
            .with_env("GIT_WORK_TREE", &nothing.to_string_lossy())
            .with_env("GIT_INDEX_FILE", &self.path.to_string_lossy());
        // (a daemon would be started for that folder)
        let out = git.run_bytes(&[&["-c", "core.fsmonitor=false"], args].concat(), input)?;
        set_time(&self.path, time)?;
        Ok(out)
    }
}

/// Git tells a file changed since the index was written from one that is not by the time of the index file: a copy, or
/// one written again with the same entries, must have the time of the original (see also `journal::snapshot_tree`).
pub(super) fn set_time(index: &Path, time: SystemTime) -> Result<()> {
    // (its owner may do that to a file that is read-only, as the copy of such an index is)
    Ok(File::open(index)?.set_modified(time)?)
}

/// What is asked of the files git is about to stage.
pub(super) struct Ask<'a> {
    pub q: &'a Quarantine,
    /// At the root of the worktree, with the private index.
    pub git: &'a Git,
    /// Where the caller's `specs` are named from.
    pub dir: &'a Path,
    pub specs: &'a [String],
    /// The names of the filters that have a program, and the options that turn them off.
    pub drivers: &'a BTreeSet<String>,
    pub off: &'a [String],
    pub index: &'a Index,
    /// The index is what a merge just made here: its files are as git wrote them.
    pub merged: bool,
}

/// What there is to know before `git add`.
#[derive(Default)]
pub(super) struct Ahead {
    /// The files git may stage; one it stages beside them changed meanwhile.
    pub seen: HashSet<Vec<u8>>,
    /// Pathspecs for those refused already.
    pub without: Vec<String>,
    /// Files with a filter that are as they were, by their paths, with the times they have.
    kept: Vec<(Vec<u8>, Option<Stat>)>,
}

impl Ahead {
    /// So much is refused that git need not look at the rest.
    pub(super) fn too_many(&self) -> bool {
        self.without.len() > MANY
    }

    pub(super) fn keeps(&self) -> bool {
        !self.kept.is_empty()
    }

    /// Mark the kept files in the index so that git passes over them, or take the marks away.
    pub(super) fn mark(&self, ask: &Ask<'_>, on: bool) -> Result<()> {
        if self.keeps() {
            let paths: Vec<&[u8]> = self.kept.iter().map(|(p, _)| p.as_slice()).collect();
            let how = if on { "--assume-unchanged" } else { "--no-assume-unchanged" };
            let args = ["-c", "index.sparse=false", "update-index", how, "-z", "--stdin"];
            let args = ask.off.iter().map(String::as_str).chain(args).collect::<Vec<_>>();
            ask.index.only(ask.q, ask.git, &args, Some(&lines(&paths)))?;
        }
        Ok(())
    }

    /// While they are marked: where times are coarse, the index is written once more, a moment later and with every
    /// other file as new as it read again. Then the kept files are older than it, and known by that the next time.
    pub(super) fn settle(&self, ask: &Ask<'_>) -> Result<()> {
        if self.keeps() && fine_times(ask.q.folder()).is_none() {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let args = ["-c", "index.sparse=false", "update-index", "-q", "--refresh", "--force-write-index"];
            // (it fails when some file is changed, which it may be)
            ask.git.output(&ask.off.iter().map(String::as_str).chain(args).collect::<Vec<_>>(), None)?;
        }
        Ok(())
    }

    /// The kept files are still as they were, now that git is done.
    pub(super) fn still(&self, git: &Git, batch: &mut Batch<'_>) {
        for (path, stat) in &self.kept {
            if stat_of(&git.dir.join(os(path))) != *stat {
                batch.failed(path, FILTERED);
            }
        }
    }

    fn refuse(&mut self, path: &[u8]) {
        self.without.push(format!(":(top,exclude,literal){}", String::from_utf8_lossy(path)));
    }
}

/// Paths for the standard input of git.
fn lines(paths: &[&[u8]]) -> Vec<u8> {
    paths.iter().flat_map(|p| [p, &b"\0"[..]]).collect::<Vec<_>>().concat()
}

/// A tracked or new file git may stage.
struct Candidate<'a> {
    path: &'a [u8],
    file: PathBuf,
    len: u64,
}

/// Look at what git is about to stage; `late`: files it staged the last time that were not among them.
pub(super) fn look(ask: &Ask<'_>, late: &BTreeSet<Vec<u8>>, batch: &mut Batch<'_>) -> Result<Ahead> {
    let mut found = Ahead::default();
    // (git add says what is wrong with the paths when there is something)
    let list = ask.q.reading(&ask.git.at(ask.dir));
    let args = ["-c", "index.sparse=false", "ls-files", "-o", "-m", "--exclude-standard", "--full-name", "-z", "--"];
    let args = ask.off.iter().map(String::as_str).chain(args).chain(ask.specs.iter().map(String::as_str));
    let list = list.output(&args.collect::<Vec<_>>(), None)?;
    if list.status.success() {
        found.seen.extend(records(&list.stdout).map(<[u8]>::to_vec));
    }
    found.seen.extend(late.iter().cloned());
    let mut paths: Vec<Vec<u8>> = found.seen.iter().cloned().collect();
    paths.sort();
    let regular = |path| {
        let file = ask.git.dir.join(os(path));
        let m = std::fs::symlink_metadata(&file).ok().filter(|m| m.is_file())?;
        Some(Candidate { path, len: m.len(), file })
    };
    let mut files: Vec<Candidate<'_>> = paths.iter().filter_map(|p| regular(p)).collect();
    if !ask.drivers.is_empty() {
        filters(ask, &mut files, &mut found, batch)?;
    }
    sizes(ask, &mut files, &mut found, batch)?;
    if !found.too_many() {
        lend(ask, &files, batch)?;
    }
    Ok(found)
}

/// Take those that a filter is for out of `files`: kept when nobody changed them, else refused. A pointer of git-lfs in
/// the place of its file is staged as it is.
fn filters(ask: &Ask<'_>, files: &mut Vec<Candidate<'_>>, found: &mut Ahead, batch: &mut Batch<'_>) -> Result<()> {
    let paths: Vec<&[u8]> = files.iter().map(|f| f.path).collect();
    let names = attributes(ask.git, &["filter"], &paths)?;
    let mut has = names.iter().map(|n| ask.drivers.iter().any(|d| d.as_bytes() == n[0]));
    let (mut mine, mut rest) = (vec![], vec![]);
    for (f, name) in std::mem::take(files).into_iter().zip(&names) {
        if has.next() == Some(true) { mine.push((f, name[0] == b"lfs")) } else { rest.push(f) }
    }
    *files = rest;
    if mine.is_empty() {
        return Ok(());
    }
    let mut was = unchanged(ask, &mine)?;
    for (f, lfs) in mine {
        match was.remove(f.path) {
            Some(Was::Same) => found.kept.push((f.path.to_vec(), stat_of(&f.file))),
            _ if lfs && f.len < 1024 && std::fs::read(&f.file).is_ok_and(|b| super::stage::is_pointer(&b)) => {
                files.push(f);
            }
            was => {
                batch.failed(f.path, if was.is_some() { FILTERED_UNSURE } else { FILTERED });
                found.refuse(f.path);
            }
        }
    }
    Ok(())
}

/// What is known of a file with a filter that git would read again.
enum Was {
    /// It is what git wrote when it made the entry of the index.
    Same,
    /// It has the times of its entry, but so would one changed in the same moment.
    Unsure,
}

/// Those of `files` that nobody changed since git wrote them for a commit (`HEAD`, `MERGE_HEAD`) or a merge: without
/// the program of the filter only their times tell, or the hash a pointer of git-lfs has.
fn unchanged<'a>(ask: &Ask<'_>, files: &[(Candidate<'a>, bool)]) -> Result<HashMap<&'a [u8], Was>> {
    let mut found = HashMap::new();
    let tracked: Vec<_> = files.iter().filter(|(f, _)| ask.index.files.contains_key(f.path)).collect();
    if tracked.is_empty() {
        return Ok(found);
    }
    let entries = index_stats(ask.git)?;
    let made = if ask.merged { vec![] } else { made_by_git(ask)? };
    let of_git = |path: &[u8], e: &Entry| ask.merged || made.iter().any(|m| m.get(path).is_some_and(|x| x.1 == e.1));
    let time = ask.index.was.as_ref().and_then(|(_, t)| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    let time = time.map_or((0, 0), |t| (t.as_secs() as u32, t.subsec_nanos()));
    let mut fine = None;
    let mut asked = vec![];
    for (f, lfs) in tracked {
        let Some((entry, stat)) = entries.get(f.path).filter(|(e, _)| of_git(f.path, e) && is_mode(&f.file, &e.0))
        else {
            continue;
        };
        let now = stat_of(&f.file);
        // git notes a size of 0 for one it could not be sure of
        let smudged = stat.size == 0 && f.len != 0;
        let as_was = now.is_some_and(|n| n.same(&Stat { size: if smudged { n.size } else { stat.size }, ..*stat }));
        // (nothing of the last change could be in the moment the index was written)
        let older = (stat.mtime, stat.mtime_ns).max((stat.ctime, stat.ctime_ns)) < time && stat.ctime_ns != 0;
        let sure = as_was
            && (ask.merged
                || (older && !smudged && time.1 != 0)
                || *fine.get_or_insert_with(|| fine_times(ask.q.folder())) == now.map(|n| n.dev));
        if sure {
            found.insert(f.path, Was::Same);
            continue;
        }
        if as_was {
            found.insert(f.path, Was::Unsure);
        }
        if *lfs {
            asked.push((f, entry.1.clone()));
        }
    }
    let ids: Vec<String> = asked.iter().map(|(_, id)| id.clone()).collect();
    let pointers = pointers(&ask.q.reading(ask.git), &ids)?;
    for (f, id) in asked {
        let says = pointers.get(&id).and_then(|text| {
            let text = std::str::from_utf8(text).ok()?;
            let of = |key: &str| text.lines().find_map(|l| l.strip_prefix(key));
            Some((of("size ")?.parse().ok()?, of("oid sha256:")?.to_string()))
        });
        if says.is_some_and(|(len, sha): (u64, String)| len == f.len && sha256(&f.file).is_ok_and(|s| s == sha)) {
            found.insert(f.path, Was::Same);
        }
    }
    Ok(found)
}

/// The files of the commits and of the merge that git writes into a worktree.
fn made_by_git(ask: &Ask<'_>) -> Result<Vec<BTreeMap<Vec<u8>, Entry>>> {
    let heads = std::fs::read_to_string(ask.q.git_dir.join("MERGE_HEAD")).unwrap_or_default();
    // (the tree of the merge, or of the revert, in progress)
    let names = ["HEAD^{tree}", "AUTO_MERGE^{tree}"].into_iter().map(String::from);
    let names = names.chain(heads.lines().map(|h| format!("{}^{{tree}}", h.trim())));
    let git = ask.q.reading(ask.git);
    let trees = names.filter_map(|n| git.run(&["rev-parse", "--verify", "-q", &n]).ok());
    trees.map(|t| in_commit(&git, Some(&t))).collect()
}

/// Every merged entry of the index with the times it has.
fn index_stats(git: &Git) -> Result<HashMap<Vec<u8>, (Entry, Stat)>> {
    let out = git.run_bytes(&["ls-files", "-s", "--debug", "-z"], None)?;
    let odd = || cannot("operation", "index", "git ls-files answered something else");
    let (mut at, mut found) = (&out[..], HashMap::new());
    while !at.is_empty() {
        // `<mode> <id> <stage>\t<path>\0`, then five lines of numbers
        let nul = at.iter().position(|&b| b == 0).ok_or_else(odd)?;
        let tab = at.iter().position(|&b| b == b'\t').filter(|t| *t < nul).ok_or_else(odd)?;
        let head = String::from_utf8_lossy(&at[..tab]).into_owned();
        let path = at[tab + 1..nul].to_vec();
        let rest = &at[nul + 1..];
        let end = rest.iter().enumerate().filter(|(_, b)| **b == b'\n').nth(4).ok_or_else(odd)?.0;
        let text = String::from_utf8_lossy(&rest[..end]).into_owned();
        let numbers = text.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok());
        let numbers: Vec<u32> = numbers.take(9).collect();
        let ([mode, id, stage], [ctime, ctime_ns, mtime, mtime_ns, dev, ino, uid, gid, size]) =
            (&head.split(' ').collect::<Vec<_>>()[..], &numbers[..])
        else {
            return Err(odd());
        };
        let [ctime, ctime_ns, mtime, mtime_ns] = [*ctime, *ctime_ns, *mtime, *mtime_ns];
        let (dev, ino, uid, gid, size) = (*dev, *ino, *uid, *gid, *size);
        if *stage == "0" {
            let stat = Stat { ctime, ctime_ns, mtime, mtime_ns, dev, ino, uid, gid, size };
            found.insert(path, ((mode.to_string(), id.to_string()), stat));
        }
        at = &rest[end + 1..];
    }
    Ok(found)
}

/// The file system of `dir` (its device), when a file written right after its times were asked for always gets other
/// ones: then a file with the times git noted is the one git saw. Others give all writes of some milliseconds the same.
#[cfg(unix)]
fn fine_times(dir: &Path) -> Option<u32> {
    use std::io::Write;
    use std::os::unix::fs::MetadataExt;
    let path = dir.join("times");
    fine_by(|| {
        let start = std::time::Instant::now();
        let mut seen = HashSet::new();
        let mut file = File::create(&path).ok()?;
        let mut dev = 0;
        for _ in 0..WRITES {
            file.write_all(b"x").ok()?;
            let m = file.metadata().ok()?;
            dev = m.dev() as u32;
            seen.insert((m.ctime(), m.ctime_nsec()));
        }
        Some((dev, seen.len(), start.elapsed()))
    })
}

/// How many writes [`fine_times`] looks at, and how often at most.
#[cfg(unix)]
const WRITES: usize = 8;
#[cfg(unix)]
const LOOKS: usize = 5;

/// What `look` says of a file system: its device, how many different times [`WRITES`] writes got, and how long that took.
/// A look during which this process had to wait for the processor says nothing, and is repeated: on a busy computer that
/// is no sign of a coarse clock.
#[cfg(unix)]
fn fine_by(mut look: impl FnMut() -> Option<(u32, usize, std::time::Duration)>) -> Option<u32> {
    for _ in 0..LOOKS {
        let (dev, times, took) = look()?;
        if times < WRITES {
            return None;
        }
        // (in less than one tick of a coarse clock: it could not have given so many)
        if took.as_micros() < 4000 {
            return Some(dev);
        }
    }
    None
}

#[cfg(not(unix))]
fn fine_times(_: &Path) -> Option<u32> {
    None
}

#[cfg(unix)]
fn stat_of(file: &Path) -> Option<Stat> {
    std::fs::symlink_metadata(file).ok().map(|m| crate::snapshot::unix::stat_of(&m))
}

#[cfg(not(unix))]
fn stat_of(_: &Path) -> Option<Stat> {
    None
}

/// The file is executable or not, as `mode` says.
#[cfg(unix)]
fn is_mode(file: &Path, mode: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = std::fs::symlink_metadata(file).is_ok_and(|m| m.permissions().mode() & 0o100 != 0);
    mode == if runs { "100755" } else { "100644" }
}

#[cfg(not(unix))]
fn is_mode(_: &Path, _: &str) -> bool {
    false
}

fn sha256(file: &Path) -> std::io::Result<String> {
    let mut h = Sha256::new();
    chunks(file, |b| {
        h.update(b);
        true
    })?;
    Ok(super::hex(&h.finalize()))
}

/// Give the file to `f` piece by piece, as long as it wants more.
fn chunks(file: &Path, mut f: impl FnMut(&[u8]) -> bool) -> std::io::Result<()> {
    use std::io::Read;
    let (mut file, mut buf) = (File::open(file)?, vec![0; 1 << 16]);
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) if !f(&buf[..n]) => return Ok(()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// How many CRLF line ends the file has, up to `most`.
fn crlfs(file: &Path, most: u64) -> std::io::Result<u64> {
    let (mut n, mut cr) = (0, false);
    chunks(file, |b| {
        for &c in b {
            n += (cr && c == b'\n') as u64;
            cr = c == b'\r';
        }
        n < most
    })?;
    Ok(n)
}

/// The values of the attributes `names` for each of `paths`.
pub(super) fn attributes(git: &Git, names: &[&str], paths: &[&[u8]]) -> Result<Vec<Vec<Vec<u8>>>> {
    if paths.is_empty() {
        return Ok(vec![]);
    }
    let out = git.run_bytes(&[&["check-attr", "--stdin", "-z"], names].concat(), Some(&lines(paths)))?;
    // (path, attribute, value)*
    let values: Vec<Vec<u8>> = out.split(|&b| b == 0).skip(2).step_by(3).map(<[u8]>::to_vec).collect();
    if values.len() != paths.len() * names.len() {
        return Err(cannot("operation", "filter", "git check-attr answered something else"));
    }
    Ok(values.chunks(names.len()).map(<[_]>::to_vec).collect())
}

/// Those of the blobs `ids` that are pointers of git-lfs, with their texts.
pub(super) fn pointers(git: &Git, ids: &[String]) -> Result<BTreeMap<String, Vec<u8>>> {
    let small = ids.iter().zip(history::sizes(git, ids)?).filter(|(_, s)| s.as_ref().is_some_and(|(_, n)| *n < 1024));
    let small = history::read_objects(git, &small.map(|(id, _)| id.clone()).collect::<Vec<_>>())?;
    Ok(small.into_iter().filter(|(.., b)| super::stage::is_pointer(b)).map(|(id, _, b)| (id, b)).collect())
}

/// Refuse those of `files` that are over the limit however git stores them, and take them out.
fn sizes(ask: &Ask<'_>, files: &mut Vec<Candidate<'_>>, found: &mut Ahead, batch: &mut Batch<'_>) -> Result<()> {
    let (big, rest): (Vec<_>, Vec<_>) = std::mem::take(files).into_iter().partition(|f| batch.over_limit(f.len));
    *files = rest;
    let paths: Vec<&[u8]> = big.iter().map(|f| f.path).collect();
    let converted = attributes(ask.git, &["working-tree-encoding", "ident"], &paths)?;
    for (f, values) in big.into_iter().zip(converted) {
        // the least git may store of it: another encoding has up to 8 bytes for one (CRLF in UTF-32), a line end two
        let least = if values.iter().any(|v| !matches!(&v[..], b"unspecified" | b"unset")) {
            f.len / 8
        } else if batch.over_limit(f.len / 2) {
            f.len / 2
        } else {
            f.len - crlfs(&f.file, u64::MAX).unwrap_or(0).min(f.len)
        };
        if batch.too_big(f.path, least) {
            batch.file_name(f.path, None);
            found.refuse(f.path);
        } else {
            files.push(f);
        }
    }
    Ok(())
}

/// Lend git what it looks up in the store for `files`.
fn lend(ask: &Ask<'_>, files: &[Candidate<'_>], batch: &mut Batch<'_>) -> Result<()> {
    let mut asked: BTreeMap<&String, &[u8]> = BTreeMap::new();
    for f in files {
        // (what cannot be read git says itself)
        if let Some(e) = ask.index.files.get(f.path)
            && crlfs(&f.file, 1).unwrap_or(0) > 0
        {
            asked.extend(e.iter().map(|(_, id)| (id, f.path)));
        }
    }
    for (path, e) in &ask.index.files {
        let name = path.rsplit(|&b| b == b'/').next().unwrap_or_default();
        if matches!(name, b".gitattributes" | b".gitignore")
            && std::fs::symlink_metadata(ask.git.dir.join(os(path))).is_err()
        {
            asked.extend(e.iter().map(|(_, id)| (id, path.as_slice())));
        }
    }
    let ids: Vec<String> = asked.keys().map(|id| id.to_string()).collect();
    let read = ask.q.reading(&history::plain(ask.git)).read_many(&ids)?;
    for ((id, path), data) in asked.into_iter().zip(read) {
        match data.or_else(|| batch.in_files(id)) {
            Some(data) => ask.q.lend(id, &data)?,
            None => batch.failed(path, "the object is missing"),
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_look_at_the_clock_that_was_held_up_is_repeated() {
        let (quick, held_up) = (Duration::from_micros(30), Duration::from_millis(5));
        let answer = |looks: &[(usize, Duration)]| {
            let mut asked = 0;
            let fine = fine_by(|| {
                let (times, took) = looks[asked];
                asked += 1;
                Some((7, times, took))
            });
            (fine, asked)
        };
        assert_eq!(answer(&[(8, quick)]), (Some(7), 1));
        assert_eq!(answer(&[(8, held_up), (8, held_up), (8, quick)]), (Some(7), 3));
        // two writes with one time: a coarse clock, however long it took to see that
        assert_eq!(answer(&[(3, quick)]), (None, 1));
        assert_eq!(answer(&[(8, held_up), (7, held_up)]), (None, 2));
        // never in time: nothing is known of it, and it is not trusted
        assert_eq!(answer(&[(8, held_up); LOOKS]), (None, LOOKS));
    }
}
