//! Objects only git can compute (what it stages, merge results) are written to a temporary object directory first: git
//! runs with `GIT_OBJECT_DIRECTORY` there and the repository's own objects as its alternate, so nothing reaches the
//! store, no ref can name what is in it, and the folder is gone when the work ends. What is needed is checked there and
//! the checked bytes are then written to the store.

use super::hold::{IndexLock, Place};
use super::{cannot, history};
use crate::error::{Error, GENERAL, Result};
use crate::git::Git;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Output;

/// The scratch folder of safe mode in the git directory (never in the object store).
pub(super) fn scratch_dir(git: &Git) -> Result<PathBuf> {
    Ok(PathBuf::from(git.run(&["rev-parse", "--absolute-git-dir"])?).join("spruce"))
}

pub(crate) struct Quarantine {
    place: Place,
    git: Git,
    real: Git,
    /// The index of the git it was made for.
    pub(super) index: PathBuf,
    /// Its git directory (that of the worktree).
    pub(super) git_dir: PathBuf,
    /// The ids are SHA-256.
    pub(super) sha256: bool,
    /// Objects of the store that are here too ([`Quarantine::lend`]).
    lent: RefCell<HashSet<String>>,
}

impl Quarantine {
    pub(crate) fn new(git: &Git) -> Result<Quarantine> {
        let q = Quarantine::to_look(git)?;
        IndexLock::clear_dead(&q.index);
        Ok(q)
    }

    /// One for work that only reads: nothing of the repository is changed, and it need not be writable.
    pub(crate) fn to_look(git: &Git) -> Result<Quarantine> {
        Quarantine::made(git, |dir, objects| Place::anywhere(&dir.join("spruce"), objects))
    }

    /// [`Quarantine::to_look`] outside the repository, where no folder is made for it.
    pub(crate) fn outside(git: &Git) -> Result<Quarantine> {
        Quarantine::made(git, |_, objects| Place::outside(objects))
    }

    fn made(git: &Git, place: impl FnOnce(&Path, PathBuf) -> Result<Place>) -> Result<Quarantine> {
        let args = ["--path-format=absolute", "--git-dir", "--git-path", "objects", "--git-path", "index"];
        let found = git.run(&[&["rev-parse", "--show-object-format"], &args[..]].concat())?;
        let [format, dir, objects, index] = found.lines().collect::<Vec<_>>()[..] else {
            return Err(cannot("write", "objects", "the path of the repository has a line break"));
        };
        let place = place(Path::new(dir), objects.into())?;
        let real = git.vetted();
        let git = real.with_env("GIT_OBJECT_DIRECTORY", &place.dir.to_string_lossy());
        let (index, git_dir, sha256) = (index.into(), dir.into(), format == "sha256");
        Ok(Quarantine { place, git, real, index, git_dir, sha256, lent: RefCell::default() })
    }

    /// Git with this folder in front of the store: whatever it writes stays here.
    pub(crate) fn git(&self) -> &Git {
        &self.git
    }

    /// `git` with this folder in front of the store, as [`Quarantine::git`] is.
    pub(super) fn within(&self, git: &Git) -> Git {
        git.with_env("GIT_OBJECT_DIRECTORY", &self.place.dir.to_string_lossy())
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

    /// The folder itself: for other files of the operation, which go away with it.
    pub(super) fn folder(&self) -> &Path {
        &self.place.dir
    }

    /// Put the content `data` of the blob `id` here, for [`Quarantine::alone`]. The store has it: it is not imported.
    pub(super) fn lend(&self, id: &str, data: &[u8]) -> Result<()> {
        if !self.place.dir.join(&id[..2]).join(&id[2..]).exists() {
            crate::git::Odb::of_project(self.place.dir.clone(), self.sha256).write("blob", data)?;
            self.lent.borrow_mut().insert(id.to_string());
        }
        Ok(())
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

    /// Write those of `ids` that are here to the store, in this order; the caller has checked them.
    pub(crate) fn import(&self, ids: impl IntoIterator<Item = String>) -> Result<()> {
        let (here, lent, mut done) = (self.written()?, self.lent.borrow(), HashSet::new());
        for id in ids {
            if !here.contains(&id) || lent.contains(&id) || !done.insert(id.clone()) {
                continue;
            }
            let (kind, data) = self.object(&id)?;
            store(&self.real, &self.place.objects, &kind, &data, &id)?;
        }
        Ok(())
    }

    fn object(&self, id: &str) -> Result<(String, Vec<u8>)> {
        crate::git::loose(&self.place.dir, id).ok_or_else(|| cannot("write", id, "the object cannot be read"))
    }

    /// The tree `tree` and everything new below it, each after what it holds.
    pub(crate) fn import_tree(&self, tree: &str) -> Result<()> {
        let here = self.written()?;
        let (mut todo, mut seen, mut order) = (vec![(tree.to_string(), false)], HashSet::new(), vec![]);
        while let Some((id, below)) = todo.pop() {
            // (a tree the store has is there with everything in it)
            if below || !here.contains(&id) || !seen.insert(id.clone()) {
                order.extend(below.then_some(id));
                continue;
            }
            let (_, data) = self.object(&id)?;
            let entries = entries(&data, id.len() / 2).ok_or_else(|| cannot("write", &id, "not a tree object"))?;
            todo.push((id, true));
            for (is_tree, id) in entries {
                if is_tree { todo.push((id, false)) } else { order.push(id) }
            }
        }
        self.import(order)
    }
}

/// (is a tree, id) of the entries of a raw tree object with ids of `len` bytes.
fn entries(mut data: &[u8], len: usize) -> Option<Vec<(bool, String)>> {
    let mut found = vec![];
    while !data.is_empty() {
        let nul = data.iter().position(|&b| b == 0)?;
        let id = data.get(nul + 1..nul + 1 + len)?;
        found.push((data.starts_with(b"40000 "), super::hex(id)));
        data = &data[nul + 1 + len..];
    }
    Some(found)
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
