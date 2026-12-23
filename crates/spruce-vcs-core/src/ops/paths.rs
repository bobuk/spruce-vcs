//! `spruce explain PATH`: the class of a path (see `paths.rs`) and the rule that decided it; and the `spruce doctor`
//! check for tracked secrets.

use crate::error::{Error, Result, USAGE};
use crate::output::Out;
use crate::paths::{Class, PathRules};
use crate::repo::Repo;
use serde_json::json;
use std::path::{Component, Path, PathBuf};

/// What a class means for a path git does not track.
fn effect(class: Class) -> &'static str {
    match class {
        Class::Cache => "cloned copy-on-write into new worktrees when git ignores it; never snapshotted",
        Class::Local => "copied into new worktrees when git ignores it; never snapshotted into the journal",
        Class::Hidden => "never copied into new worktrees; never snapshotted",
        Class::Source => "as git has it: checked out by git, snapshotted",
    }
}

/// `path` (relative to `repo.cwd`, or absolute) relative to the worktree root, with `/` between parts.
fn relative(repo: &Repo, path: &str) -> Result<String> {
    let abs = repo.cwd.join(path);
    let mut norm = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                norm.pop();
            }
            Component::CurDir => {}
            other => norm.push(other),
        }
    }
    // the root may be reached through a link (`/tmp` → `/private/tmp`): compare the real paths
    let real = |p: &Path| -> PathBuf {
        let mut tail = vec![];
        let mut p = p.to_path_buf();
        loop {
            if let Ok(r) = p.canonicalize() {
                return tail.iter().rev().fold(r, |acc: PathBuf, n: &std::ffi::OsString| acc.join(n));
            }
            match (p.file_name().map(|n| n.to_os_string()), p.parent()) {
                (Some(n), Some(parent)) => {
                    tail.push(n);
                    p = parent.to_path_buf();
                }
                _ => return p,
            }
        }
    };
    let rel = norm
        .strip_prefix(&repo.root)
        .map(Path::to_path_buf)
        .or_else(|_| real(&norm).strip_prefix(real(&repo.root)).map(Path::to_path_buf))
        .map_err(|_| Error::new(USAGE, "outside_worktree", format!("{path} is outside the worktree")))?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.is_empty() {
        return Err(Error::new(USAGE, "outside_worktree", "name a path inside the worktree, not its root"));
    }
    Ok(parts.join("/"))
}

/// `spruce explain PATH`: the class, the rule and where the rule comes from.
pub fn explain(repo: &Repo, path: &str) -> Result<Out> {
    let mut rules = PathRules::from_config(&repo.config)?;
    rules.locate(&repo.root, &repo.common_dir);
    let rel = relative(repo, path)?;
    let abs = repo.root.join(&rel);
    let is_dir = path.ends_with('/') || std::fs::symlink_metadata(&abs).is_ok_and(|m| m.is_dir());
    let spec = format!(":(top,literal){rel}");
    let tracked = !repo.git.run(&["ls-files", "--cached", "--", &spec])?.is_empty();
    let ignored = !tracked && repo.git.ok(&["check-ignore", "-q", "--no-index", "--", &rel]);
    let v = rules.classify(&rel, is_dir);
    let rule = v.rule.map(|i| &rules.rules[i]);
    let snap = crate::journal::snapshot_rules_of(repo);
    let snapshotted = snap.classify(&rel, is_dir).class == Class::Source;
    let copied = v.class.copied() && !tracked && ignored;

    let shown = if is_dir { format!("{rel}/") } else { rel.clone() };
    let mut human = format!("{shown}: {}", v.class.name());
    match rule {
        Some(r) => {
            let on = if v.at != rel { format!(" on {}/", v.at) } else { String::new() };
            human.push_str(&format!("\n  rule: {}{on} ({})", r.text(), r.origin));
        }
        None => human.push_str("\n  rule: none matches (source)"),
    }
    human.push_str(&format!("\n  {}", effect(v.class)));
    if tracked {
        human.push_str("\n  tracked: git has it, so it is source for copying");
        if v.class == Class::Local {
            human.push_str("; a tracked secret (`spruce doctor` warns): every clone and push carries it");
        }
    } else if v.class.copied() && !ignored {
        human.push_str("\n  not ignored by git: a new worktree does not get it");
    }
    if v.class != Class::Source && snapshotted {
        human.push_str("\n  snapshotted all the same: git tracks it (or the folder the rule matched)");
    }
    let mut out = Out::new(
        human,
        json!({ "path": rel, "is_dir": is_dir, "class": v.class, "at": v.at, "rule": rule,
                "tracked": tracked, "ignored": ignored, "copied": copied, "snapshotted": snapshotted }),
    );
    if tracked && v.class == Class::Local {
        out = out.next(format!("git rm --cached -- {rel}"));
    }
    Ok(out)
}

/// The tracked paths whose class is `local` (secrets git has), with the rule that names each.
pub fn tracked_local(repo: &Repo) -> Result<Vec<(String, String)>> {
    let mut rules = PathRules::lenient(&repo.config);
    rules.locate(&repo.root, &repo.common_dir);
    // (without fsmonitor: a daemon that hangs is not this command's to stop)
    let out = repo.git.run_bytes(&["-c", "core.fsmonitor=false", "ls-files", "--cached", "-z"], None)?;
    let mut found = vec![];
    for p in out.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        let p = String::from_utf8_lossy(p);
        let v = rules.classify(&p, false);
        if v.class == Class::Local
            && let Some(r) = v.rule.map(|i| &rules.rules[i])
            && found.last().is_none_or(|(f, _): &(String, String)| *f != p)
        {
            found.push((p.into_owned(), format!("{} ({})", r.text(), r.origin)));
        }
    }
    Ok(found)
}

/// `spruce doctor`'s part for the repository here: a warning for every tracked secret.
pub fn doctor(repo: &Repo, out: &mut Out) -> Result<()> {
    let found = tracked_local(repo)?;
    if !found.is_empty() {
        out.human.push_str(&format!(
            "\n{} tracked path(s) of class local (secrets git has; every clone and push carries them):",
            found.len()
        ));
        for (p, rule) in &found {
            out.human.push_str(&format!("\n  {p}  ({rule})"));
        }
        let paths: Vec<String> =
            found.iter().map(|(p, _)| crate::util::sh_quote(&format!(":(top,literal){p}"))).collect();
        out.next.push(format!("git rm --cached -- {}", paths.join(" ")));
    }
    if let serde_json::Value::Object(m) = &mut out.data {
        let list: Vec<_> = found.iter().map(|(p, r)| json!({ "path": p, "rule": r })).collect();
        m.insert("tracked_secrets".into(), json!(list));
    }
    Ok(())
}
