//! A folder that costs much to make, made once for the tests of one process to copy: `mod template;`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// For a `static`. The folder is this process's own (nextest runs each test in a process, all at the same time, and
/// two runs may share a target folder), and goes away with the last test that holds it: a static is never dropped.
pub struct Template(Mutex<Weak<Folder>>);

pub struct Folder {
    _tmp: tempfile::TempDir,
    /// Its real name, as git writes it down.
    pub path: PathBuf,
}

impl Template {
    pub const fn new() -> Template {
        Template(Mutex::new(Weak::new()))
    }

    /// The folder, filled by `make` unless a running test holds it. Hold it to the end of the test, for the next ones.
    pub fn get(&self, make: impl FnOnce(&Path)) -> Arc<Folder> {
        // (a `make` that panicked left nothing behind: the next test tries again)
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(folder) = held.upgrade() {
            return folder;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap();
        make(&path);
        let folder = Arc::new(Folder { _tmp: tmp, path });
        *held = Arc::downgrade(&folder);
        folder
    }
}
