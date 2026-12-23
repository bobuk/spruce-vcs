//! What reading journals costs, and the cache in `.git/spruce/journal-cache`: the number of git processes does not
//! depend on the number of sessions, a cache never changes an answer, only its owner can read it, and nothing of a
//! pruned session stays in it. Processes are counted with `GIT_TRACE2_EVENT`.

mod common;
use common::*;

struct World {
    env: Env,
    app: PathBuf,
}

const NOW: &str = "2030-01-01T00:00:00Z";

impl World {
    /// A project whose journals go where `mode` says.
    fn new(mode: &str) -> World {
        let env = Env::new();
        let app = env.root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("README.md"), "one\ntwo\n").unwrap();
        env.ok(&app, &["init", "--create-remote", env.root.join("origin.git").to_str().unwrap()]);
        let remote = match mode {
            "remote" => {
                env.git(&env.root, &["init", "-q", "--bare", "journal.git"]);
                format!("remote = \"{}\"\npush = \"none\"\n", env.root.join("journal.git").display())
            }
            _ => String::new(),
        };
        std::fs::create_dir_all(app.join(".git/spruce")).unwrap();
        std::fs::write(app.join(".git/spruce/config.toml"), format!("[journal]\nmode = \"{mode}\"\n{remote}")).unwrap();
        World { env, app }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), &self.app, args);
        c.env_remove("SPRUCE_SESSION").env_remove("CLAUDECODE").env_remove("SPRUCE_SAFE").stdin(Stdio::null());
        c
    }

    fn text(&self, args: &[&str]) -> String {
        let out = self.cmd(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    fn record(&self, session: &str, text: &str) {
        let data = json!({ "text": text }).to_string();
        self.text(&[
            "journal",
            "record",
            "--type",
            "message",
            "--session",
            session,
            "--summary",
            text,
            "--data",
            &data,
            "--no-snapshot",
        ]);
    }

    /// Where the refs of the journals are.
    fn journals(&self) -> PathBuf {
        let all = std::fs::read_dir(self.app.join(".git/spruce/journal-remotes"));
        all.map_or(self.app.join(".git"), |mut d| d.next().unwrap().unwrap().path())
    }

    fn cache(&self) -> PathBuf {
        self.journals().join("spruce/journal-cache")
    }

    fn cached(&self) -> Vec<String> {
        let all = std::fs::read_dir(self.cache()).into_iter().flatten().flatten();
        let mut v: Vec<String> = all.map(|e| e.file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    fn forget(&self) {
        let _ = std::fs::remove_dir_all(self.cache());
    }

    /// The git processes a command starts, and what it prints.
    fn traced(&self, args: &[&str]) -> (usize, String) {
        let trace = self.env.root.join("trace");
        let _ = std::fs::remove_file(&trace);
        let out = self.cmd(args).env("GIT_TRACE2_EVENT", &trace).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        let calls = std::fs::read_to_string(&trace).unwrap_or_default();
        (calls.lines().filter(|l| l.contains("\"event\":\"start\"")).count(), String::from_utf8(out.stdout).unwrap())
    }

    /// The summaries of a session, as spruce reads them and as they are in git.
    fn summaries(&self, session: &str) -> Vec<String> {
        let v: Value = serde_json::from_str(&self.text(&["--json", "journal", "list", "--session", session])).unwrap();
        let read: Vec<String> =
            v["events"].as_array().unwrap().iter().map(|e| e["summary"].as_str().unwrap().to_string()).collect();
        let list = self.env.git(
            &self.journals(),
            &["log", "--first-parent", "--reverse", "--format=%s", &format!("refs/spruce/journal/{session}")],
        );
        let there: Vec<&str> = list.lines().map(|l| l.strip_prefix("message: ").unwrap()).collect();
        assert_eq!(read, there);
        read
    }
}

#[test]
fn the_number_of_sessions_starts_no_processes() {
    for mode in ["normal", "remote"] {
        let w = World::new(mode);
        w.text(&["start", "--name", "t1", "Do things"]);
        std::fs::write(w.app.join("README.md"), "one more\ntwo\n").unwrap();
        w.text(&["commit"]);
        let commands: [&[&str]; 5] = [
            &["--json", "usage"],
            &["--json", "why", "README.md:1"],
            &["--json", "journal", "stats", "--now", NOW],
            &["--json", "journal", "prune", "--dry-run"],
            &["--json", "journal", "prune", "--dry-run", "--older-than", "0s"],
        ];
        let costs = || -> Vec<(usize, usize)> {
            let one = |c: &&[&str]| {
                w.forget();
                let (cold, first) = w.traced(c);
                let (warm, second) = w.traced(c);
                assert_eq!(first, second, "{mode}: {c:?}");
                (cold, warm)
            };
            commands.iter().map(one).collect()
        };
        for s in 0..2 {
            (0..3).for_each(|n| w.record(&format!("s{s}"), &format!("step {n}")));
        }
        let few = costs();
        for s in 2..9 {
            (0..4).for_each(|n| w.record(&format!("s{s}"), &format!("step {n}")));
        }
        let many = costs();
        assert_eq!(few, many, "{mode}: git processes (cold, warm) of {commands:?}");
        assert!(many.iter().all(|(cold, warm)| warm < cold), "{mode}: {many:?}");
        // `usage` and `why FILE:LINE`
        assert!(many[..2].iter().all(|(cold, _)| *cold <= 20), "{mode}: {many:?}");
        assert_eq!(w.cached().len(), 9, "{mode}");
    }
}

#[test]
fn a_rewritten_cut_or_diverged_journal_gives_no_old_events() {
    let w = World::new("normal");
    let j = w.journals();
    let name = "refs/spruce/journal/s1";
    for n in 0..3 {
        w.record("s1", &format!("first {n}"));
    }
    assert_eq!(w.summaries("s1").len(), 3);
    let third = w.env.git(&j, &["rev-parse", name]);
    // grown
    w.record("s1", "first 3");
    assert_eq!(w.summaries("s1").len(), 4);
    // cut: right, and what was cut off is not kept
    w.env.git(&j, &["update-ref", name, &format!("{third}~1")]);
    assert_eq!(w.summaries("s1"), ["first 0", "first 1"]);
    assert!(!std::fs::read_to_string(w.cache().join("s1.full")).unwrap_or_default().contains("first 2"));
    // written on from there, longer than it was
    assert_eq!(w.summaries("s1").len(), 2);
    for n in 0..3 {
        w.record("s1", &format!("second {n}"));
    }
    assert_eq!(w.summaries("s1"), ["first 0", "first 1", "second 0", "second 1", "second 2"]);
    // the cache is of another history of the same length and longer
    let other = w.env.git(&j, &["rev-parse", name]);
    for to in [&third, &other, &third] {
        w.env.git(&j, &["update-ref", name, to]);
        w.summaries("s1");
    }

    // the remote's copy went another way: both are looked at, and a cache changes nothing
    w.env.git(&w.app, &["push", "-q", "origin", &format!("{other}:{name}")]);
    let prune = ["--json", "journal", "prune", "--dry-run", "--older-than", "0s"];
    let warm = w.text(&prune);
    let v: Value = serde_json::from_str(&warm).unwrap();
    // (what only this clone has of it was not sent: it stays)
    assert_eq!((&v["kept"][0]["events"], &v["kept"][0]["kind"]), (&json!(5), &json!("unsent")), "{v:#}");
    w.forget();
    assert_eq!(w.text(&prune), warm);
    assert_eq!(w.summaries("s1").len(), 3);
}

#[test]
fn a_damaged_cache_is_made_again() {
    let w = World::new("normal");
    for n in 0..3 {
        w.record("s1", &format!("step {n}"));
    }
    w.summaries("s1");
    let file = w.cache().join("s1.full");
    let good = std::fs::read(&file).unwrap();
    let text = String::from_utf8(good.clone()).unwrap();
    let bad: Vec<Vec<u8>> = vec![
        vec![],
        b"\n\n".to_vec(),
        good[..good.len() / 2].to_vec(),
        // still an event, with another text
        text.replacen("step 1", "stop 1", 1).into_bytes(),
        text.replacen("journal-cache 1", "journal-cache 9", 1).into_bytes(),
        vec![0xff; 100],
    ];
    for b in bad {
        std::fs::write(&file, &b).unwrap();
        assert_eq!(w.summaries("s1"), ["step 0", "step 1", "step 2"]);
        assert_eq!(std::fs::read(&file).unwrap(), good);
    }
    // no cache can be written: the answers stay
    w.forget();
    std::fs::write(w.cache(), "a file").unwrap();
    assert_eq!(w.summaries("s1").len(), 3);
}

#[cfg(unix)]
#[test]
fn only_the_owner_can_read_it_and_it_is_no_git_object() {
    use std::os::unix::fs::PermissionsExt;
    for mode in ["normal", "remote", "local"] {
        let w = World::new(mode);
        w.record("s1", "PROMPT-MARK");
        let objects = || w.env.git(&w.app, &["cat-file", "--batch-all-objects", "--batch-check"]);
        let before = objects();
        w.text(&["usage"]);
        w.text(&["search", "PROMPT-MARK"]);
        assert_eq!(objects(), before, "{mode}");
        if mode == "local" {
            assert!(!w.app.join(".git/spruce/journal-cache").exists());
            continue;
        }
        if mode == "remote" {
            assert!(!w.app.join(".git/spruce/journal-cache").exists(), "it is in the store of the journals");
        }
        assert_eq!(w.cached(), ["s1.full"], "{mode}");
        for (dir, file) in [("journal-cache", "s1.full"), ("search-cache", "s1.json")] {
            let dir = w.journals().join("spruce").join(dir);
            let bits = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((bits(&dir), bits(&dir.join(file))), (0o700, 0o600), "{mode}: {}", dir.display());
        }
    }
}

#[test]
fn a_prune_takes_the_cached_events_with_it() {
    for mode in ["normal", "remote"] {
        let w = World::new(mode);
        w.record("s1", "PROMPT-MARK");
        w.record("s2", "PROMPT-MARK");
        w.text(&["journal", "record", "--type", "message", "--session", "s2", "--keep", "--no-snapshot"]);
        w.text(&["usage"]);
        w.text(&["search", "PROMPT-MARK"]);
        assert_eq!(w.cached(), ["s1.full", "s2.full"]);
        // what a killed process left
        std::fs::write(w.cache().join("tmp-1-1"), "PROMPT-MARK").unwrap();
        w.text(&["journal", "prune", "--older-than", "0s"]);
        assert_eq!(w.cached(), ["s2.full"], "{mode}");
        assert!(!w.journals().join("spruce/search-cache/s1.json").exists(), "{mode}");
        // a journal that went another way is forgotten by the next command that reads them all
        w.env.git(&w.journals(), &["update-ref", "-d", "refs/spruce/journal/s2"]);
        w.text(&["usage"]);
        assert!(w.cached().is_empty(), "{mode}");
    }
}

#[test]
fn many_processes_at_once() {
    let w = World::new("normal");
    (0..4).for_each(|s| w.record(&format!("s{s}"), "step"));
    // readers and writers
    std::thread::scope(|t| {
        for s in 0..4 {
            let w = &w;
            t.spawn(move || (0..6).for_each(|n| w.record(&format!("s{s}"), &format!("more {n}"))));
            t.spawn(move || (0..6).for_each(|_| drop(w.text(&["usage"]))));
        }
    });
    for s in 0..4 {
        assert_eq!(w.summaries(&format!("s{s}")).len(), 7);
    }
    let now = ["--json", "journal", "stats", "--now", NOW];
    let warm = w.text(&now);
    w.forget();
    assert_eq!(w.text(&now), warm);

    // readers and a prune: whoever is last, nothing of the sessions stays
    for round in 0..4 {
        (0..4).for_each(|s| w.record(&format!("r{round}-{s}"), "PROMPT-MARK"));
        std::thread::scope(|t| {
            for _ in 0..6 {
                t.spawn(|| (0..3).for_each(|_| drop(w.cmd(&["usage"]).output().unwrap())));
            }
            t.spawn(|| w.text(&["journal", "prune", "--older-than", "0s"]));
        });
        assert!(w.cached().is_empty(), "{:?}", w.cached());
    }
}

#[test]
fn safe_mode_covers_it() {
    let token = ["gh", "p_Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4Zt8Qw2Lk9Xv4"].concat();
    let w = World::new("normal");
    let config = w.app.join(".git/spruce/config.toml");
    // recorded before safe mode, with no mask
    std::fs::write(&config, "[journal]\nredact = false\n").unwrap();
    w.record("bad", &token);
    w.record("good", "fine");
    let usage = w.text(&["usage"]);
    assert_eq!(w.cached(), ["bad.full", "good.full"]);
    let check = |args: &[&str]| -> (i32, Value) {
        let out = w.cmd(&[&["--json", "safe", "check"], args].concat()).output().unwrap();
        (out.status.code().unwrap(), serde_json::from_slice(&out.stdout).unwrap())
    };

    // with it on, a journal that may not be stored now gets no second copy, and is read all the same
    w.forget();
    std::fs::write(&config, "safe = true\n[journal]\nredact = false\n").unwrap();
    assert_eq!(w.text(&["usage"]), usage);
    assert_eq!(w.cached(), ["good.full"]);

    // the check of the history looks at what only the cache still has
    std::fs::write(&config, "[journal]\nredact = false\n").unwrap();
    w.text(&["usage"]);
    let (code, with_ref) = check(&["--history"]);
    assert_eq!(code, 1);
    let kept = std::fs::read(w.cache().join("bad.full")).unwrap();
    w.forget();
    assert_eq!(check(&["--history"]).1, with_ref, "the refs have it already: the cache adds nothing");
    w.env.git(&w.app, &["update-ref", "-d", "refs/spruce/journal/bad"]);
    assert_eq!(check(&["--history"]).0, 0);
    std::fs::create_dir_all(w.cache()).unwrap();
    for data in [&kept[..], &kept[..kept.len() - 1]] {
        std::fs::write(w.cache().join("bad.full"), data).unwrap();
        let (code, v) = check(&["--history"]);
        assert_eq!((code, v["safe"]["status"].as_str()), (1, Some("findings")), "{v:#}");
        assert!(!v.to_string().contains(&token) && v.to_string().contains("journal-cache/bad.full"), "{v:#}");
    }
}
