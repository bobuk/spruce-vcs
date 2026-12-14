//! Conflicts seen before they happen: right after an agent changes a file, the other open tasks that changed it too
//! are merged with it as `spruce merge` would (the structural merge included), and the agent is told at once when
//! that would conflict, with the declarations, so it can keep away from them while the work is still small.

use serde_json::Value;
use spruce_vcs_core::journal;
use spruce_vcs_core::meta;
use spruce_vcs_core::overlap;
use spruce_vcs_core::repo::Repo;

/// One other task whose version of a file would conflict with the working tree's.
pub struct Clash {
    pub branch: String,
    pub summary: String,
    pub path: String,
    /// Declarations the conflict is in; empty when the whole file conflicts.
    pub decls: Vec<String>,
}

impl Clash {
    pub fn describe(&self) -> String {
        let task = if self.summary.is_empty() { String::new() } else { format!(" (\"{}\")", self.summary) };
        let place = if self.decls.is_empty() { "the file as a whole".to_string() } else { self.decls.join(", ") };
        format!(
            "task `{}`{task} also changes {}: merging it with yours would conflict in {place}",
            self.branch, self.path
        )
    }
}

/// The paths a tool call wrote, relative to the repository's root (Edit, Write, MultiEdit, NotebookEdit).
pub fn written(repo: &Repo, input: &Value) -> Vec<String> {
    let root = repo.root.canonicalize().unwrap_or(repo.root.clone());
    ["file_path", "notebook_path", "path"]
        .iter()
        .filter_map(|k| input[*k].as_str())
        .filter_map(|p| {
            let p = std::path::Path::new(p);
            let abs = if p.is_absolute() { p.to_path_buf() } else { repo.root.join(p) };
            let abs = abs.canonicalize().unwrap_or(abs);
            abs.strip_prefix(&root).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}

fn blob(repo: &Repo, rev: &str, path: &str) -> Option<Vec<u8>> {
    let out = repo.git.output(&["cat-file", "blob", &format!("{rev}:{path}")], None).ok()?;
    out.status.success().then_some(out.stdout)
}

/// The other open tasks whose version of `path` would conflict with the working tree's.
pub fn clashes(repo: &Repo, path: &str) -> Vec<Clash> {
    let Ok(ours) = std::fs::read(repo.root.join(path)) else { return vec![] };
    let Ok(head) = repo.git.run(&["rev-parse", "HEAD"]) else { return vec![] };
    let me = repo.current_branch();
    let mode = spruce_vcs_merge::Mode::parse(&repo.config.merge.structural);
    let mut out = vec![];
    for (name, theirs_head, _) in overlap::open_branches(repo).unwrap_or_default() {
        if me.as_deref() == Some(name.as_str()) {
            continue;
        }
        let Ok(base) = repo.git.run(&["merge-base", &head, &theirs_head]) else { continue };
        // only tasks that changed this file since the common ancestor
        let changed = repo.git.output(&["diff", "--quiet", &base, &theirs_head, "--", path], None);
        if changed.is_ok_and(|o| o.status.success()) {
            continue;
        }
        let b = blob(repo, &base, path).unwrap_or_default();
        let t = blob(repo, &theirs_head, path).unwrap_or_default();
        let r = spruce_vcs_merge::merge(path, &b, &ours, &t, mode);
        if r.clean() {
            continue;
        }
        let summary = meta::read(&repo.git, &name)
            .ok()
            .flatten()
            .and_then(|(m, _)| m.description.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()))
            .unwrap_or_default();
        out.push(Clash { branch: name, summary, path: path.to_string(), decls: r.conflicts });
    }
    out
}

/// What to tell the agent after it wrote `paths`: the clashes it has not been told about yet in this session.
pub fn warning(repo: &Repo, session: &str, paths: &[String]) -> Option<String> {
    let mut st = journal::load_state(repo, session);
    let mut lines = vec![];
    for p in paths {
        for c in clashes(repo, p) {
            let key = format!("{}\t{}\t{}", c.branch, c.path, c.decls.join(","));
            if !st.warned.contains(&key) {
                st.warned.push(key);
                lines.push(c.describe());
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    let _ = journal::save_state(repo, session, &st);
    Some(format!(
        "spruce: {}. Keep your change away from those parts if the task allows, or settle with the other task first \
         (`spruce status` lists the overlaps).",
        lines.join("; ")
    ))
}
