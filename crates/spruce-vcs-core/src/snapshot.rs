//! A journal snapshot without git: what `git add -A --sparse -- :/ <excludes>` and `git write-tree` do on spruce's
//! private index (`<git dir>/spruce/snapshot-*.index`), done in this process. The index is the same file in git's
//! format (version 2; 2 and 3 are read), so either way of taking a snapshot can follow the other.
//!
//! The worktree is walked folder by folder against the index: a tracked file whose stat data matches its entry, and
//! is older than the index itself (git's "racy git" rule: by (seconds, nanoseconds) when both the entry and the
//! index file have nanoseconds, else by whole seconds; as new as the index is racy, see [`older_than_index`]), is
//! not read again; changed and new files are read and
//! written as blobs, trees through [`Odb`]. A folder whose entries did not change keeps its tree from the index's
//! cache-tree (`TREE`) extension. Ignore rules are git's: this module picks the files (`.gitignore` per folder, its
//! rules applying below its folder; `info/exclude`; `core.excludesFile` or `$XDG_CONFIG_HOME/git/ignore`), and
//! gix-ignore / gix-glob parse and match their patterns; the last matching rule wins, from the deepest `.gitignore`
//! up to the global files. An ignore file gix-ignore reads otherwise than git goes to git (`gix_ignore_differs`).
//! Tracked files are updated even when ignored. The tree is byte for byte the one git writes.
//!
//! `core.ignorecase` (set by `git init` on macOS and Windows) is followed as git does: ignore patterns match ASCII
//! letters in either case (gix-glob's `Case::Fold`, git's `WM_CASEFOLD`). Where git would also look a name up in the index ignoring case (a file renamed only in
//! case, names in one folder that differ only in case, a non-ASCII name the file system may fold) it is left to git.
//!
//! Whatever this cannot be sure of gives `None`, and the caller runs git as before: a sparse worktree, line-ending
//! or filter attributes, `core.autocrlf`, `core.fileMode=false`, `core.symlinks=false`, a name that differs only
//! in case under `core.ignorecase`, a non-ASCII name with `core.precomposeunicode` or `core.ignorecase`, a
//! submodule or nested repository, a split or v4 index, an unknown index extension, an `exclude` entry with glob
//! characters, an unreadable file, an ignore file gix-ignore reads otherwise than git.

use crate::git::Odb;
use crate::ignore::attributes_may_convert;
use crate::repo::Repo;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Why the snapshot goes to git (only named in the code: the caller just runs git).
type Bail = &'static str;

/// The tree of `dir` (a worktree of `repo` whose git directory is `git_dir`) minus `exclude`, the untracked
/// `snapshot_ignore` folders `caches` and the untracked paths `rules` leave out (see `paths.rs`), kept in the private
/// index `index`, its objects written to `odb`; `None`: git must do it. With safe mode on (the caller holds back what
/// is written) every file it reads or keeps is checked before the first object is let into the store, and a refusal
/// is an error: git would not be let to do it either.
#[allow(clippy::too_many_arguments)]
pub(crate) fn take(
    repo: &Repo,
    odb: &Odb,
    dir: &Path,
    git_dir: &Path,
    index: &Path,
    exclude: &[String],
    caches: &[String],
    rules: &crate::paths::PathRules,
) -> crate::error::Result<Option<String>> {
    #[cfg(unix)]
    {
        let mut refused = None;
        let tree = unix::take(repo, odb, dir, git_dir, index, exclude, caches, rules, &mut refused).ok();
        refused.map_or(Ok(tree), Err)
    }
    #[cfg(not(unix))]
    {
        let _ = (repo, odb, dir, git_dir, index, exclude, caches, rules);
        Ok(None)
    }
}

/// The paths of an index file (any stage), for `ls-files --cached`; `None` when this reader cannot list them all
/// (no such file is `Some(vec![])`; a split, sparse or v4 index is `None`).
pub(crate) fn index_paths(path: &Path) -> Option<Vec<Vec<u8>>> {
    let data = match std::fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(vec![]),
        Err(_) => return None,
    };
    let idx = parse(&data, true).ok()?;
    Some(idx.entries.into_iter().map(|e| e.path).collect())
}

/// An entry's stat data as git keeps it (each field cut to 32 bits).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Stat {
    ctime: u32,
    ctime_ns: u32,
    mtime: u32,
    mtime_ns: u32,
    dev: u32,
    ino: u32,
    uid: u32,
    gid: u32,
    size: u32,
}

impl Stat {
    /// Equal for the clean check: everything but the device (git does not compare it either).
    fn same(&self, o: &Stat) -> bool {
        (self.ctime, self.ctime_ns, self.mtime, self.mtime_ns, self.ino, self.uid, self.gid, self.size)
            == (o.ctime, o.ctime_ns, o.mtime, o.mtime_ns, o.ino, o.uid, o.gid, o.size)
    }
}

/// How an entry of the new index came to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// Not looked at (an excluded path): as the old index had it.
    Kept,
    /// Its stat data matched: unchanged.
    Clean,
    /// Read from the worktree now.
    Read,
}

#[derive(Clone, Debug)]
struct Entry {
    path: Vec<u8>,
    st: Stat,
    mode: u32,
    oid: [u8; 20],
    seen: Seen,
}

/// The id of the empty blob: a zero size in its entry is real, not a smudge.
const EMPTY_BLOB: [u8; 20] = [
    0xe6, 0x9d, 0xe2, 0x9b, 0xb2, 0xd1, 0xd6, 0x43, 0x4b, 0x8b, 0x29, 0xae, 0x77, 0x5a, 0xd8, 0xc2, 0xe4, 0x8c, 0x53,
    0x91,
];

/// A folder of the cache-tree extension: how many entries it covers and its tree (`None`: invalidated).
type CacheTree = HashMap<Vec<u8>, (i64, Option<[u8; 20]>)>;

struct Index {
    entries: Vec<Entry>,
    tree: CacheTree,
}

/// An index file read: version 2 or 3, stage 0 only, no flags beyond the name length (unless `lenient`, which
/// lists the paths of any stage and flag). Extensions: `TREE` is read, the optional ones git rebuilds by itself
/// (`REUC`, `UNTR`, `FSMN`, `EOIE`, `IEOT`) are dropped, any other is an error.
fn parse(data: &[u8], lenient: bool) -> Result<Index, Bail> {
    if data.len() < 12 + 20 || &data[..4] != b"DIRC" {
        return Err("not an index file");
    }
    let be32 = |at: usize| -> Result<u32, Bail> {
        data.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes"))).ok_or("index cut short")
    };
    let version = be32(4)?;
    if version != 2 && version != 3 {
        return Err("index version 4");
    }
    let count = be32(8)? as usize;
    let end = data.len() - 20;
    let mut at = 12;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        if at + 62 > end {
            return Err("index cut short");
        }
        let f = |i: usize| be32(at + 4 * i);
        let st = Stat {
            ctime: f(0)?,
            ctime_ns: f(1)?,
            mtime: f(2)?,
            mtime_ns: f(3)?,
            dev: f(4)?,
            ino: f(5)?,
            uid: f(7)?,
            gid: f(8)?,
            size: f(9)?,
        };
        let mode = f(6)?;
        let oid: [u8; 20] = data[at + 40..at + 60].try_into().expect("20 bytes");
        let flags = u16::from_be_bytes([data[at + 60], data[at + 61]]);
        let mut fixed = 62;
        if flags & 0x4000 != 0 {
            if version < 3 || at + 64 > end {
                return Err("extended flags in a version 2 index");
            }
            let ext = u16::from_be_bytes([data[at + 62], data[at + 63]]);
            if ext != 0 && !lenient {
                return Err("skip-worktree or intent-to-add entry");
            }
            fixed = 64;
        }
        if !lenient {
            if flags & 0x8000 != 0 {
                return Err("assume-unchanged entry");
            }
            if flags & 0x3000 != 0 {
                return Err("unmerged entry");
            }
            if !matches!(mode, 0o100644 | 0o100755 | 0o120000) {
                return Err("a submodule or an unknown mode in the index");
            }
        }
        let name_at = at + fixed;
        let len = (flags & 0xfff) as usize;
        let len = if len < 0xfff {
            len
        } else {
            data[name_at..end].iter().position(|&b| b == 0).ok_or("index name without an end")?
        };
        if name_at + len > end {
            return Err("index cut short");
        }
        entries.push(Entry { path: data[name_at..name_at + len].to_vec(), st, mode, oid, seen: Seen::Kept });
        at += (fixed + len + 8) & !7;
    }
    let mut tree = CacheTree::new();
    while at + 8 <= end {
        let sig = &data[at..at + 4];
        let size = be32(at + 4)? as usize;
        let body = data.get(at + 8..at + 8 + size).ok_or("index extension cut short")?;
        match sig {
            b"TREE" => tree = parse_cache_tree(body).unwrap_or_default(),
            b"REUC" | b"UNTR" | b"FSMN" | b"EOIE" | b"IEOT" => {}
            _ if lenient && sig[0].is_ascii_uppercase() => {}
            _ => return Err("an index extension this reader does not know (split or sparse index?)"),
        }
        at += 8 + size;
    }
    Ok(Index { entries, tree })
}

/// The cache-tree extension: each folder (`""` the root, `a/b`) with its entry count and tree id.
fn parse_cache_tree(mut data: &[u8]) -> Option<CacheTree> {
    fn node(data: &mut &[u8], prefix: &[u8], out: &mut CacheTree) -> Option<()> {
        let nul = data.iter().position(|&b| b == 0)?;
        let name = &data[..nul];
        let path = if prefix.is_empty() { name.to_vec() } else { [prefix, b"/", name].concat() };
        let rest = &data[nul + 1..];
        let nl = rest.iter().position(|&b| b == b'\n')?;
        let line = std::str::from_utf8(&rest[..nl]).ok()?;
        let (count, subs) = line.split_once(' ')?;
        let (count, subs): (i64, usize) = (count.parse().ok()?, subs.parse().ok()?);
        let mut rest = &rest[nl + 1..];
        let oid = if count >= 0 {
            let id: [u8; 20] = rest.get(..20)?.try_into().ok()?;
            rest = &rest[20..];
            Some(id)
        } else {
            None
        };
        out.insert(path.clone(), (count, oid));
        *data = rest;
        for _ in 0..subs {
            node(data, &path, out)?;
        }
        Some(())
    }
    let mut out = CacheTree::new();
    node(&mut data, b"", &mut out)?;
    Some(out)
}

/// A folder of the new tree: its name, how many entries it covers, its id, its folders.
struct Node {
    name: Vec<u8>,
    count: usize,
    oid: [u8; 20],
    children: Vec<Node>,
}

/// The index file for `entries` (version 2) with the cache-tree of `root`, checksum included. Entries read just
/// now whose files changed within the last second, and entries kept unseen that were racy in the old index, get a
/// zero size ("smudged", as git does): the next reader, git or this one, reads them again.
fn serialize(entries: &[Entry], root: &Node, now: u128, old_mtime: Option<(u32, u32)>) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + entries.len() * 96);
    out.extend_from_slice(b"DIRC");
    out.extend_from_slice(&2u32.to_be_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for e in entries {
        let smudge = match e.seen {
            Seen::Read => recent(&e.st, now),
            Seen::Kept => old_mtime.is_none_or(|m| !older_than_index(&e.st, m)),
            Seen::Clean => false,
        };
        let size = if smudge { 0 } else { e.st.size };
        for v in
            [e.st.ctime, e.st.ctime_ns, e.st.mtime, e.st.mtime_ns, e.st.dev, e.st.ino, e.mode, e.st.uid, e.st.gid, size]
        {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&e.oid);
        out.extend_from_slice(&(e.path.len().min(0xfff) as u16).to_be_bytes());
        out.extend_from_slice(&e.path);
        let pad = ((62 + e.path.len() + 8) & !7) - (62 + e.path.len());
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    let mut tree = vec![];
    write_cache_tree(root, &mut tree);
    out.extend_from_slice(b"TREE");
    out.extend_from_slice(&(tree.len() as u32).to_be_bytes());
    out.extend_from_slice(&tree);
    let sum = sha1_smol::Sha1::from(&out).digest().bytes();
    out.extend_from_slice(&sum);
    out
}

/// An entry whose stat data still matches its file is clean only when its mtime is strictly older than the index
/// file's `idx` (seconds, nanoseconds): by both parts when both have nanoseconds, else (a file system or an index
/// with whole seconds) by seconds alone. As new as the index means racy: the file may have changed after it was
/// read, within the same tick, and it is read again.
fn older_than_index(st: &Stat, idx: (u32, u32)) -> bool {
    if st.mtime_ns != 0 && idx.1 != 0 { (st.mtime, st.mtime_ns) < idx } else { st.mtime < idx.0 }
}

/// The file may have changed again within the clock tick of its modification time after it was read (the read
/// began after `now`, ns since the epoch): its mtime is within 20 ms of `now` (a file system with fine times), or
/// in the same or the previous second (whole seconds), or later.
fn recent(st: &Stat, now: u128) -> bool {
    let m = st.mtime as u128 * 1_000_000_000 + st.mtime_ns as u128;
    let margin = if st.mtime_ns != 0 { 20_000_000 } else { 2_000_000_000 };
    m + margin >= now
}

/// One cache-tree node and its folders, as git writes them (folders ordered by name length, then bytes).
fn write_cache_tree(n: &Node, out: &mut Vec<u8>) {
    out.extend_from_slice(&n.name);
    out.push(0);
    out.extend_from_slice(format!("{} {}\n", n.count, n.children.len()).as_bytes());
    out.extend_from_slice(&n.oid);
    let mut kids: Vec<&Node> = n.children.iter().collect();
    kids.sort_by(|a, b| a.name.len().cmp(&b.name.len()).then_with(|| a.name.cmp(&b.name)));
    for k in kids {
        write_cache_tree(k, out);
    }
}

/// Objects known to be in a repository (the objects folder, the id): a tree reused from the cache-tree is checked
/// once per process, as git checks it before trusting it.
type Known = HashSet<(PathBuf, [u8; 20])>;

fn known_objects() -> &'static std::sync::Mutex<Known> {
    static KNOWN: std::sync::OnceLock<std::sync::Mutex<Known>> = std::sync::OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

/// Pack index files read in this process: path → (size, mtime, contents).
type PackIndexes = HashMap<PathBuf, (u64, std::time::SystemTime, std::sync::Arc<Vec<u8>>)>;

fn pack_indexes() -> &'static std::sync::Mutex<PackIndexes> {
    static PACKS: std::sync::OnceLock<std::sync::Mutex<PackIndexes>> = std::sync::OnceLock::new();
    PACKS.get_or_init(Default::default)
}

/// The tree `oid` is in `odb`. A journal store is looked at each time (another process may prune it), the project's
/// objects once per process.
fn tree_exists(odb: &Odb, oid: &[u8; 20]) -> bool {
    if odb.is_volatile() {
        let hex: String = oid.iter().map(|b| format!("{b:02x}")).collect();
        return odb.has("tree", &hex);
    }
    object_exists(&odb.dir, oid)
}

/// The object is in the repository: a loose file, or listed in a pack index (version 2).
fn object_exists(objects: &Path, oid: &[u8; 20]) -> bool {
    let key = (objects.to_path_buf(), *oid);
    if known_objects().lock().is_ok_and(|k| k.contains(&key)) {
        return true;
    }
    let hex: String = oid.iter().map(|b| format!("{b:02x}")).collect();
    let found = objects.join(&hex[..2]).join(&hex[2..]).exists() || in_a_pack(objects, oid);
    if found && let Ok(mut k) = known_objects().lock() {
        if k.len() > 1 << 20 {
            k.clear();
        }
        k.insert(key);
    }
    found
}

pub(crate) fn in_a_pack(objects: &Path, oid: &[u8; 20]) -> bool {
    let Ok(dir) = std::fs::read_dir(objects.join("pack")) else { return false };
    for e in dir.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "idx") {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let Ok(mtime) = meta.modified() else { continue };
        let cached = pack_indexes()
            .lock()
            .ok()
            .and_then(|c| c.get(&path).filter(|(l, m, _)| *l == meta.len() && *m == mtime).map(|(_, _, d)| d.clone()));
        let data = match cached {
            Some(d) => d,
            None => {
                let Ok(d) = std::fs::read(&path) else { continue };
                let d = std::sync::Arc::new(d);
                if let Ok(mut c) = pack_indexes().lock() {
                    c.insert(path.clone(), (meta.len(), mtime, d.clone()));
                }
                d
            }
        };
        if idx_has(&data, oid) {
            return true;
        }
    }
    false
}

/// A version 2 pack index lists the object.
fn idx_has(d: &[u8], oid: &[u8; 20]) -> bool {
    if d.len() < 8 + 1024 || d[..8] != [0xff, b't', b'O', b'c', 0, 0, 0, 2] {
        return false;
    }
    let fan = |i: usize| u32::from_be_bytes(d[8 + 4 * i..12 + 4 * i].try_into().expect("4 bytes")) as usize;
    let (mut lo, mut hi) = (if oid[0] == 0 { 0 } else { fan(oid[0] as usize - 1) }, fan(oid[0] as usize));
    while lo < hi {
        let mid = (lo + hi) / 2;
        let Some(name) = d.get(1032 + 20 * mid..1052 + 20 * mid) else { return false };
        match name.cmp(&oid[..]) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => return true,
        }
    }
    false
}

/// An ignore file with a pattern gix-glob's `Case::Fold` matches otherwise than git's `WM_CASEFOLD`. gix-glob
/// lowercases the whole pattern; git folds the text and the pattern's plain characters, but not a letter after `\`
/// or in a bracket expression (`[A]` matches nothing then, as `\A` does), and it tries a range once more with the
/// text's letter in upper case (gix-glob with both ends in upper case, and reversed). The same in both: a range of
/// two lower-case letters in order, a range whose ends are both not letters and in order, an upper-case letter in a
/// bracket expression that also holds it in lower case (`[Dd]`: the upper one matches nothing in git, the lower one
/// both cases). Anything else with an upper-case letter in a bracket expression or after `\` goes to git.
fn gix_fold_differs(text: &[u8]) -> bool {
    text.split(|&b| b == b'\n').any(|line| {
        let p = line.strip_suffix(b"\r").unwrap_or(line);
        let mut i = 0;
        while i < p.len() {
            match p[i] {
                b'\\' => {
                    if p.get(i + 1).is_some_and(u8::is_ascii_uppercase) {
                        return true;
                    }
                    i += 2;
                }
                b'[' => match class_fold_differs(p, i + 1) {
                    Some(end) => i = end + 1,
                    None => return true,
                },
                _ => i += 1,
            }
        }
        false
    })
}

/// The bracket expression of `p` from `j` (just after its `[`): `Some(index of its closing ])` when gix-glob folds
/// it as git does, `None` when not (or when it does not close, with an upper-case letter in the rest).
fn class_fold_differs(p: &[u8], mut j: usize) -> Option<usize> {
    if matches!(p.get(j), Some(b'!' | b'^')) {
        j += 1;
    }
    let letter = |c: u8| c.is_ascii_alphabetic();
    let mut members: Vec<u8> = vec![];
    let mut prev: Option<u8> = None;
    let mut first = true;
    loop {
        let Some(&c) = p.get(j) else {
            return if p.iter().any(u8::is_ascii_uppercase) { None } else { Some(p.len()) };
        };
        if c == b']' && !first {
            break;
        }
        first = false;
        if c == b'\\' {
            let n = *p.get(j + 1)?;
            if n.is_ascii_uppercase() {
                return None;
            }
            members.push(n);
            prev = Some(n);
            j += 2;
        } else if c == b'-' && prev.is_some() && p.get(j + 1).is_some_and(|&n| n != b']') {
            let lo = prev.take().expect("checked");
            let mut hi = p[j + 1];
            j += 2;
            if hi == b'\\' {
                hi = *p.get(j)?;
                j += 1;
            }
            let same =
                lo <= hi && ((lo.is_ascii_lowercase() && hi.is_ascii_lowercase()) || (!letter(lo) && !letter(hi)));
            if !same {
                return None;
            }
        } else if c == b'[' && p.get(j + 1) == Some(&b':') {
            let close = j + 2 + p[j + 2..].iter().position(|&b| b == b']')?;
            if p[j..close].iter().any(u8::is_ascii_uppercase) {
                return None;
            }
            prev = None;
            j = close + 1;
        } else {
            members.push(c);
            prev = Some(c);
            j += 1;
        }
    }
    let lone_upper = members.iter().any(|&m| m.is_ascii_uppercase() && !members.contains(&m.to_ascii_lowercase()));
    if lone_upper { None } else { Some(j) }
}

/// A file name git would refuse to add (`verify_path`: `.git` and what NTFS or HFS+ read as `.git`): left to git,
/// which says so.
fn suspicious_name(name: &[u8]) -> bool {
    if name.is_ascii() && !matches!(name.first(), Some(b'.' | b'g' | b'G')) {
        return false;
    }
    let plain: Vec<u8> = name.iter().filter(|b| b.is_ascii()).map(|b| b.to_ascii_lowercase()).collect();
    let Some(rest) = plain.strip_prefix(b".git") else { return plain == b"git~1" };
    rest.iter().all(|&b| b == b' ' || b == b'.') || rest.starts_with(b":")
}

fn hex(oid: &[u8; 20]) -> String {
    oid.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs::MetadataExt;

    fn os(p: &[u8]) -> &std::ffi::OsStr {
        std::ffi::OsStr::from_bytes(p)
    }

    fn stat_of(m: &std::fs::Metadata) -> Stat {
        Stat {
            ctime: m.ctime() as u32,
            ctime_ns: m.ctime_nsec() as u32,
            mtime: m.mtime() as u32,
            mtime_ns: m.mtime_nsec() as u32,
            dev: m.dev() as u32,
            ino: m.ino() as u32,
            uid: m.uid(),
            gid: m.gid(),
            size: m.size() as u32,
        }
    }

    /// The index mode of a file: a link, or a regular file executable by its owner or not (`create_ce_mode`).
    fn mode_of(m: &std::fs::Metadata) -> Option<u32> {
        let t = m.file_type();
        if t.is_symlink() {
            Some(0o120000)
        } else if t.is_file() {
            Some(if m.mode() & 0o100 != 0 { 0o100755 } else { 0o100644 })
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn take(
        repo: &Repo,
        odb: &Odb,
        dir: &Path,
        git_dir: &Path,
        index: &Path,
        exclude: &[String],
        caches: &[String],
        rules: &crate::paths::PathRules,
        refused: &mut Option<crate::error::Error>,
    ) -> Result<String, Bail> {
        if repo.odb.is_none() {
            return Err("no object writer (SHA-256 or an object-directory override)");
        }
        let config = repo.git.config_cached().ok_or("no config read")?;
        let get =
            |k: &str| config.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.to_ascii_lowercase());
        let env = |k: &str| repo.git.env_value(k);
        const ENV: [&str; 7] = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_COMMON_DIR",
            "GIT_INDEX_VERSION",
            "GIT_ATTR_SOURCE",
        ];
        if ENV.iter().any(|k| env(k).is_some()) {
            return Err("a git environment override");
        }
        if std::env::vars_os().any(|(k, _)| k.as_bytes().starts_with(b"GIT_TEST_"))
            || repo.git.envs().iter().any(|(k, _)| k.starts_with("GIT_TEST_"))
        {
            return Err("GIT_TEST_ variables");
        }
        let falsy = |k: &str| get(k).is_none_or(|v| matches!(v.as_str(), "false" | "no" | "off" | "0"));
        let truthy = |k: &str| get(k).is_none_or(|v| matches!(v.as_str(), "true" | "yes" | "on" | "1"));
        for k in [
            "core.autocrlf",
            "core.sparsecheckout",
            "core.splitindex",
            "core.ignorestat",
            "feature.manyfiles",
            "core.bare",
        ] {
            if !falsy(k) {
                return Err("a config that changes what git add stores");
            }
        }
        for k in ["core.filemode", "core.symlinks"] {
            if !truthy(k) {
                return Err("core.fileMode or core.symlinks is false");
            }
        }
        if get("index.version").is_some_and(|v| v != "2" && v != "3")
            || get("core.worktree").is_some()
            || get("attr.tree").is_some()
        {
            return Err("index.version, core.worktree or attr.tree");
        }
        let precompose = !falsy("core.precomposeunicode");
        let icase = !falsy("core.ignorecase");
        if git_dir.join("info/sparse-checkout").exists() {
            return Err("sparse checkout");
        }
        if git_dir != repo.git_dir && git_dir.join("config.worktree").exists() {
            return Err("another worktree's own config");
        }
        // attributes that convert what is stored: the repository's, the user's, the system's
        let home = env("HOME").filter(|h| !h.is_empty());
        let xdg = |name: &str| -> Option<PathBuf> {
            match env("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
                Some(x) => Some(Path::new(&x).join("git").join(name)),
                None => home.as_ref().map(|h| Path::new(h).join(".config/git").join(name)),
            }
        };
        let configured = |k: &str| -> Result<Option<PathBuf>, Bail> {
            let Some((_, v)) = config.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(k)) else { return Ok(None) };
            expand_path(v, home.as_deref(), dir).map(Some).ok_or("a config path spruce cannot expand")
        };
        let paths = crate::config::git_paths(&repo.git);
        let mut attr_files: Vec<PathBuf> = vec![repo.common_dir.join("info/attributes")];
        attr_files.extend(configured("core.attributesfile")?);
        attr_files.extend(xdg("attributes"));
        attr_files.extend(paths.attr_system);
        for f in attr_files {
            if read_optional(&f)?.is_some_and(|t| attributes_may_convert(&t)) {
                return Err("attributes that convert files");
            }
        }
        // ignore files below the worktree's own, the lowest first
        let mut globals = vec![];
        let excludes_file = match configured("core.excludesfile")? {
            Some(p) => Some(p),
            None => xdg("ignore"),
        };
        if let Some(f) = excludes_file
            && let Some(t) = read_optional(&f)?
        {
            globals.push(ignore_list(&t, f, None, icase)?);
        }
        let exclude_file = repo.common_dir.join("info/exclude");
        if let Some(t) = read_optional(&exclude_file)? {
            globals.push(ignore_list(&t, exclude_file, None, icase)?);
        }
        // the step's own excludes: plain paths only (a glob is left to git's pathspec matching)
        let mut user = vec![];
        for p in exclude {
            let p = p.trim_start_matches("./");
            let lit = p.trim_end_matches('/');
            let plain = !lit.is_empty()
                && !p.contains(['*', '?', '[', '\\'])
                && lit.split('/').all(|c| !c.is_empty() && c != "." && c != "..");
            if !plain {
                return Err("an exclude this reader does not match like git");
            }
            let first = lit.chars().next().expect("not empty");
            let rest = &lit[first.len_utf8()..];
            let bracketed = if matches!(first, '!' | '^' | ']') || !first.is_ascii() {
                format!("\\{first}{rest}")
            } else {
                format!("[{first}]{rest}")
            };
            user.push((lit.as_bytes().to_vec(), bracketed.into_bytes()));
        }

        let started = std::time::SystemTime::now();
        let now = started.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let (old, old_mtime) = match std::fs::File::open(index) {
            Ok(mut f) => {
                use std::io::Read;
                let m = f.metadata().map_err(|_| "index unreadable")?;
                let mtime = (m.mtime() as u32, m.mtime_nsec() as u32);
                let mut data = vec![];
                f.read_to_end(&mut data).map_err(|_| "index unreadable")?;
                (parse(&data, false)?, Some(mtime))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (Index { entries: vec![], tree: CacheTree::new() }, None)
            }
            Err(_) => return Err("index unreadable"),
        };
        let mut w = Walk {
            root: dir,
            old: &old.entries,
            out: Vec::with_capacity(old.entries.len() + 16),
            frames: vec![],
            globals: &globals,
            user,
            caches: caches.iter().map(|c| c.as_bytes().to_vec()).collect(),
            rules,
            // with no index file every entry is new anyway
            idx_mtime: old_mtime.unwrap_or((0, 0)),
            odb,
            precompose,
            icase,
            read_any: false,
            listed: HashMap::new(),
            stats: vec![],
            safe: repo.guard.as_deref().map(|g| g.batch()),
        };
        // what the walk will ask of the file system for the tracked files, asked ahead on several threads
        // every folder once: the entries are sorted, so a folder's entries follow each other
        let mut dirs: Vec<Vec<u8>> = vec![vec![]];
        let mut prev: &[u8] = b"";
        for e in &old.entries {
            let common = prev.iter().zip(&e.path).take_while(|(a, b)| a == b).count();
            for (i, &c) in e.path.iter().enumerate().skip(common) {
                if c == b'/' {
                    dirs.push(e.path[..=i].to_vec());
                }
            }
            prev = &e.path;
        }
        // one round of threads for both: the folders, then the files
        enum Ask<'e> {
            List(&'e [u8]),
            Stat(&'e [u8]),
        }
        enum Got {
            Listed(Listing),
            Stat(std::io::Result<std::fs::Metadata>),
        }
        let asks: Vec<Ask> =
            dirs.iter().map(|d| Ask::List(d)).chain(old.entries.iter().map(|e| Ask::Stat(&e.path))).collect();
        let got = par_map(&asks, 256, |a| match a {
            Ask::List(d) => Got::Listed(list(&dir.join(os(d)))),
            Ask::Stat(p) => Got::Stat(std::fs::symlink_metadata(dir.join(os(p)))),
        });
        let mut got = got.into_iter();
        for d in dirs {
            if let Some(Got::Listed(l)) = got.next() {
                w.listed.insert(d, l);
            }
        }
        w.stats = got.map(|g| if let Got::Stat(m) = g { Some(m) } else { None }).collect();
        let mut rel = vec![];
        w.walk(&mut rel, 0, old.entries.len(), false)?;
        let read_any = w.read_any;
        let batch = w.safe.take();
        let mut entries = w.out;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        if entries.windows(2).any(|p| p[0].path == p[1].path) {
            return Err("a path twice");
        }
        // an excluded entry kept where the worktree now has a file in its place (or below it): git replaces one
        // with the other, left to it
        if entries.iter().any(|e| e.seen == Seen::Kept) {
            let files: HashSet<&[u8]> = entries.iter().map(|e| e.path.as_slice()).collect();
            let clash = entries
                .iter()
                .any(|e| e.path.iter().enumerate().any(|(i, &b)| b == b'/' && files.contains(&e.path[..i])));
            if clash {
                return Err("a file and a folder of one name");
            }
        }
        if let Some(mut batch) = batch {
            // the files read now are checked already; the others by the objects the index names
            let kept = entries.iter().filter(|e| e.seen != Seen::Read).map(|e| (e.path.clone(), hex(&e.oid)));
            let done =
                crate::safe::history::placed(&repo.git, odb, kept, &mut batch).and_then(|_| batch.done("snapshot"));
            if let Err(e) = done {
                *refused = Some(e);
                return Err("refused by safe mode");
            }
        }
        // folders whose entries changed (path, mode or id): their trees are built again
        let mut dirty: HashSet<Vec<u8>> = HashSet::new();
        let mut mark = |path: &[u8]| {
            dirty.insert(vec![]);
            for (i, &b) in path.iter().enumerate() {
                if b == b'/' {
                    dirty.insert(path[..i].to_vec());
                }
            }
        };
        let (mut i, mut j) = (0, 0);
        let (a, b) = (&old.entries, &entries);
        while i < a.len() || j < b.len() {
            match (a.get(i), b.get(j)) {
                (Some(x), Some(y)) if x.path == y.path => {
                    if x.mode != y.mode || x.oid != y.oid {
                        mark(&y.path);
                    }
                    i += 1;
                    j += 1;
                }
                (Some(x), Some(y)) if x.path < y.path => {
                    mark(&x.path);
                    i += 1;
                }
                (Some(x), None) => {
                    mark(&x.path);
                    i += 1;
                }
                (_, Some(y)) => {
                    mark(&y.path);
                    j += 1;
                }
                (None, None) => break,
            }
        }
        let changed_set = !dirty.is_empty();
        let mut b = Build { entries: &entries, dirty: &dirty, cache: &old.tree, odb, rebuilt: false };
        let root = b.build(0, entries.len(), 0, b"")?;
        let rebuilt = b.rebuilt;
        let tree: String = root.oid.iter().map(|x| format!("{x:02x}")).collect();
        // the index is written when anything in it changes: entries, stat data, a tree built again (an index with
        // racy entries read again is written too, so that the next step need not read them once more)
        if old_mtime.is_none() || changed_set || read_any || rebuilt {
            let data = serialize(&entries, &root, now, old_mtime);
            write_index(repo, odb, index, &data).map_err(|_| "cannot write the index")?;
        }
        Ok(tree)
    }

    /// A file that may be missing (`Ok(None)`); unreadable for another reason: left to git.
    fn read_optional(p: &Path) -> Result<Option<Vec<u8>>, Bail> {
        match std::fs::read(p) {
            Ok(t) => Ok(Some(t)),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(None),
            Err(_) if p.is_dir() => Ok(None),
            Err(_) => Err("an ignore or attributes file spruce cannot read"),
        }
    }

    /// The patterns of one ignore file, parsed by gix-ignore.
    type IgnoreList = gix_glob::search::pattern::List<gix_ignore::search::Ignore>;

    /// The patterns of the ignore file `file` with the contents `text`. `root`: the worktree, for a `.gitignore`
    /// (its rules apply below its own folder); `None` for the files that apply to the whole worktree. A `$x` line
    /// is the file `$x` (no precious files, as in git). `icase`: `core.ignorecase`, matched with `Case::Fold`.
    fn ignore_list(text: &[u8], file: PathBuf, root: Option<&Path>, icase: bool) -> Result<IgnoreList, Bail> {
        if gix_ignore_differs(text) {
            return Err("an ignore file gix-ignore reads differently from git");
        }
        if icase && gix_fold_differs(text) {
            return Err("an ignore pattern gix-glob folds otherwise than git");
        }
        gix_glob::search::pattern::List::from_bytes(
            text,
            file,
            root,
            gix_ignore::search::Ignore { support_precious: false },
        )
        .map_err(|_| "an ignore file gix-ignore cannot place")
    }

    /// The ignore files whose patterns gix-ignore 0.24 reads otherwise than git (`dir.c`), found by
    /// `gitignore_lines_gix_ignore_reads_otherwise_go_to_git`; these go to git rather than being parsed here:
    /// - after git's UTF-8 BOM, a byte order mark of another encoding (gix-ignore drops it too, git keeps it);
    /// - a NUL byte (git ends the line there);
    /// - a `\r` as the last byte, with no `\n` after it (git drops it);
    /// - a line of whitespace other than spaces alone, as `\t` or `!\t` (gix-ignore drops the line, git keeps it).
    fn gix_ignore_differs(text: &[u8]) -> bool {
        const BOMS: [&[u8]; 9] = [
            &[0, 0, 0xfe, 0xff],
            &[0x0e, 0xfe, 0xff],
            &[0x2b, 0x2f, 0x76],
            &[0x84, 0x31, 0x95, 0x33],
            &[0xdd, 0x73, 0x66, 0x73],
            &[0xf7, 0x64, 0x4c],
            &[0xfb, 0xee, 0x28],
            &[0xfe, 0xff],
            &[0xff, 0xfe],
        ];
        let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
        if BOMS.iter().any(|b| text.starts_with(b)) || text.contains(&0) || text.ends_with(b"\r") {
            return true;
        }
        text.split(|&b| b == b'\n').any(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let line = line.strip_prefix(b"!").unwrap_or(line);
            line.iter().all(u8::is_ascii_whitespace) && line.iter().any(|&b| b != b' ')
        })
    }

    /// A config path as git expands it: `~/` is the home folder, a relative path is relative to the worktree.
    fn expand_path(v: &str, home: Option<&str>, dir: &Path) -> Option<PathBuf> {
        if let Some(rest) = v.strip_prefix("~/") {
            return Some(Path::new(home?).join(rest));
        }
        if v == "~" {
            return Some(PathBuf::from(home?));
        }
        if v.starts_with('~') || v.starts_with("%(") {
            return None;
        }
        Some(dir.join(v))
    }

    /// Write the index whole: a temporary file renamed over it. `odb`: where what it names is.
    fn write_index(repo: &Repo, odb: &Odb, index: &Path, data: &[u8]) -> crate::error::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let name = index.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp =
            index.with_file_name(format!("{name}.{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&tmp, data)?;
        // the index is kept for the next step: what it names must be in the store by then
        if let Some(g) = &repo.guard {
            return g.with_objects(&odb.target(), tmp, index.to_path_buf());
        }
        Ok(std::fs::rename(&tmp, index).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?)
    }

    /// A child of a folder in the old index: (key: the name, `/` after a folder; the name; its entries `lo..hi`;
    /// a folder).
    type OldChild = (Vec<u8>, Vec<u8>, usize, usize, bool);

    struct Walk<'a> {
        root: &'a Path,
        old: &'a [Entry],
        out: Vec<Entry>,
        /// `.gitignore` of each folder from the root down to the one walked.
        frames: Vec<IgnoreList>,
        /// `core.excludesFile`, then `info/exclude`.
        globals: &'a [IgnoreList],
        /// The step's excludes: (the path, the bracketed form `exclude_specs` passes to git).
        user: Vec<(Vec<u8>, Vec<u8>)>,
        caches: Vec<Vec<u8>>,
        /// The path rules for snapshots: a path not in the old index that they leave out is not looked at.
        rules: &'a crate::paths::PathRules,
        /// The old index file's mtime: (seconds, nanoseconds).
        idx_mtime: (u32, u32),
        odb: &'a Odb,
        precompose: bool,
        /// `core.ignorecase`: patterns match in either case; a name met in two cases goes to git.
        icase: bool,
        /// A file was read (its entry changed, or at least its stat data).
        read_any: bool,
        /// Folders of the old index listed ahead (in parallel), by path (`a/b/`).
        listed: HashMap<Vec<u8>, Listing>,
        /// Safe mode: everything looked at so far.
        safe: Option<crate::safe::Batch<'a>>,
        /// The old index's files stat-ed ahead (in parallel), by entry.
        stats: Vec<Option<std::io::Result<std::fs::Metadata>>>,
    }

    /// A folder's names and their kinds, or why it could not be listed.
    type Listing = Result<Vec<(Vec<u8>, Kind)>, std::io::ErrorKind>;

    fn list(abs: &Path) -> Listing {
        let mut out = vec![];
        for d in std::fs::read_dir(abs).map_err(|e| e.kind())? {
            let d = d.map_err(|e| e.kind())?;
            let t = d.file_type().map_err(|e| e.kind())?;
            let kind = if t.is_dir() {
                Kind::Dir
            } else if t.is_symlink() {
                Kind::Link
            } else if t.is_file() {
                Kind::File
            } else {
                Kind::Other
            };
            out.push((d.file_name().into_vec(), kind));
        }
        Ok(out)
    }

    /// `f` over `items` on a few threads (as git's preload of the index): stat calls and folder listings are
    /// most of a snapshot, and the file system serves them in parallel.
    /// Fewer than `min` items: on this thread (a thread costs ~20 µs to start).
    fn par_map<T: Sync, R: Send>(items: &[T], min: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
        // asked once: on Linux the answer reads the cgroup files, which costs more than the listing itself
        static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let threads =
            *THREADS.get_or_init(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(4));
        if threads < 2 || items.len() < min {
            return items.iter().map(&f).collect();
        }
        // small batches taken in turn from a shared counter, this thread working too: a thread the system leaves
        // waiting holds up one batch, not a fixed share of the work
        const BATCH: usize = 16;
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut done = vec![];
            loop {
                let start = next.fetch_add(BATCH, std::sync::atomic::Ordering::Relaxed);
                if start >= items.len() {
                    return done;
                }
                for (i, x) in items.iter().enumerate().skip(start).take(BATCH) {
                    done.push((i, f(x)));
                }
            }
        };
        let parts: Vec<Vec<(usize, R)>> = std::thread::scope(|s| {
            let handles: Vec<_> = (1..threads).map(|_| s.spawn(work)).collect();
            let mut parts = vec![work()];
            parts.extend(handles.into_iter().map(|h| h.join().unwrap_or_default()));
            parts
        });
        let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
        for (i, r) in parts.into_iter().flatten() {
            out[i] = Some(r);
        }
        out.into_iter().map(|r| r.expect("every item mapped")).collect()
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Kind {
        Dir,
        File,
        Link,
        Other,
    }

    /// `path` is `p` or below it.
    fn under(path: &[u8], p: &[u8]) -> bool {
        path.starts_with(p) && (path.len() == p.len() || path[p.len()] == b'/')
    }

    impl Walk<'_> {
        /// Left out by the step's excludes or the untracked `snapshot_ignore` folders (pathspec excludes).
        fn excluded(&self, path: &[u8]) -> bool {
            if self.user.iter().any(|(lit, br)| under(path, lit) || under(path, br)) {
                return true;
            }
            if self.caches.is_empty() {
                return false;
            }
            // a folder on the way (not the last part) named as one of them, or the literal `**/<name>/**`
            let folders = match path.iter().rposition(|&b| b == b'/') {
                Some(i) => &path[..i],
                None => return false,
            };
            folders.split(|&b| b == b'/').any(|c| self.caches.iter().any(|n| n == c))
                || (path.starts_with(b"**/")
                    && self.caches.iter().any(|n| under(path, &[b"**/", n.as_slice(), b"/**"].concat())))
        }

        /// Everything below the folder `dir` is excluded.
        fn pruned(&self, dir: &[u8]) -> bool {
            self.user.iter().any(|(lit, br)| under(dir, lit) || under(dir, br))
                || dir.split(|&b| b == b'/').any(|c| self.caches.iter().any(|n| n == c))
        }

        /// Ignored by `.gitignore`, `info/exclude` or `core.excludesFile`.
        fn ignored(&self, path: &[u8], is_dir: bool) -> bool {
            let base = path.iter().rposition(|&b| b == b'/').map(|i| i + 1);
            let case = if self.icase { gix_glob::pattern::Case::Fold } else { gix_glob::pattern::Case::Sensitive };
            for l in self.frames.iter().rev().chain(self.globals.iter().rev()) {
                let hit = gix_ignore::search::pattern_matching_relative_path(l, path.into(), base, Some(is_dir), case);
                if let Some(m) = hit {
                    return !m.pattern.is_negative();
                }
            }
            false
        }

        /// A blob for the file at `path` (relative to the root), and its entry.
        fn read(&mut self, path: &[u8], meta: &std::fs::Metadata) -> Result<Entry, Bail> {
            let mode = mode_of(meta).ok_or("not a file")?;
            let abs = self.root.join(os(path));
            if let Some(b) = &mut self.safe
                && b.too_big(path, meta.len())
            {
                b.file_name(path, None);
                return Ok(Entry { path: path.to_vec(), st: stat_of(meta), mode, oid: EMPTY_BLOB, seen: Seen::Read });
            }
            let data = if mode == 0o120000 {
                std::fs::read_link(&abs).map_err(|_| "cannot read a link")?.into_os_string().into_vec()
            } else {
                std::fs::read(&abs).map_err(|_| "cannot read a file")?
            };
            let clean = self.safe.as_mut().is_none_or(|b| {
                let before = b.found_so_far();
                b.file(path, &data);
                b.found_so_far() == before
            });
            // refused in the end: the id does not matter, and the rest is looked at as well
            let id = if clean { self.odb.blob(&data).map_err(|_| "cannot write a blob")? } else { hex(&EMPTY_BLOB) };
            self.read_any = true;
            crate::journal::count_snapshot_read(data.len() as u64);
            Ok(Entry { path: path.to_vec(), st: stat_of(meta), mode, oid: hex20(&id)?, seen: Seen::Read })
        }

        /// An entry of the old index for a file still there: unchanged by its stat data, else read again.
        fn check(&mut self, i: usize) -> Result<Option<Entry>, Bail> {
            let e = &self.old[i];
            let got = match self.stats.get_mut(i).and_then(Option::take) {
                Some(r) => r,
                None => std::fs::symlink_metadata(self.root.join(os(&e.path))),
            };
            let meta = match got {
                Ok(m) => m,
                Err(err) if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
                    return Ok(None);
                }
                Err(_) => return Err("cannot stat a file"),
            };
            let mode = mode_of(&meta).ok_or("a tracked path is no longer a file")?;
            let st = stat_of(&meta);
            let smudged = e.st.size == 0 && e.oid != EMPTY_BLOB;
            if !smudged && e.mode == mode && e.st.same(&st) && older_than_index(&e.st, self.idx_mtime) {
                return Ok(Some(Entry { seen: Seen::Clean, ..e.clone() }));
            }
            let old = self.old;
            self.read(&old[i].path, &meta).map(Some)
        }

        fn walk(&mut self, rel: &mut Vec<u8>, lo: usize, hi: usize, ignored: bool) -> Result<(), Bail> {
            let abs = self.root.join(os(rel));
            let listing = match self.listed.remove(rel.as_slice()) {
                Some(l) => l,
                None => list(&abs),
            };
            let listing = match listing {
                Ok(l) => l,
                Err(e)
                    if !rel.is_empty()
                        && matches!(e, std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) =>
                {
                    vec![]
                }
                Err(_) => return Err("cannot list a folder"),
            };
            // (key: the name, `/` after a folder; the name; kind)
            let mut disk: Vec<(Vec<u8>, Kind)> = vec![];
            for (name, kind) in listing {
                if name == b".git" {
                    if rel.is_empty() {
                        continue;
                    }
                    return Err("a nested repository or submodule");
                }
                if self.precompose && !name.is_ascii() {
                    return Err("a non-ASCII name with core.precomposeunicode");
                }
                if suspicious_name(&name) {
                    return Err("a name git refuses");
                }
                if self.icase {
                    if !name.is_ascii() {
                        return Err("a non-ASCII name with core.ignorecase");
                    }
                    // git opens `.gitignore` by that name, which such a file system also finds in another case
                    let special: [&[u8]; 3] = [b".gitignore", b".gitattributes", b".gitmodules"];
                    if special.iter().any(|s| name.eq_ignore_ascii_case(s) && name != *s) {
                        return Err("a .gitignore, .gitattributes or .gitmodules named in another case");
                    }
                }
                match name.as_slice() {
                    b".gitattributes" => {
                        if kind == Kind::Link {
                            return Err("a linked .gitattributes");
                        }
                        if kind == Kind::File {
                            let t = std::fs::read(abs.join(os(&name))).map_err(|_| "cannot read .gitattributes")?;
                            if attributes_may_convert(&t) {
                                return Err("attributes that convert files");
                            }
                        }
                    }
                    b".gitignore" | b".gitmodules" if kind == Kind::Link => {
                        return Err("a linked .gitignore or .gitmodules");
                    }
                    _ => {}
                }
                disk.push((name, kind));
            }
            let mut pushed = false;
            if !ignored {
                let gi = disk.iter().any(|(n, k)| n == b".gitignore" && *k == Kind::File);
                if gi {
                    let file = abs.join(".gitignore");
                    let t = std::fs::read(&file).map_err(|_| "cannot read .gitignore")?;
                    let list = ignore_list(&t, file, Some(self.root), self.icase)?;
                    if !list.patterns.is_empty() {
                        self.frames.push(list);
                        pushed = true;
                    }
                }
            }
            let key = |name: &[u8], dir: bool| -> Vec<u8> {
                let mut k = name.to_vec();
                if dir {
                    k.push(b'/');
                }
                k
            };
            let mut disk: Vec<(Vec<u8>, Vec<u8>, Kind)> =
                disk.into_iter().map(|(n, k)| (key(&n, k == Kind::Dir), n, k)).collect();
            disk.sort_by(|a, b| a.0.cmp(&b.0));
            // the old index's children here: (key, name, the entry itself or the range of a folder)
            let mut olds: Vec<OldChild> = vec![];
            let mut i = lo;
            while i < hi {
                let rest = &self.old[i].path[rel.len()..];
                match rest.iter().position(|&b| b == b'/') {
                    None => {
                        olds.push((rest.to_vec(), rest.to_vec(), i, i + 1, false));
                        i += 1;
                    }
                    Some(k) => {
                        let name = rest[..k].to_vec();
                        let prefix_len = rel.len() + k + 1;
                        let mut j = i + 1;
                        while j < hi && {
                            let p = &self.old[j].path;
                            p.len() > prefix_len && p[..prefix_len] == self.old[i].path[..prefix_len]
                        } {
                            j += 1;
                        }
                        olds.push((key(&name, true), name, i, j, true));
                        i = j;
                    }
                }
            }
            olds.sort_by(|a, b| a.0.cmp(&b.0));
            if self.icase {
                // git finds an entry by its name in any case (`index_file_exists` with `ignore_case`, the folder
                // of a new file adjusted to the index's): a name here in two cases, on disk or in the index, is
                // left to it
                let mut seen: HashMap<Vec<u8>, &[u8]> = HashMap::new();
                for n in disk.iter().map(|d| d.1.as_slice()).chain(olds.iter().map(|o| o.1.as_slice())) {
                    if let Some(prev) = seen.insert(n.to_ascii_lowercase(), n)
                        && prev != n
                    {
                        return Err("a name in two cases with core.ignorecase");
                    }
                }
            }
            let (mut a, mut b) = (0, 0);
            while a < disk.len() || b < olds.len() {
                let take_disk = match (disk.get(a), olds.get(b)) {
                    (Some(d), Some(o)) => d.0 <= o.0,
                    (Some(_), None) => true,
                    _ => false,
                };
                let both = take_disk && olds.get(b).is_some_and(|o| o.0 == disk[a].0);
                let (name, kind) =
                    if take_disk { (disk[a].1.clone(), Some(disk[a].2)) } else { (olds[b].1.clone(), None) };
                let old = if both || !take_disk { Some((olds[b].2, olds[b].3, olds[b].4)) } else { None };
                if take_disk {
                    a += 1;
                }
                if old.is_some() {
                    b += 1;
                }
                let len = rel.len();
                rel.extend_from_slice(&name);
                let res = self.child(rel, kind, old, ignored);
                rel.truncate(len);
                res?;
            }
            if pushed {
                self.frames.pop();
            }
            Ok(())
        }

        /// One child of a folder: on disk as `kind` (`None`: not there as this kind), in the old index as `old`
        /// (an entry, or the range of a folder's entries).
        fn child(
            &mut self,
            path: &mut Vec<u8>,
            kind: Option<Kind>,
            old: Option<(usize, usize, bool)>,
            ignored: bool,
        ) -> Result<(), Bail> {
            let old_entries = old.map(|(i, j, _)| i..j).unwrap_or(0..0);
            match (kind, old) {
                (Some(Kind::Dir), _) => {
                    if self.pruned(path) {
                        self.keep(old_entries);
                        return Ok(());
                    }
                    // a folder with entries in the old index is never one the rules leave out (they changed
                    // the index's name, and a rule that matches a tracked path is not used)
                    if old_entries.is_empty() && self.rules.leaves_out(path, true) {
                        return Ok(());
                    }
                    let child_ignored = ignored || self.ignored(path, true);
                    if child_ignored && old_entries.is_empty() {
                        return Ok(());
                    }
                    path.push(b'/');
                    let res = self.walk(path, old_entries.start, old_entries.end, child_ignored);
                    path.pop();
                    res
                }
                (Some(Kind::File | Kind::Link), Some((i, _, false))) => {
                    if self.excluded(path) {
                        self.keep(i..i + 1);
                        return Ok(());
                    }
                    if let Some(new) = self.check(i)? {
                        self.out.push(new);
                    } else {
                        self.gone(i)?;
                    }
                    Ok(())
                }
                (Some(Kind::File | Kind::Link), _) => {
                    if ignored || self.excluded(path) || self.ignored(path, false) || self.rules.leaves_out(path, false)
                    {
                        return Ok(());
                    }
                    let abs = self.root.join(os(path));
                    let meta = match std::fs::symlink_metadata(&abs) {
                        Ok(m) => m,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                        Err(_) => return Err("cannot stat a file"),
                    };
                    let e = self.read(path, &meta)?;
                    self.out.push(e);
                    Ok(())
                }
                (Some(Kind::Other), Some(_)) => Err("a tracked path is now a special file"),
                (Some(Kind::Other), None) => Ok(()),
                (None, Some((i, j, _))) => {
                    for k in i..j {
                        if self.excluded(&self.old[k].path) {
                            self.keep(k..k + 1);
                        } else {
                            self.gone(k)?;
                        }
                    }
                    Ok(())
                }
                (None, None) => Ok(()),
            }
        }

        /// Old entries kept as they are (excluded paths keep the index's version).
        fn keep(&mut self, r: std::ops::Range<usize>) {
            self.out.extend(self.old[r].iter().map(|e| Entry { seen: Seen::Kept, ..e.clone() }));
        }

        /// A tracked file deleted: its entry goes. A deleted `.gitattributes` would still be read from the index
        /// by git: left to it.
        fn gone(&mut self, i: usize) -> Result<(), Bail> {
            let p = &self.old[i].path;
            if p.rsplit(|&b| b == b'/').next() == Some(b".gitattributes") {
                return Err("a deleted .gitattributes");
            }
            Ok(())
        }
    }

    struct Build<'a> {
        entries: &'a [Entry],
        dirty: &'a HashSet<Vec<u8>>,
        cache: &'a CacheTree,
        odb: &'a Odb,
        /// A tree was written (not taken from the cache-tree).
        rebuilt: bool,
    }

    impl Build<'_> {
        /// The tree of the folder `dir` (`entries[lo..hi]`, all below it; `skip` bytes of their paths name it).
        fn build(&mut self, lo: usize, hi: usize, skip: usize, dir: &[u8]) -> Result<Node, Bail> {
            let mut data = vec![];
            let mut children = vec![];
            let mut i = lo;
            while i < hi {
                let rest = &self.entries[i].path[skip..];
                match rest.iter().position(|&b| b == b'/') {
                    None => {
                        let e = &self.entries[i];
                        let mode: &[u8] = match e.mode {
                            0o100755 => b"100755",
                            0o120000 => b"120000",
                            _ => b"100644",
                        };
                        data.extend_from_slice(mode);
                        data.push(b' ');
                        data.extend_from_slice(rest);
                        data.push(0);
                        data.extend_from_slice(&e.oid);
                        i += 1;
                    }
                    Some(k) => {
                        let name = rest[..k].to_vec();
                        let end = skip + k + 1;
                        let mut j = i + 1;
                        while j < hi
                            && self.entries[j].path.len() > end
                            && self.entries[j].path[..end] == self.entries[i].path[..end]
                        {
                            j += 1;
                        }
                        let sub = self.entries[i].path[..skip + k].to_vec();
                        let mut node = self.build(i, j, end, &sub)?;
                        data.extend_from_slice(b"40000 ");
                        data.extend_from_slice(&name);
                        data.push(0);
                        data.extend_from_slice(&node.oid);
                        node.name = name;
                        children.push(node);
                        i = j;
                    }
                }
            }
            let count = hi - lo;
            let cached = if self.dirty.contains(dir) {
                None
            } else {
                self.cache
                    .get(dir)
                    .filter(|(n, _)| *n == count as i64)
                    .and_then(|(_, id)| *id)
                    .filter(|id| tree_exists(self.odb, id))
            };
            let oid = match cached {
                Some(id) => id,
                None => {
                    self.rebuilt = true;
                    hex20(&self.odb.write("tree", &data).map_err(|_| "cannot write a tree")?)?
                }
            };
            Ok(Node { name: vec![], count, oid, children })
        }
    }

    fn hex20(id: &str) -> Result<[u8; 20], Bail> {
        let mut out = [0u8; 20];
        if id.len() != 40 {
            return Err("not a SHA-1 id");
        }
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&id[2 * i..2 * i + 2], 16).map_err(|_| "not a SHA-1 id")?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_gix_folds_otherwise_than_git_are_seen() {
        // git: `[A]x` and `\\Ax` match nothing, `x[#-a]` takes `xB`, `[z-a]` nothing; gix-glob folds them
        for t in ["[A]x", "\\Ax", "x[#-a]", "[A-C]x", "[Z-y]", "[z-a]", "[[:UPPER:]]", "[a\\B]", "[Ab"] {
            assert!(gix_fold_differs(t.as_bytes()), "{t}");
        }
        for t in
            ["*.LOG", "[Dd]ebug/", "[bB]in", "[a-z]x", "[0-9]", "[[:upper:]]", "\\#x", "[!a]", "[]a]", "Foo/**/Bar"]
        {
            assert!(!gix_fold_differs(t.as_bytes()), "{t}");
        }
        assert!(gix_fold_differs(b"ok\n# c\n[Q]1\n"));
    }

    #[test]
    fn racy_compare_uses_nanoseconds_when_both_have_them() {
        let st = |s, ns| Stat { mtime: s, mtime_ns: ns, ..Stat::default() };
        // smaller by nanoseconds within the same second: clean
        assert!(older_than_index(&st(100, 10), (100, 20)));
        // an earlier second: clean, whatever the nanoseconds
        assert!(older_than_index(&st(99, 999_999_999), (100, 1)));
        assert!(older_than_index(&st(99, 0), (100, 0)));
        // equal: racy
        assert!(!older_than_index(&st(100, 20), (100, 20)));
        // newer: racy
        assert!(!older_than_index(&st(100, 30), (100, 20)));
        assert!(!older_than_index(&st(101, 1), (100, 20)));
        // no nanoseconds on one side, the same second: racy
        assert!(!older_than_index(&st(100, 0), (100, 20)));
        assert!(!older_than_index(&st(100, 10), (100, 0)));
        assert!(!older_than_index(&st(100, 0), (100, 0)));
    }

    #[test]
    fn names_git_refuses_are_seen() {
        for n in [".git", ".GIT", ".git.", ".git  ", "git~1", ".git::$INDEX_ALLOCATION"] {
            assert!(suspicious_name(n.as_bytes()), "{n}");
        }
        for n in [".github", ".gitignore", ".gitattributes", ".gitlab-ci.yml", "git", "x.git"] {
            assert!(!suspicious_name(n.as_bytes()), "{n}");
        }
    }
}
