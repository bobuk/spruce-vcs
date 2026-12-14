//! `spruce conflict explain`: each conflict a pull left, with where both sides come from: the declaration it is in,
//! and for each side the task, its description and the prompt of the agent step that wrote those lines. An agent
//! settling the conflict can then keep both intents, not only both texts.

use serde_json::{Value, json};
use spruce_vcs_core::Out;
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::meta;
use spruce_vcs_core::repo::Repo;
use spruce_vcs_core::util::one_line;
use spruce_vcs_core::why;

/// A blob's text (`spec`: a blob id, or `rev:path`).
fn blob(repo: &Repo, spec: &str) -> String {
    repo.git
        .output(&["cat-file", "blob", spec], None)
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The 1-based line where `block` (whole lines) starts in `file`, by its first line with content.
fn locate(file: &str, block: &str) -> Option<usize> {
    let lines: Vec<&str> = block.lines().collect();
    let first = lines.iter().position(|l| !l.trim().is_empty())?;
    let want: Vec<&str> = lines[first..].iter().map(|l| l.trim_end()).collect();
    let have: Vec<&str> = file.lines().map(str::trim_end).collect();
    (0..have.len())
        .find(|&i| have[i..].iter().zip(&want).all(|(a, b)| a == b) && have.len() - i >= want.len().min(3))
        .map(|i| i + 1)
}

/// One side of a conflict: its lines and where they came from.
fn side(repo: &Repo, rev: &str, path: &str, file: &str, block: &str) -> Value {
    let mut v = json!({ "text": block });
    let Some(line) = locate(file, block) else { return v };
    v["line"] = json!(line);
    if rev.is_empty() {
        return v;
    }
    if let Ok(o) = why::line(repo, Some(rev), path, line) {
        v["commit"] = json!(o.commit);
        v["task"] = json!(o.branch);
        let description =
            o.branch.as_deref().and_then(|b| meta::read(&repo.git, b).ok().flatten()).map(|(m, _)| m.description);
        let about = description
            .as_deref()
            .and_then(|d| d.lines().find(|l| !l.trim().is_empty()))
            .map(|l| l.trim().to_string())
            .or(o.title);
        v["about"] = json!(about);
        if let Some(s) = o.step {
            v["session"] = json!(s.session);
            v["step"] = json!(s.event.seq);
            v["prompt"] = json!(s.prompt.map(|p| p.summary));
        }
    }
    v
}

/// The commits merged when the pull left `c`: the newest merge on this branch whose parents hold its two sides.
fn merged_commits(repo: &Repo, c: &meta::Conflict) -> Option<(String, String)> {
    let at = |rev: &str| repo.git.run(&["rev-parse", &format!("{rev}:{}", c.path)]).ok();
    let merges = repo.git.run(&["rev-list", "--merges", "--parents", "-n", "50", "HEAD"]).ok()?;
    merges.lines().find_map(|l| {
        let p: Vec<&str> = l.split_whitespace().collect();
        let (o, t) = (p.get(1)?, p.get(2)?);
        (at(o).as_deref() == Some(c.ours.as_str()) && at(t).as_deref() == Some(c.theirs.as_str()))
            .then(|| (o.to_string(), t.to_string()))
    })
}

pub fn cmd(repo: &Repo, paths: Vec<String>) -> Result<Out> {
    let b = repo.require_branch()?;
    let (m, _) = meta::read(&repo.git, &b)?.ok_or_else(|| meta::not_found(&b))?;
    let wanted = |p: &str| paths.is_empty() || paths.iter().any(|x| x == p || repo.cwd.join(x) == repo.root.join(p));
    let mut files = vec![];
    for c in m.conflicts.iter().filter(|c| wanted(&c.path)) {
        let text = std::fs::read_to_string(repo.root.join(&c.path)).unwrap_or_default();
        let (ours_file, theirs_file) = (blob(repo, &c.ours), blob(repo, &c.theirs));
        let (ours_rev, theirs_rev) = merged_commits(repo, c).unwrap_or_default();
        let hunks: Vec<Value> = spruce_vcs_merge::hunks(&text)
            .iter()
            .map(|h| {
                json!({
                    "in": (!h.label.is_empty()).then_some(&h.label),
                    "ours": side(repo, &ours_rev, &c.path, &ours_file, &text[h.ours.clone()]),
                    "theirs": side(repo, &theirs_rev, &c.path, &theirs_file, &text[h.theirs.clone()]),
                    "base": h.base.clone().map(|r| &text[r]),
                })
            })
            .collect();
        files.push(json!({ "path": c.path, "with": c.with, "markers": c.markers, "hunks": hunks }));
    }
    if files.is_empty() {
        let msg = if m.conflicts.is_empty() {
            format!("{b} has no conflicted files")
        } else {
            "no such conflicted file".into()
        };
        return Err(Error::new(USAGE, "no_conflicts", msg).next("spruce status"));
    }
    Ok(Out::new(human(&b, &files), json!({ "branch": b, "files": files }))
        .next("spruce resolve <path>   # after settling it"))
}

fn human(branch: &str, files: &[Value]) -> String {
    let mut s = String::new();
    for f in files {
        let hunks = f["hunks"].as_array().cloned().unwrap_or_default();
        s.push_str(&format!(
            "{} (merging {} into {branch}): ",
            f["path"].as_str().unwrap_or(""),
            f["with"].as_str().unwrap_or("")
        ));
        if hunks.is_empty() {
            s.push_str("no markers: take a side with `spruce conflict take`\n");
            continue;
        }
        s.push_str(&format!("{} conflict(s)\n", hunks.len()));
        for h in hunks {
            match h["in"].as_str() {
                Some(d) => s.push_str(&format!("  in {d}\n")),
                None => s.push_str("  conflict\n"),
            }
            for (name, v) in [("ours", &h["ours"]), ("theirs", &h["theirs"])] {
                let who = match (v["task"].as_str(), v["about"].as_str()) {
                    (Some(t), Some(a)) => format!("task {t}: {}", one_line(a, 60)),
                    (Some(t), None) => format!("task {t}"),
                    _ => "outside a task".into(),
                };
                let at = v["line"].as_u64().map(|l| format!(" line {l}")).unwrap_or_default();
                s.push_str(&format!("    {name}{at}, {who}\n"));
                if let Some(p) = v["prompt"].as_str() {
                    s.push_str(&format!("      asked: {}\n", one_line(p, 100)));
                }
                for l in v["text"].as_str().unwrap_or("").lines().take(4) {
                    s.push_str(&format!("      | {l}\n"));
                }
            }
        }
    }
    s.trim_end().to_string()
}
