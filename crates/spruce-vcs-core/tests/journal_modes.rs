//! Where journals go (`journal.mode`), through the library, as CM and the Python bindings use it: both snapshot
//! inputs, masking, exclusions, recording switches, explicit push overrides, many writers, linked worktrees, the
//! readers and the restores. Run under `GIT_CONFIG_GLOBAL=/dev/null` (every git here gets it too).

use serde_json::{Value, json};
use spruce_vcs_core::journal_history::Reader;
use spruce_vcs_core::{Identity, JournalPush, Main, Options, Repo, Step, journal, journal_prune, journal_store};
use std::path::{Path, PathBuf};
use std::process::Command;

// no fsmonitor daemon for test repositories
const ENV: [(&str, &str); 5] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
];

fn git_out(dir: &Path, args: &[&str]) -> std::process::Output {
    let who = [("GIT_AUTHOR_NAME", "T"), ("GIT_COMMITTER_NAME", "T")];
    let mail = [("GIT_AUTHOR_EMAIL", "t@example.com"), ("GIT_COMMITTER_EMAIL", "t@example.com")];
    Command::new("git").current_dir(dir).args(args).envs(ENV).envs(who).envs(mail).output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_out(dir, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    app: PathBuf,
    origin: PathBuf,
    ja: PathBuf,
}

impl World {
    /// `extra`: arguments of `git init` (an object format).
    fn with(extra: &[&str]) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (app, origin, ja) = (root.join("app"), root.join("origin.git"), root.join("ja.git"));
        for (d, bare) in [(&app, false), (&origin, true), (&ja, true)] {
            let mut args = vec!["init", "-q", "-b", "main"];
            args.extend(extra);
            if bare {
                args.push("--bare");
            }
            args.push(d.to_str().unwrap());
            git(&root, &args);
        }
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("src/a.txt"), "a\n").unwrap();
        std::fs::write(app.join(".gitignore"), "ignored.txt\n").unwrap();
        git(&app, &["add", "-A"]);
        git(&app, &["commit", "-q", "-m", "start"]);
        git(&app, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git(&app, &["push", "-q", "origin", "main"]);
        World { _tmp: tmp, root, app, origin, ja }
    }

    fn new() -> World {
        World::with(&[])
    }

    fn set(&self, journal: &str) {
        let f = self.app.join(".git/spruce/config.toml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, format!("[journal]\n{journal}\n")).unwrap();
    }

    fn remote(&self) -> String {
        format!("mode = \"remote\"\nremote = \"{}\"", self.ja.display())
    }

    fn open_with(&self, dir: &Path, push: Option<JournalPush>) -> Repo {
        let opts = Options {
            identity: Some(Identity { name: "R".into(), email: "r@example.com".into(), signing_key: None }),
            git_env: ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            journal_push: push,
            main: Some(Main::Local("main".into())),
            cwd: None,
            agent: None,
            local_records: false,
        };
        Repo::open(dir, opts).unwrap()
    }

    fn open(&self) -> Repo {
        self.open_with(&self.app, None)
    }

    /// Every object (reachable or not) and ref name of a repository.
    fn objects(&self, dir: &Path) -> Vec<u8> {
        let mut all = git_out(dir, &["cat-file", "--batch-all-objects", "--batch"]).stdout;
        all.extend(git_out(dir, &["for-each-ref"]).stdout);
        all
    }

    fn assert_out_of_project(&self, markers: &[&str]) {
        for d in [&self.app, &self.origin] {
            let all = self.objects(d);
            for m in markers {
                assert!(!contains(&all, m), "{m} is in {}", d.display());
            }
            let refs = git(d, &["for-each-ref", "--format=%(refname)"]);
            assert!(!refs.contains("journal"), "{refs}");
        }
    }
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

fn all_files(d: &Path) -> Vec<u8> {
    let mut out = vec![];
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(all_files(&p)) } else { out.extend(std::fs::read(p).unwrap_or_default()) }
    }
    out
}

fn step(session: &str, text: &str) -> Step {
    Step { session: session.into(), kind: "tool".into(), summary: text.into(), data: json!({}), ..Step::default() }
}

fn snap(w: &World, session: &str, text: &str) -> Step {
    Step { worktree: Some(w.app.clone()), ..step(session, text) }
}

fn private_modes(w: &World) -> [String; 2] {
    ["mode = \"local\"".into(), w.remote()]
}

#[test]
fn both_snapshot_inputs_stay_out_of_the_project() {
    for format in ["sha1", "sha256"] {
        let w = World::with(&[&format!("--object-format={format}")]);
        for (i, mode) in private_modes(&w).iter().enumerate() {
            w.set(mode);
            let repo = w.open();
            let s = format!("s{i}");
            let mark = |n: &str| format!("DIR-MARK-{i}-{n}");
            std::fs::write(w.app.join("new.txt"), format!("{}\n", mark("file"))).unwrap();
            std::fs::write(w.app.join("ignored.txt"), format!("{}\n", mark("ignored"))).unwrap();
            std::fs::write(w.app.join("left-out.txt"), format!("{}\n", mark("excluded"))).unwrap();
            let e = repo.journal_record(Step { exclude: vec!["left-out.txt".into()], ..snap(&w, &s, "one") }).unwrap();
            assert!(e.changed && e.snapshot.is_some(), "{e:?}");
            // the same tree again is the same snapshot
            let again = repo.journal_record(Step { exclude: vec!["left-out.txt".into()], ..snap(&w, &s, "two") });
            let again = again.unwrap();
            assert_eq!((&again.snapshot, again.changed), (&e.snapshot, false));
            // a ready tree of the project: copied, not referred to
            let head = git(&w.app, &["rev-parse", "HEAD"]);
            let t = repo.journal_record(Step { tree: Some("HEAD".into()), ..step(&s, "three") }).unwrap();
            assert_eq!(t.tree.as_deref(), Some(git(&w.app, &["rev-parse", "HEAD^{tree}"]).as_str()));
            for f in ["new.txt", "left-out.txt", "ignored.txt"] {
                std::fs::remove_file(w.app.join(f)).unwrap();
            }

            let d = repo.journal_diff(&s, 1).unwrap();
            assert!(d.diff.contains(&format!("+{}", mark("file"))), "{}", d.diff);
            assert!(!d.diff.contains("left-out") && !d.diff.contains("ignored.txt"), "{}", d.diff);
            assert!(repo.journal_diff(&s, 3).unwrap().diff.contains(&format!("-{}", mark("file"))));
            w.assert_out_of_project(&[&mark("file"), &mark("ignored"), &mark("excluded")]);
            let kept = all_files(&w.app.join(".git/spruce/journal-local"));
            if i == 0 {
                assert!(contains(&kept, &mark("file")));
                assert!(!contains(&kept, &mark("ignored")) && !contains(&kept, &mark("excluded")));
            } else {
                // complete without the project, and with none of its commits
                assert_eq!(repo.journal_push()["error"], Value::Null);
                let c = w.root.join("lone.git");
                git(&w.root, &["clone", "-q", "--mirror", w.ja.to_str().unwrap(), c.to_str().unwrap()]);
                git(&c, &["fsck", "--strict", "--connectivity-only"]);
                for j in [&w.ja, &c] {
                    assert!(!git_out(j, &["cat-file", "-e", &head]).status.success());
                    assert!(git(j, &["show", &format!("{}:new.txt", e.snapshot.as_ref().unwrap())]).contains("MARK"));
                }
            }
            // restored, and undone
            repo.restore_step(&s, 1).unwrap();
            assert!(w.app.join("new.txt").exists());
            let r = repo.restore_step_paths(&s, 3, &["new.txt".into()]).unwrap();
            assert!(!w.app.join("new.txt").exists());
            repo.restore_step(&s, r.undo_step).unwrap();
            assert!(w.app.join("new.txt").exists());
            repo.restore_step(&s, 3).unwrap();
            assert_eq!(git(&w.app, &["status", "--porcelain"]), "");
            w.assert_out_of_project(&[&mark("file")]);
        }
    }
}

#[test]
fn a_folder_that_is_no_worktree_of_the_project_is_snapshotted_too() {
    // the fallback through git: here a repository of its own
    let w = World::new();
    let other = w.root.join("other");
    git(&w.root, &["init", "-q", "-b", "main", other.to_str().unwrap()]);
    std::fs::write(other.join("o.txt"), "OTHER-MARK\n").unwrap();
    for (i, mode) in private_modes(&w).iter().enumerate() {
        w.set(mode);
        let repo = w.open();
        let s = format!("s{i}");
        let e = repo.journal_record(Step { worktree: Some(other.clone()), ..step(&s, "x") });
        // refused or recorded, never through the project
        w.assert_out_of_project(&["OTHER-MARK"]);
        if let Ok(e) = e {
            assert!(e.snapshot.is_some());
        }
    }
}

#[test]
fn secrets_are_masked_and_switches_hold_in_every_store() {
    let secret = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
    let w = World::new();
    for (i, mode) in private_modes(&w).iter().enumerate() {
        w.set(mode);
        let s = format!("s{i}");
        let data = json!({ "output": format!("token {secret} end") });
        w.open().journal_record(Step { data, summary: format!("use {secret}"), ..step(&s, "") }).unwrap();
        w.set(&format!("{mode}\nsnapshots = false"));
        std::fs::write(w.app.join("n.txt"), "x\n").unwrap();
        let repo = w.open();
        let e = journal::record(&repo, &s, "a", journal::Rec::new("tool", "t", json!({})).snap()).unwrap();
        assert!(e.snapshot.is_none(), "journal.snapshots = false");
        std::fs::remove_file(w.app.join("n.txt")).unwrap();
        let text = serde_json::to_string(&repo.journal(&s).unwrap()).unwrap();
        assert!(!text.contains("ghp_0123") && text.contains("token "), "{text}");
        assert_eq!(repo.journal_push()["error"], Value::Null);
    }
    for d in [&w.app, &w.origin, &w.ja] {
        assert!(!contains(&w.objects(d), "ghp_0123"));
    }
    assert!(!contains(&all_files(&w.app.join(".git/spruce")), "ghp_0123"));
}

#[test]
fn an_explicit_push_policy_never_reaches_the_project() {
    let w = World::new();
    for (i, mode) in private_modes(&w).iter().enumerate() {
        w.set(&format!("{mode}\npush = \"none\""));
        let s = format!("s{i}");
        w.open().journal_record(Step { data: json!({ "output": "PUSH-MARK" }), ..step(&s, "x") }).unwrap();
        for policy in [JournalPush::None, JournalPush::Metadata, JournalPush::All] {
            let v = w.open_with(&w.app, Some(policy)).journal_push();
            assert_eq!(v["error"], Value::Null, "{v}");
            w.assert_out_of_project(&["PUSH-MARK"]);
            let at = git(&w.ja, &["for-each-ref", "--format=%(refname)"]);
            let sent = i == 1 && !matches!(policy, JournalPush::None);
            assert_eq!(v["pushed"], sent, "{v}");
            assert_eq!(!at.is_empty(), sent, "{at}");
            assert_eq!(contains(&w.objects(&w.ja), "PUSH-MARK"), i == 1 && matches!(policy, JournalPush::All));
        }
    }
}

#[test]
fn many_writers_and_linked_worktrees_share_a_store() {
    let w = World::new();
    let linked = w.root.join("linked");
    git(&w.app, &["worktree", "add", "-q", "-b", "t", linked.to_str().unwrap()]);
    for (i, mode) in private_modes(&w).iter().enumerate() {
        w.set(mode);
        let s = format!("s{i}");
        std::thread::scope(|scope| {
            for t in 0..6 {
                let (w, s, dir) = (&w, &s, if t % 2 == 0 { &w.app } else { &linked });
                scope.spawn(move || {
                    let repo = w.open_with(dir, None);
                    for n in 0..5 {
                        std::fs::write(dir.join(format!("w{t}.txt")), format!("{t} {n}\n")).unwrap();
                        repo.journal_record(Step { worktree: Some(dir.clone()), ..step(s, &format!("{t}-{n}")) })
                            .unwrap();
                    }
                });
            }
        });
        let evs = w.open().journal(&s).unwrap();
        assert_eq!(evs.iter().map(|e| e.seq).collect::<Vec<_>>(), (1..=30).collect::<Vec<u64>>());
        let mut names: Vec<&str> = evs.iter().map(|e| e.summary.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 30);
        // each worktree's own files, from either of them
        let last = |t: &str| evs.iter().rev().find(|e| e.summary.starts_with(t)).unwrap().seq;
        for (n, dir) in [(last("0-"), &w.app), (last("1-"), &linked)] {
            assert!(w.open_with(dir, None).journal_diff(&s, n).is_ok());
        }
        assert_eq!(w.open_with(&linked, None).journal(&s).unwrap().len(), 30);
        // a session is bound for the whole clone, not for one worktree
        w.set("mode = \"normal\"");
        let e = w.open_with(&linked, None).journal_record(step(&s, "x")).unwrap_err();
        assert_eq!(e.slug, "session_source", "{e:?}");
    }
    let refs = git(&w.app, &["for-each-ref", "--format=%(refname)"]);
    assert!(!refs.contains("journal"), "{refs}");
}

#[test]
fn a_prune_and_writers_do_not_lose_contents() {
    let w = World::new();
    w.set("mode = \"local\"");
    let old = "2020-01-01T00:00:00Z";
    w.open().journal_record(Step { time: Some(old.into()), ..snap(&w, "old", "x") }).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let repo = w.open();
            for n in 0..12 {
                std::fs::write(w.app.join("n.txt"), format!("{n}\n")).unwrap();
                repo.journal_record(snap(&w, "new", "x")).unwrap();
            }
        });
        scope.spawn(|| {
            for n in 0..6 {
                let repo = w.open();
                repo.journal_record(Step { time: Some(old.into()), ..snap(&w, &format!("old{n}"), "x") }).unwrap();
                journal_prune::prune_cmd(&repo, Some("1d".into()), false, false).unwrap();
            }
        });
    });
    let repo = w.open();
    assert_eq!(repo.journal_sessions().unwrap(), ["new"]);
    for n in 1..=12 {
        repo.journal_diff("new", n).unwrap();
        repo.restore_step("new", n).unwrap();
    }
}

#[test]
fn sources_have_stable_ids_and_sessions_are_read_where_they_are() {
    let w = World::new();
    let mut ids = vec![];
    for (i, mode) in ["mode = \"normal\"".to_string(), "mode = \"local\"".into(), w.remote()].iter().enumerate() {
        w.set(mode);
        let repo = w.open();
        std::fs::write(w.app.join("n.txt"), format!("{i}\n")).unwrap();
        repo.journal_record(snap(&w, &format!("run-{i}"), "x")).unwrap();
        ids.push(repo.journal_source(&format!("run-{i}")).unwrap());
    }
    std::fs::remove_file(w.app.join("n.txt")).unwrap();
    assert_eq!(ids[..2], ["normal", "local"]);
    assert!(ids[2].starts_with("remote-") && ids[2].len() == "remote-".len() + 12, "{ids:?}");
    let repo = w.open();
    let sources = repo.journal_sources();
    assert_eq!(sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ids);
    assert_eq!(sources.iter().map(|s| s.active).collect::<Vec<_>>(), [false, false, true]);
    // the reader CM lists histories with sees them all, with the paths each step changed
    let reader = Reader::open(&w.app, ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
    assert_eq!(reader.sessions("run-").unwrap(), ["run-0", "run-1", "run-2"]);
    for (i, id) in ids.iter().enumerate() {
        let s = format!("run-{i}");
        assert_eq!(&reader.source_of(&s).unwrap(), id);
        assert_eq!(repo.journal_sessions_in(id).unwrap(), [format!("{id}:{s}")]);
        for name in [s.clone(), format!("{id}:{s}")] {
            let steps = reader.steps(&name).unwrap();
            assert_eq!(steps.len(), 1, "{name}");
            assert_eq!(steps[0].paths, ["n.txt"], "{name}");
            assert_eq!(repo.journal(&name).unwrap().len(), 1);
            assert_eq!(repo.journal_diff(&name, 1).unwrap().source, *id);
        }
        let elsewhere = &ids[(i + 1) % 3];
        assert!(repo.journal(&format!("{elsewhere}:{s}")).is_err());
    }
    // a grown session of the active source
    std::fs::write(w.app.join("m.txt"), "m\n").unwrap();
    repo.journal_record(snap(&w, "run-2", "y")).unwrap();
    std::fs::remove_file(w.app.join("m.txt")).unwrap();
    assert_eq!(reader.steps("run-2").unwrap()[1].paths, ["m.txt", "n.txt"]);
    // the others are not continued, but are restored in place, into a new session of the active one
    for s in ["run-0", "run-1", "normal:run-0", "local:run-1"] {
        assert_eq!(repo.journal_record(step(s, "x")).unwrap_err().slug, "session_source");
        let r = repo.restore_step(s, 1).unwrap();
        assert!(w.app.join("n.txt").exists());
        assert_eq!(repo.journal_source(&r.undo_session).unwrap(), ids[2]);
        repo.restore_step(&r.undo_session, r.undo_step).unwrap();
        assert!(!w.app.join("n.txt").exists());
    }
    assert_eq!(repo.journal("run-0").unwrap().len(), 1);
    // each destination is a source; the same one written differently is the same
    w.set(&format!("mode = \"remote\"\nremote = \"file://{}/\"", w.ja.display()));
    assert_eq!(journal_store::active_id(&w.open()).as_deref(), Some(ids[2].as_str()));
}

#[test]
fn a_store_costs_the_normal_mode_nothing() {
    // the number of git processes of a recorded step, with and without the setting
    let count = |mode: &str| {
        let w = World::new();
        w.set(mode);
        let trace = w.root.join("trace");
        let mut opts = w.open().opts.clone();
        opts.git_env.push(("GIT_TRACE2_EVENT".into(), trace.to_string_lossy().into()));
        let repo = Repo::open(&w.app, opts).unwrap();
        repo.journal_record(snap(&w, "s", "warm")).unwrap();
        std::fs::write(w.app.join("n.txt"), "n\n").unwrap();
        let started = || std::fs::read_to_string(&trace).unwrap_or_default().matches("\"event\":\"start\"").count();
        let before = started();
        repo.journal_record(snap(&w, "s", "x")).unwrap();
        started() - before
    };
    assert_eq!(count("mode = \"normal\""), count("push = \"none\""));
    assert!(count("mode = \"local\"") <= count("mode = \"normal\"") + 1);
}

/// `text` between the marks `<!-- journal-example: NAME -->` and the closing fence: every documented configuration.
fn examples(text: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    for part in text.split("<!-- journal-example: ").skip(1) {
        let (name, rest) = part.split_once(" -->").unwrap();
        let body = rest.split_once("```toml\n").unwrap().1.split_once("```").unwrap().0;
        out.push((name.to_string(), body.to_string()));
    }
    out
}

#[test]
fn documented_configurations_do_what_they_say() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut seen = vec![];
    for doc in ["docs/privacy.md", "docs/configuration.md", "SPEC.md", "crates/spruce-vcs-core/README.md"] {
        let text = std::fs::read_to_string(root.join(doc)).unwrap();
        let found = examples(&text);
        assert!(!found.is_empty(), "{doc} has no journal example");
        for (name, body) in found {
            let v: toml::Value = toml::from_str(&body).unwrap_or_else(|e| panic!("{doc} {name}: {e}"));
            assert!(v.get("journal").is_some(), "{doc} {name}");
            let w = World::new();
            std::fs::create_dir_all(w.app.join(".git/spruce")).unwrap();
            std::fs::write(w.app.join(".git/spruce/config.toml"), &body).unwrap();
            let repo = w.open();
            let sources = repo.journal_sources();
            let active = sources.iter().find(|s| s.active).unwrap_or_else(|| panic!("{doc} {name}: nothing active"));
            let e = repo.journal_record(snap(&w, "s1", "DOC-MARK")).unwrap();
            assert_eq!(repo.journal_source("s1").unwrap(), active.id, "{doc} {name}");
            assert!(e.snapshot.is_some());
            let mode = v["journal"].get("mode").and_then(|m| m.as_str()).unwrap_or("normal").to_string();
            assert_eq!(active.mode, mode, "{doc} {name}");
            match mode.as_str() {
                // `normal` with `push = "none"` is still a journal in the project's objects: the documented difference
                "normal" => {
                    assert!(contains(&w.objects(&w.app), "DOC-MARK"));
                    if repo.config.journal.push == "none" {
                        assert_eq!(repo.journal_push()["pushed"], false);
                        assert!(!contains(&w.objects(&w.origin), "DOC-MARK"));
                    }
                }
                "local" => {
                    assert_eq!(repo.journal_push()["pushed"], false);
                    w.assert_out_of_project(&["DOC-MARK"]);
                }
                _ => {
                    assert!(active.destination.as_deref().unwrap().starts_with("github.com/"), "{active:?}");
                    w.assert_out_of_project(&["DOC-MARK"]);
                }
            }
            seen.push(format!("{doc} {mode}"));
        }
    }
    for want in ["docs/privacy.md normal", "docs/privacy.md local", "docs/privacy.md remote"] {
        assert!(seen.iter().any(|s| s == want), "no example of {want}: {seen:?}");
    }
    // the template `spruce init` writes is the normal mode, and its commented-out destination is a valid one
    let template = spruce_vcs_core::config::DEFAULT_CONFIG;
    let v: toml::Value = toml::from_str(template).unwrap();
    assert_eq!((v["journal"]["mode"].as_str(), v["journal"].get("remote")), (Some("normal"), None));
    let remote = template.lines().find_map(|l| l.strip_prefix("# remote = ")).unwrap();
    let w = World::new();
    w.set(&format!("mode = \"remote\"\nremote = {}", remote.replace(['<', '>'], "")));
    assert!(w.open().journal_sources().iter().any(|s| s.active && s.mode == "remote"));
}

#[test]
fn what_was_published_before_stays_published() {
    // documented: a change of mode does not take back what `normal` has sent, and the readers still show it
    let w = World::new();
    w.set("push = \"all\"");
    let repo = w.open();
    repo.journal_record(Step { data: json!({ "output": "SENT-MARK" }), ..step("s1", "x") }).unwrap();
    assert_eq!(repo.journal_push()["pushed"], true);
    w.set("mode = \"local\"");
    let repo = w.open();
    assert_eq!(repo.journal_push()["pushed"], false);
    assert!(contains(&w.objects(&w.origin), "SENT-MARK"));
    assert_eq!(repo.journal("s1").unwrap().len(), 1);
    assert_eq!(repo.journal_source("s1").unwrap(), "normal");
}
