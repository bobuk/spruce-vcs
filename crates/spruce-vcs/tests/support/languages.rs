//! One language with the merge driver, the whole way: `spruce init` installs it, parallel tasks merge by declarations,
//! a conflict carries the name of its declaration through the markers to `spruce conflict explain`, and the hook warns
//! of it while the agent is still editing. Used by `langs1_driver.rs` and `langs2_driver.rs`.

use crate::common::*;
use std::path::{Path, PathBuf};

/// One language: a file with a declaration `f` both sides change, another of the same name where the language has
/// overloads, and `keep` below them.
pub struct Case {
    pub file: &'static str,
    pub patterns: &'static [&'static str],
    pub base: &'static str,
    /// The line of `f` that both sides change, and what each makes of it.
    pub line: &'static str,
    pub ours: &'static str,
    pub theirs: &'static str,
    /// The declaration as the merge names it.
    pub label: &'static str,
    /// New declarations, one per task, put in front of `keep`.
    pub one: &'static str,
    pub two: &'static str,
    /// Instead of `one` and `two` at one place: the whole files of the two tasks and of the merge.
    pub merged: Option<[&'static str; 3]>,
}

/// `text` with a new declaration and a blank line in front of `keep`.
fn before_keep(text: &str, add: &str) -> String {
    let at = text.find("keep").unwrap();
    let at = text[..at].rfind('\n').unwrap() + 1;
    format!("{}{add}\n{}", &text[..at], &text[at..])
}

fn write(dir: &Path, c: &Case, text: &str) {
    std::fs::write(dir.join(c.file), text).unwrap();
}

/// A repository with the base text of the case on `main`.
fn project(env: &Env, c: &Case) -> PathBuf {
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    env.ok(&dir, &["start", "--name", "base", "base"]);
    write(&dir, c, c.base);
    env.ok(&dir, &["finish", "--desc", "Base"]);
    env.ok(&dir, &["merge", "base"]);
    dir
}

/// A task that writes `text`, finished and pushed.
fn task(env: &Env, dir: &Path, c: &Case, name: &str, desc: &str, text: &str) {
    env.ok(dir, &["switch", "--detach"]);
    env.ok(dir, &["start", "--name", name, name]);
    write(dir, c, text);
    env.ok(dir, &["finish", "--desc", desc]);
    env.ok(dir, &["switch", "--detach"]);
}

/// The hook of an agent that just edited the file.
fn edited(env: &Env, dir: &Path, c: &Case) -> Value {
    let payload = json!({ "hook_event_name": "PostToolUse", "session_id": "s1", "cwd": dir, "tool_name": "Edit",
        "tool_input": { "file_path": dir.join(c.file) }, "tool_response": {} });
    let (code, out) = env.spruce_in(dir, &["agent", "hook", "claude"], Some(&payload.to_string()));
    assert_eq!(code, 0, "{out:#}");
    out
}

/// The driver is in the git config, and `.gitattributes` gives it every file of the language.
fn installed(env: &Env, dir: &Path, c: &Case) {
    let attrs = std::fs::read_to_string(dir.join(".gitattributes")).unwrap();
    for p in c.patterns {
        assert_eq!(attrs.lines().filter(|l| *l == format!("{p} merge=spruce-code")).count(), 1, "{p}: {attrs}");
        let file = p.replace('*', "src/some");
        assert_eq!(
            env.git(dir, &["check-attr", "merge", &file]),
            format!("{file}: merge: spruce-code"),
            "git gives {file} to the driver"
        );
    }
    let driver = env.git(dir, &["config", "merge.spruce-code.driver"]);
    assert!(driver.ends_with("merge-driver code %O %A %B %P"), "{driver}");
}

/// Two tasks that each add a declaration at one place land without a conflict.
fn additions_merge(env: &Env, dir: &Path, c: &Case) {
    let [one, two, want] = c.merged.map(|m| m.map(String::from)).unwrap_or_else(|| {
        let one = before_keep(c.base, c.one);
        [one.clone(), before_keep(c.base, c.two), before_keep(&one, c.two)]
    });
    task(env, dir, c, "one", "One", &one);
    task(env, dir, c, "two", "Two", &two);
    let plain = ["-c", "merge.spruce-code.driver=false", "merge-tree", "--write-tree", "origin/one", "origin/two"];
    let plain = env.cmd("git", dir, &plain).output().unwrap();
    assert_eq!(plain.status.code(), Some(1), "a line merge conflicts");

    env.ok(dir, &["merge", "one"]);
    let v = env.ok(dir, &["merge", "two"]);
    assert_eq!(v["structural"], json!([c.file]), "{v:#}");
    assert_eq!(env.git(dir, &["show", &format!("origin/main:{}", c.file)]), want.trim_end());
    assert_eq!(env.ok(dir, &["verify"])["violations"], 0);
}

/// Both sides change one line of `f`: the warning, the markers and the explanation name that declaration.
fn a_conflict_names_its_declaration(env: &Env, dir: &Path, c: &Case) {
    // `Env::git` cuts the last newline
    let main = env.git(dir, &["show", &format!("origin/main:{}", c.file)]) + "\n";
    assert_eq!(main.matches(c.line).count(), 1, "{main}");
    task(env, dir, c, "theirs", "Change f\n\nThe other way.", &main.replace(c.line, c.theirs));

    env.ok(dir, &["start", "--name", "ours", "ours"]);
    // another place of the file: nothing to warn of
    write(dir, c, &before_keep(&main, &c.one.replace("one", "three")));
    assert_eq!(edited(env, dir, c), Value::Null);
    write(dir, c, &main.replace(c.line, c.ours));
    let out = edited(env, dir, c);
    let note = out["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or_default();
    assert!(note.contains("task `theirs`") && note.contains(c.file) && note.contains(c.label), "{out:#}");
    env.ok(dir, &["finish", "--desc", "Change f here"]);
    env.ok(dir, &["switch", "--detach"]);

    env.ok(dir, &["merge", "theirs"]);
    env.ok(dir, &["switch", "ours"]);
    let v = env.ok(dir, &["pull"]);
    let paths: Vec<&str> = v["conflicts"].as_array().unwrap().iter().filter_map(|c| c["path"].as_str()).collect();
    assert_eq!(paths, [c.file], "{v:#}");

    let text = std::fs::read_to_string(dir.join(c.file)).unwrap();
    let starts: Vec<&str> = text.lines().filter(|l| l.starts_with("<<<<<<<")).collect();
    assert_eq!(starts.len(), 1, "{text}");
    assert!(starts[0].ends_with(&format!("({})", c.label)), "{text}");
    // everything around the markers is the merged file
    let (from, to) = (text.find("<<<<<<<").unwrap(), text.find(">>>>>>>").unwrap());
    let to = to + text[to..].find('\n').unwrap() + 1;
    let line = main.lines().find(|l| l.contains(c.line.trim_end())).unwrap();
    assert_eq!(format!("{}{line}\n{}", &text[..from], &text[to..]), main, "{text}");

    let x = env.ok(dir, &["conflict", "explain"]);
    assert_eq!(x["files"].as_array().unwrap().len(), 1, "{x:#}");
    assert_eq!(x["files"][0]["path"], c.file, "{x:#}");
    let hunks = x["files"][0]["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 1, "{x:#}");
    let h = &hunks[0];
    assert_eq!(h["in"], c.label, "{x:#}");
    for (side, line, task) in [("ours", c.ours, "ours"), ("theirs", c.theirs, "theirs")] {
        assert!(h[side]["text"].as_str().unwrap().contains(line.trim_end()), "{x:#}");
        assert_eq!(h[side]["task"], task, "{x:#}");
        assert!(h[side]["line"].is_u64(), "{x:#}");
    }
    assert_eq!(h["theirs"]["about"], "Change f", "{x:#}");
    let said = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &["conflict", "explain"]).output().unwrap();
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    assert!(said.contains(c.label), "{said}");
}

pub fn whole_way(c: Case) {
    let env = Env::new();
    let dir = project(&env, &c);
    installed(&env, &dir, &c);
    additions_merge(&env, &dir, &c);
    a_conflict_names_its_declaration(&env, &dir, &c);
}
