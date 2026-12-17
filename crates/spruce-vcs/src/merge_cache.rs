//! Results of `spruce merge-driver code`, kept in `<common git dir>/spruce/merge-cache/` by what decides them: a
//! merge train merges the same three versions of a file several times (its gate, its checks, the Batch itself), and
//! each run of the driver would parse them all again.
//!
//! The key is a SHA-1 of the three versions, the path, both spruce config files (`.spruce/config.toml` and
//! `<common>/spruce/config.toml`, as they are), the `spruce` binary (its path, size and modification time) and the
//! `git` binary that runs the line merge (the same). A result is written once (a temporary file moved into place),
//! never changed, and read back only when its key matches; a result of `merge.structural = "mergiraf"` (an outside
//! tool) is not kept. At most [`KEEP`] entries stay: past that, the oldest go.

use spruce_vcs_merge::{How, Outcome};
use std::path::{Path, PathBuf};

/// Entries kept; past this many the oldest half goes.
const KEEP: usize = 256;
/// Results larger than this are not kept.
const MAX_TEXT: usize = 4 << 20;

pub struct Cache {
    file: PathBuf,
}

/// Size and modification time of a file, as part of a key.
fn stamp(p: &Path) -> Option<String> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}:{}:{}", p.display(), m.len(), t.as_nanos()))
}

impl Cache {
    /// The entry of these inputs in the repository whose worktree root is `top`; `None` when a part of the key
    /// cannot be read (no binary path, no git found from `GIT_EXEC_PATH`).
    pub fn new(top: &Path, common: &Path, path: &str, inputs: [&[u8]; 3]) -> Option<Cache> {
        let exe = stamp(&std::env::current_exe().ok()?)?;
        let git_dir = std::env::var_os("GIT_EXEC_PATH").filter(|d| !d.is_empty())?;
        let git = stamp(&Path::new(&git_dir).join("git"))?;
        let mut h = sha1_smol::Sha1::new();
        let mut part = |b: &[u8]| {
            h.update(&(b.len() as u64).to_le_bytes());
            h.update(b);
        };
        part(b"spruce merge-driver code 1");
        part(env!("CARGO_PKG_VERSION").as_bytes());
        part(exe.as_bytes());
        part(git.as_bytes());
        part(path.as_bytes());
        for cfg in [top.join(".spruce/config.toml"), common.join("spruce/config.toml")] {
            match std::fs::read(&cfg) {
                Ok(b) => part(&b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => part(b"\0none"),
                Err(_) => return None,
            }
        }
        for i in inputs {
            part(i);
        }
        let key = h.digest().to_string();
        Some(Cache { file: common.join("spruce/merge-cache").join(key) })
    }

    /// The kept result, when there is one.
    pub fn get(&self) -> Option<Outcome> {
        let bytes = std::fs::read(&self.file).ok()?;
        let nl = bytes.iter().position(|&b| b == b'\n')?;
        let head: serde_json::Value = serde_json::from_slice(&bytes[..nl]).ok()?;
        let how = match head["how"].as_str()? {
            "text" => How::Text,
            "structural" => How::Structural,
            "partial" => How::Partial,
            "conflict" => How::Conflict,
            _ => return None,
        };
        let conflicts: Option<Vec<String>> =
            head["conflicts"].as_array()?.iter().map(|c| c.as_str().map(String::from)).collect();
        Some(Outcome {
            how,
            text: bytes[nl + 1..].to_vec(),
            note: head["note"].as_str().map(String::from),
            conflicts: conflicts?,
        })
    }

    /// Keep `r` (best effort: a cache that cannot be written only costs the next run its time).
    pub fn put(&self, r: &Outcome) {
        if r.how == How::Mergiraf || r.text.len() > MAX_TEXT {
            return;
        }
        let Some(dir) = self.file.parent() else { return };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let head = serde_json::json!({ "how": r.how.as_str(), "note": r.note, "conflicts": r.conflicts });
        let mut data = head.to_string().into_bytes();
        data.push(b'\n');
        data.extend_from_slice(&r.text);
        let tmp = dir.join(format!(".tmp-{}-{}", std::process::id(), spruce_vcs_core::util::rand_hex(6)));
        if std::fs::write(&tmp, &data).is_err() || std::fs::rename(&tmp, &self.file).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        prune(dir);
    }
}

/// Past [`KEEP`] entries, the oldest go until half remain.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if all.len() <= KEEP {
        return;
    }
    all.sort();
    for (_, p) in &all[..all.len() - KEEP / 2] {
        let _ = std::fs::remove_file(p);
    }
}
