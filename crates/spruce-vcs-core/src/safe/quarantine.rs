//! Objects only git can compute (what it stages, merge results) are written to a temporary object directory first: git
//! runs with `GIT_OBJECT_DIRECTORY` there and the repository's own objects as its alternate, so nothing reaches the
//! store, no ref can name what is in it, and the folder is gone when the work ends. What is needed is checked there and
//! the checked bytes are then written to the store.

use super::hold::Place;
use super::{cannot, history};
use crate::error::{Error, GENERAL, Result};
use crate::git::Git;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Output;

/// The scratch folder of safe mode in the git directory (never in the object store).
pub(super) fn scratch_dir(git: &Git) -> Result<PathBuf> {
    let dir = PathBuf::from(git.run(&["rev-parse", "--absolute-git-dir"])?).join("spruce");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub(crate) struct Quarantine {
    place: Place,
    git: Git,
    real: Git,
    /// The index of the git it was made for.
    pub(super) index: PathBuf,
}

impl Quarantine {
    pub(crate) fn new(git: &Git) -> Result<Quarantine> {
        let args = ["--path-format=absolute", "--git-dir", "--git-path", "objects", "--git-path", "index"];
        let found = git.run(&[&["rev-parse"], &args[..]].concat())?;
        let [dir, objects, index] = found.lines().collect::<Vec<_>>()[..] else {
            return Err(cannot("write", "objects", "the path of the repository has a line break"));
        };
        let place = Place::new(&Path::new(dir).join("spruce"), objects.into())?;
        let real = git.vetted();
        let git = real.with_env("GIT_OBJECT_DIRECTORY", &place.dir.to_string_lossy());
        Ok(Quarantine { place, git, real, index: index.into() })
    }

    /// Git with this folder in front of the store: whatever it writes stays here.
    pub(crate) fn git(&self) -> &Git {
        &self.git
    }

    /// `git` for reading: it looks into the store first, where most objects are, then here.
    pub(super) fn reading(&self, git: &Git) -> Git {
        git.with_env("GIT_OBJECT_DIRECTORY", &self.place.objects.to_string_lossy()).seeing(&self.place.dir)
    }

    /// `f` with a git that sees only what is in quarantine, not the store: an object git would write and finds there
    /// gets a new time from it, and the store is to stay as it is.
    pub(super) fn alone<T>(&self, git: &Git, f: impl FnOnce(&Git) -> Result<T>) -> Result<T> {
        let (on, off) = (self.place.dir.join("info/alternates"), self.place.dir.join("info/off"));
        std::fs::rename(&on, &off)?;
        let git = git.with_env("GIT_ALTERNATE_OBJECT_DIRECTORIES", "").with_env("GIT_NO_LAZY_FETCH", "1");
        let done = f(&git);
        std::fs::rename(&off, &on)?;
        done
    }

    /// The folder this one is in: for other files of the operation.
    pub(super) fn scratch(&self) -> &Path {
        self.place.dir.parent().unwrap_or(&self.place.dir)
    }

    /// The objects written here.
    fn written(&self) -> Result<HashSet<String>> {
        let mut found = HashSet::new();
        for e in std::fs::read_dir(&self.place.dir)? {
            let e = e?;
            let fan = e.file_name().to_string_lossy().into_owned();
            if fan == "pack" && std::fs::read_dir(e.path())?.next().is_some() {
                return Err(cannot("write", "objects", "git packed them"));
            }
            if fan.len() == 2 && fan.bytes().all(|b| b.is_ascii_hexdigit()) {
                for o in std::fs::read_dir(e.path())? {
                    let name = o?.file_name().to_string_lossy().into_owned();
                    if name.bytes().all(|b| b.is_ascii_hexdigit()) {
                        found.insert(format!("{fan}{name}"));
                    }
                }
            }
        }
        Ok(found)
    }

    /// Write those of `ids` that are here to the store; the caller has checked them.
    pub(crate) fn import(&self, ids: impl IntoIterator<Item = String>) -> Result<()> {
        let here = self.written()?;
        for id in ids.into_iter().filter(|i| here.contains(i)).collect::<HashSet<_>>() {
            let odd = || cannot("write", &id, "the object cannot be read");
            let (kind, data) = crate::git::loose(&self.place.dir, &id).ok_or_else(odd)?;
            store(&self.real, &self.place.objects, &kind, &data, &id)?;
        }
        Ok(())
    }

    /// The tree `tree` and everything new below it.
    pub(crate) fn import_tree(&self, tree: &str) -> Result<()> {
        let below = self.git.run_bytes(&["ls-tree", "-r", "-t", "-z", tree], None)?;
        let ids = below.split(|&b| b == 0).filter_map(|l| {
            let head = l.split(|&b| b == b'\t').next()?;
            Some(String::from_utf8_lossy(head).split(' ').nth(2)?.to_string())
        });
        self.import(ids.chain([tree.to_string()]))
    }
}

/// Write checked bytes as an object to `objects`, where the objects of `git` go; it must get the id they were checked
/// under.
pub(super) fn store(git: &Git, objects: &Path, kind: &str, data: &[u8], id: &str) -> Result<()> {
    let odb = crate::git::Odb::of_project(objects.to_path_buf(), id.len() == 64);
    let got = match git.guard() {
        // a folder outside every store: nothing has to wait before it goes there
        Some(g) if git.scratch() => {
            g.object(kind, data)?;
            odb.write(kind, data)?
        }
        // checked once more there, and held back with the rest of the operation
        Some(g) => odb.with_guard(g.clone()).write(kind, data)?,
        None => odb.write(kind, data)?,
    };
    if got != id {
        return Err(Error::new(GENERAL, "git", format!("an object got the id {got}, not {id}")));
    }
    Ok(())
}

/// The object directory git writes to.
pub(super) fn objects_dir(git: &Git) -> Result<PathBuf> {
    Ok(PathBuf::from(git.run(&["rev-parse", "--path-format=absolute", "--git-path", "objects"])?))
}

/// `git merge-tree --write-tree ...` whose result is to be used: with safe mode on it is computed in quarantine, the
/// whole merged tree is checked, and only then its new objects are written.
pub(crate) fn merge_tree(git: &Git, args: &[&str], what: &str) -> Result<Output> {
    merged(git, args, what, true)
}

/// Whether [`merge_tree`] would refuse, with nothing kept. Nothing with safe mode off.
pub(crate) fn merge_check(git: &Git, args: &[&str], what: &str) -> Result<()> {
    if git.guard().is_some() {
        merged(git, args, what, false)?;
    }
    Ok(())
}

fn merged(git: &Git, args: &[&str], what: &str, keep: bool) -> Result<Output> {
    let Some(guard) = git.guard() else { return git.output(args, None) };
    let q = Quarantine::new(git)?;
    let out = q.git().output(args, None)?;
    if !matches!(out.status.code(), Some(0 | 1)) {
        return Ok(out); // git failed: there is no tree, and the caller says why
    }
    // `-z` or lines: the tree comes first
    let tree = out.stdout.split(|&b| b == b'\n' || b == 0).next().unwrap_or_default();
    let tree = String::from_utf8_lossy(tree).trim().to_string();
    let mut batch = guard.batch();
    history::tree(q.git(), &tree, &mut batch)?;
    batch.done(what)?;
    if keep {
        q.import_tree(&tree)?;
    }
    Ok(out)
}

/// `git merge-tree --write-tree ...` asked only what would conflict: with safe mode on nothing is kept.
pub(crate) fn merge_preview(git: &Git, args: &[&str]) -> Result<Output> {
    if git.guard().is_none() {
        return git.output(args, None);
    }
    Quarantine::new(git)?.git().output(args, None)
}
