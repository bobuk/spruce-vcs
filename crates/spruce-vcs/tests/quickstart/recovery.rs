//! docs/troubleshooting.md, played: each trouble is made in a repository of its own, what the page says one sees is
//! compared with what is said, its commands are run as they are, and its check has to come out as told. The network, the
//! disk and the key are made up here; nothing of the machine is touched.

use crate::doc::{Block, Doc, says};
use crate::world::{PathBuf, SECRET, World, put, read, real, write_program};
use std::process::Child;

const CASES: [(&str, &str); 6] = [
    ("conflict", "A merge conflict"),
    ("key", "A locked signing key"),
    ("network", "No network"),
    ("disk", "A full disk"),
    ("landing", "Undoing a landing"),
    ("step", "Stepping back in a task"),
];

fn page() -> Doc {
    Doc::of("docs/troubleshooting.md")
}

/// The blocks of one case, and which of them were used.
struct Case {
    w: World,
    blocks: Vec<(String, Block)>,
    left: Vec<String>,
}

impl Case {
    fn new(name: &str) -> Case {
        let of = |(id, b): (String, Block)| id.strip_prefix(&format!("{name} ")).map(|part| (part.to_string(), b));
        let blocks: Vec<_> = page().marked("recovery").into_iter().filter_map(of).collect();
        let left = blocks.iter().map(|(id, _)| id.clone()).collect();
        Case { w: World::new(), blocks, left }
    }

    fn block(&mut self, part: &str, lang: &str) -> String {
        let b = &self.blocks.iter().find(|(id, _)| id == part).unwrap_or_else(|| panic!("no block {part}")).1;
        assert_eq!(b.lang, lang, "{part}");
        self.left.retain(|l| l != part);
        b.text.clone()
    }

    /// Run the commands of a block as they are; what they said.
    fn run(&mut self, part: &str) -> String {
        let script = self.block(part, "sh");
        let (code, said) = self.sh(&script);
        assert_eq!(code, 0, "{part}: {said}");
        said
    }

    fn sh(&self, script: &str) -> (i32, String) {
        let out = self.w.cmd("sh", &self.w.app).args(["-ec", script]).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
    }

    /// What was said has the text of a block.
    fn told(&mut self, part: &str, said: &str) {
        let want = self.block(part, "text");
        says(said, &want).unwrap_or_else(|e| panic!("{part}: {e}"));
    }

    /// What the page quotes of doctor is in its report now, with these exit code.
    fn doctor(&mut self, part: &str, code: i32) {
        let r = self.w.doctor();
        self.told(part, &r.text);
        assert_eq!(r.code, code, "{}", r.text);
    }

    fn end(self) -> World {
        assert!(self.left.is_empty(), "blocks nobody ran or compared: {:?}", self.left);
        self.w
    }

    fn write(&self, file: &str, text: &str) {
        put(&self.w.app.join(file), text);
    }

    fn file(&self, file: &str) -> String {
        read(&self.w.app.join(file))
    }

    fn start(&self, name: &str) {
        self.w.ok(&self.w.app, &["start", "--name", name, &format!("Task {name}")]);
    }

    /// A task that lands with this content of `greeting.txt`.
    fn land(&self, name: &str, text: &str) {
        self.start(name);
        self.write("greeting.txt", text);
        self.w.ok(&self.w.app, &["finish"]);
        self.w.ok(&self.w.app, &["merge", name]);
    }

    fn on_main(&self, file: &str) -> String {
        self.w.git(&self.w.root.join("r.git"), &["show", &format!("main:{file}")])
    }
}

#[test]
fn each_case_has_a_symptom_diagnostics_steps_and_a_check() {
    let d = page();
    let table = Doc::table(&d.text);
    let links = |title: &str| format!("(#{})", title.to_lowercase().replace(' ', "-"));
    for (name, title) in CASES {
        let text = d.section(title);
        let mut at = 0;
        for part in ["**You see**", "**Doctor**", "**Recover.**", "**Check**"] {
            let found =
                text[at..].find(&format!("\n{part}")).unwrap_or_else(|| panic!("{title}: no {part}, or too early"));
            at += found + 1;
        }
        let ids: Vec<String> = d.marked("recovery").into_iter().map(|(id, _)| id).collect();
        for part in ["symptom", "doctor", "check", "result"] {
            assert!(ids.contains(&format!("{name} {part}")), "{title}: no block `{name} {part}`");
        }
        assert!(table.iter().any(|r| r[1].contains(&links(title))), "{title} is not in the table");
    }
    let known = |id: &str| CASES.iter().any(|(n, _)| id.starts_with(&format!("{n} ")));
    assert!(d.marked("recovery").iter().all(|(id, _)| known(id)));
    // every block of commands is one that is run
    let blocks = d.blocks();
    let loose: Vec<_> = blocks.iter().filter(|b| b.mark.is_none()).collect();
    assert!(loose.is_empty(), "{loose:?}");
}

#[test]
fn a_merge_conflict() {
    let mut c = Case::new("conflict");
    c.land("base", "hello\n");
    c.start("mine");
    c.write("greeting.txt", "hello world\n");
    c.w.ok(&c.w.app, &["finish"]);
    c.w.ok(&c.w.app, &["switch", "--detach"]);
    c.land("other", "good morning\n");
    let (code, said) = c.sh("spruce merge mine");
    assert_eq!(code, 5, "{said}");
    c.told("symptom-merge", &said);
    c.w.ok(&c.w.app, &["switch", "mine"]);

    let said = c.run("look");
    c.told("symptom", &said);
    assert!(said.contains("task mine") && said.contains("task other"), "both sides are named: {said}");
    assert!(c.sh("spruce conflict status").1.contains("no conflicts"), "as the page says");
    let (code, said) = c.sh("spruce finish");
    assert_eq!(code, 5, "{said}");
    c.doctor("doctor", 0);
    assert!(c.file("greeting.txt").contains("<<<<<<<"));
    // still there: the page says to edit first
    assert_ne!(c.sh("spruce resolve greeting.txt").0, 0);
    c.write("greeting.txt", "good morning, world\n");
    c.run("fix");
    let said = c.run("check");
    c.told("result", &said);
    assert!(!said.contains("conflicted"), "{said}");
    assert_eq!(c.on_main("greeting.txt"), "good morning", "nothing of it was on main so far");
    c.w.ok(&c.w.app, &["merge", "mine"]);
    assert_eq!(c.on_main("greeting.txt"), "good morning, world");
    c.end();
}

/// An `ssh-agent` of the test's own, stopped with it.
struct KeyAgent(Child, PathBuf, #[allow(dead_code)] tempfile::TempDir);

impl KeyAgent {
    fn start() -> KeyAgent {
        // (the path of a socket has to be short)
        let dir = tempfile::Builder::new().prefix("qs").tempdir_in("/tmp").unwrap();
        let socket = dir.path().join("a");
        let mut c = std::process::Command::new(real("ssh-agent"));
        let child = c.arg("-D").arg("-a").arg(&socket).stdout(std::process::Stdio::null()).spawn().unwrap();
        for _ in 0..500 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        KeyAgent(child, socket, dir)
    }
}

impl Drop for KeyAgent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_locked_signing_key() {
    let mut c = Case::new("key");
    for tool in ["ssh-keygen", "ssh-add"] {
        std::os::unix::fs::symlink(real(tool), c.w.bin.join(tool)).unwrap();
    }
    // a key made here and now, with a passphrase nobody types; doctor must not tell it (`World` looks)
    let key = c.w.home.join(".ssh/id_ed25519");
    std::fs::create_dir(c.w.home.join(".ssh")).unwrap();
    crate::world::mode(&c.w.home.join(".ssh"), 0o700);
    let mut keygen = c.w.cmd("ssh-keygen", &c.w.home);
    keygen.args(["-q", "-t", "ed25519", "-C", "made up", "-N", SECRET, "-f"]).arg(&key);
    assert!(keygen.status().unwrap().success());
    let agent = KeyAgent::start();
    c.w.set("SSH_AUTH_SOCK", agent.1.to_str().unwrap());
    // nobody answers: no terminal, and not that of whoever runs the tests
    let nobody = c.w.root.join("nobody");
    write_program(&nobody, "exit 1");
    c.w.set("SSH_ASKPASS", nobody.to_str().unwrap());
    c.w.set("SSH_ASKPASS_REQUIRE", "force");
    let public = format!("{}.pub", key.display());
    for (k, v) in [("commit.gpgsign", "true"), ("gpg.format", "ssh"), ("user.signingkey", public.as_str())] {
        c.w.git(&c.w.app, &["config", k, v]);
    }
    c.start("one");
    c.write("greeting.txt", "hello\n");
    let (code, said) = c.sh("spruce commit");
    assert_eq!(code, 1, "{said}");
    c.told("symptom", &said);
    assert_ne!(c.sh("spruce commit --no-verify").0, 0, "as the page says");
    c.doctor("doctor", 0);
    let r = c.w.doctor();
    assert_eq!(r.commands("signing", "repository"), [format!("ssh-add {}", key.display())], "that of the page");
    assert_eq!(c.file("greeting.txt"), "hello\n", "nothing is lost");

    let owner = c.w.root.join("owner");
    write_program(&owner, &format!("echo {SECRET}"));
    c.w.set("SSH_ASKPASS", owner.to_str().unwrap());
    c.run("fix");
    let said = c.run("check");
    c.told("result", &said);
    c.w.ok(&c.w.app, &["finish"]);
    c.w.ok(&c.w.app, &["merge", "one"]);
    let main = c.w.git(&c.w.root.join("r.git"), &["cat-file", "commit", "main"]);
    assert!(!main.contains("gpgsig"), "as the page says: {main}");
    // so when the policy names this very key, verify misses it on what `spruce merge` lands from then on
    let print = c.w.cmd("ssh-keygen", &c.w.home).args(["-l", "-f", &public]).output().unwrap();
    let print = String::from_utf8(print.stdout).unwrap().split(' ').nth(1).unwrap().to_string();
    let me = format!("[[people]]\nname = \"Tester\"\nemail = \"t@example.com\"\nsigning_key = \"{print}\"\n");
    c.start("keys");
    c.write(".spruce/people.toml", &me);
    c.w.ok(&c.w.app, &["finish"]);
    c.w.ok(&c.w.app, &["merge", "keys"]);
    assert_eq!(c.w.ok(&c.w.app, &["verify"])["violations"], 0, "it counts from the next landing on");
    c.land("two", "hello again\n");
    let (code, said) = c.sh("spruce verify");
    assert_eq!((code, said.matches("signature_").count()), (1, 1), "{said}");
    assert!(said.contains("Task two") && said.contains("signature_missing: not signed"), "as the page says: {said}");
    c.end();
}

#[test]
fn no_network() {
    let mut c = Case::new("network");
    let down = c.w.root.join("down");
    // `git@git.example.com:<path>` is that path here, while the network is up
    let ssh = format!(
        "[ ! -e '{}' ] || {{ echo 'ssh: Could not resolve hostname git.example.com: Name or service not known' >&2; exit 255; }}\n\
         for last; do :; done\nexec sh -c \"$last\"",
        down.display()
    );
    c.w.fake("ssh", &ssh);
    for tool in ["git-upload-pack", "git-receive-pack"] {
        c.w.fake(tool, &format!("exec git {} \"$@\"", tool.trim_start_matches("git-")));
    }
    let config = c.w.root.join("gitconfig");
    put(&config, &(read(&config) + "[ssh]\n\tvariant = simple\n"));
    let url = format!("git@git.example.com:{}", c.w.root.join("r.git").display());
    c.w.git(&c.w.app, &["remote", "set-url", "origin", &url]);
    c.start("one");
    c.write("greeting.txt", "hello\n");
    put(&down, "");
    let said = c.run("offline");
    assert!(said.contains("checkpoint ") && said.contains("unpushed"), "{said}");
    for command in ["spruce push", "spruce finish", "spruce merge one"] {
        let (code, said) = c.sh(command);
        assert_eq!(code, 6, "{command}: {said}");
        if command == "spruce finish" {
            c.told("symptom", &said);
        }
    }
    c.doctor("doctor", 6);
    let main = c.w.git(&c.w.root.join("r.git"), &["rev-list", "--count", "main"]);
    // a task begun meanwhile is published later
    c.w.ok(&c.w.app, &["start", "--name", "two", "Two"]);
    c.w.ok(&c.w.app, &["switch", "one"]);
    std::fs::remove_file(&down).unwrap();
    c.run("fix");
    let said = c.run("check");
    c.told("result", &said);
    assert!(!said.contains("unpushed"), "{said}");
    assert_eq!(c.w.git(&c.w.root.join("r.git"), &["rev-list", "--count", "main"]), main, "nothing landed half");
    c.w.ok(&c.w.app, &["switch", "two"]);
    c.w.ok(&c.w.app, &["push"]);
    c.w.git(&c.w.root.join("r.git"), &["rev-parse", "--verify", "two"]);
    c.end();
}

#[test]
fn a_full_disk() {
    let mut c = Case::new("disk");
    c.start("one");
    c.write("greeting.txt", "hello\n");
    // git and the journal find no room, and doctor none on their disk
    let git = c.w.bin.join("git").canonicalize().unwrap();
    let full = c.w.root.join("full");
    put(&full, "");
    let script = format!(
        "[ \"$1\" != --exec-path ] || {{ echo '{}'; exit; }}\nunset GIT_EXEC_PATH\ncase \" $* \" in *' commit '*) \
         [ ! -e '{}' ] || {{ echo 'error: unable to write file: No space left on device' >&2; exit 128; }};;\nesac\n\
         exec '{}' \"$@\"",
        c.w.bin.display(),
        full.display(),
        git.display()
    );
    c.w.fake("git", &script);
    let patient = crate::world::PATIENT;
    c.w.set("SPRUCE_TEST_DOCTOR", format!("{patient};space.git=0;space.journal=0"));
    c.w.set("SPRUCE_TEST_JOURNAL", "publish=enospc");
    let record = "spruce journal record --type tool --session s1 --summary 'write greeting'";
    let (code, said) = c.sh(record);
    assert_eq!(code, 0, "the agent goes on: {said}");
    c.told("symptom", &said);
    let (code, said) = c.sh("spruce commit");
    assert!(code != 0 && said.contains("No space left on device"), "{code}: {said}");
    c.doctor("doctor", 1);
    c.run("look");
    assert_eq!(c.file("greeting.txt"), "hello\n");

    std::fs::remove_file(&full).unwrap();
    c.w.set("SPRUCE_TEST_DOCTOR", patient);
    c.w.set("SPRUCE_TEST_JOURNAL", "");
    let said = c.run("fix");
    assert!(said.contains("checkpoint ") && said.contains("write greeting"), "{said}");
    let said = c.run("check");
    c.told("result", &said);
    c.end();
}

#[test]
fn undoing_a_landing() {
    let mut c = Case::new("landing");
    c.land("base", "hello\n");
    c.land("shout", "HELLO\n");
    c.w.ok(&c.w.app, &["switch", "--detach"]);
    let said = c.sh("spruce log").1;
    c.told("symptom", &said);
    c.doctor("doctor", 0);
    let said = c.run("fix");
    assert!(said.contains("+hello") && said.contains("-HELLO"), "{said}");
    assert_eq!(c.on_main("greeting.txt"), "HELLO", "nothing has landed yet");
    c.run("land");
    let said = c.run("check");
    c.told("result", &said);

    // later work on the same lines
    c.land("later", "hello, later\n");
    c.land("last", "hello, last\n");
    let (code, said) = c.sh("spruce revert later");
    assert_eq!(code, 5, "{said}");
    assert!(c.sh("spruce conflict status").1.contains("greeting.txt"));
    c.write("greeting.txt", "hello\n");
    c.w.ok(&c.w.app, &["commit"]);
    c.w.ok(&c.w.app, &["finish"]);
    c.w.ok(&c.w.app, &["close", "revert-later"]);
    assert_eq!(c.on_main("greeting.txt"), "hello, last", "dropped");
    c.end();
}

/// Three steps of an agent in the task `one`: a greeting, a wrong change of it, another file.
fn three_steps(c: &Case) {
    c.start("one");
    let step = |file: &str, text: &str, summary: &str| {
        c.write(file, text);
        c.w.ok(&c.w.app, &["journal", "record", "--type", "tool", "--session", "s1", "--summary", summary]);
    };
    step("greeting.txt", "hello\n", "write greeting");
    step("greeting.txt", "HELLO\n", "shout");
    step("farewell.txt", "bye\n", "write farewell");
}

#[test]
fn stepping_back_in_a_task() {
    let mut c = Case::new("step");
    three_steps(&c);
    let main = c.w.git(&c.w.root.join("r.git"), &["for-each-ref"]);
    let said = c.sh("spruce journal").1;
    c.told("symptom", &said);
    c.doctor("doctor", 0);
    let said = c.run("undo");
    assert_eq!((c.file("greeting.txt"), c.file("farewell.txt")), ("hello\n".into(), "bye\n".into()), "{said}");
    c.write("mine.txt", "my own\n");
    let said = c.run("restore");
    assert_eq!(c.file("greeting.txt"), "hello\n");
    assert!(!c.w.app.join("farewell.txt").exists() && !c.w.app.join("mine.txt").exists(), "all that came after");
    assert_eq!(c.w.git(&c.w.root.join("r.git"), &["for-each-ref"]), main, "nothing on the server");
    // and the command it prints takes that back
    let back = said.lines().filter_map(|l| l.split_once("→ ")).find(|l| l.1.ends_with("# undo")).unwrap().1;
    assert!(back.starts_with("spruce restore --step "), "{back}");
    assert_eq!(c.sh(back).0, 0);
    assert_eq!((c.file("farewell.txt"), c.file("mine.txt")), ("bye\n".into(), "my own\n".into()));
    c.w.ok(&c.w.app, &["restore", "--step", "1"]);
    let said = c.run("check");
    c.told("result", &said);
    c.end();
}

// ---- the table "Four ways to undo"

#[test]
fn the_table_has_the_four_commands() {
    let rows = Doc::table(&page().section("Four ways to undo"));
    let first: Vec<&str> = rows.iter().map(|r| r[0].as_str()).collect();
    assert_eq!(
        first,
        ["`spruce revert TASK`", "`spruce undo --step N`", "`spruce restore --step N`", "`spruce op undo`"]
    );
    assert!(rows.iter().all(|r| r.len() == 4 && r.iter().all(|c| !c.is_empty())));
}

#[test]
fn revert_takes_uncommitted_changes_along() {
    let c = Case::new("landing");
    c.land("base", "hello\n");
    c.land("shout", "HELLO\n");
    c.write("mine.txt", "my own\n");
    c.w.ok(&c.w.app, &["revert", "shout"]);
    let shown = c.sh("spruce diff --branch").1;
    assert!(shown.contains("mine.txt"), "{shown}");
}

#[test]
fn restoring_a_step_deletes_what_the_journal_never_keeps() {
    let c = Case::new("step");
    three_steps(&c);
    let session = |c: &Case| c.w.ok(&c.w.app, &["journal"]).to_string();
    c.write(".env", "TOKEN=1\n");
    c.write("notes.txt", "mine\n");
    c.w.ok(&c.w.app, &["restore", "--step", "1"]);
    assert!(!c.w.app.join(".env").exists() && !c.w.app.join("notes.txt").exists(), "{}", session(&c));
    c.w.ok(&c.w.app, &["restore", "--step", "4"]);
    assert_eq!(c.file("notes.txt"), "mine\n");
    assert!(!c.w.app.join(".env").exists(), "nobody has a copy");
    // one that git ignores stays where it is
    let c = Case::new("step");
    put(&c.w.app.join(".git/info/exclude"), ".env\n");
    three_steps(&c);
    c.write(".env", "TOKEN=1\n");
    c.w.ok(&c.w.app, &["restore", "--step", "1"]);
    assert_eq!(c.file(".env"), "TOKEN=1\n");
}

#[test]
fn restoring_a_path_loses_its_changes() {
    let c = Case::new("landing");
    c.land("base", "hello\n");
    c.start("one");
    c.write("greeting.txt", "UNSAVEDTEXT\n");
    c.w.ok(&c.w.app, &["restore", "greeting.txt"]);
    assert_eq!(c.file("greeting.txt"), "hello\n");
    let all = c.w.cmd("git", &c.w.app).args(["cat-file", "--batch-all-objects", "--batch"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&all.stdout).contains("UNSAVEDTEXT"));
}

#[test]
fn op_undo_takes_back_the_last_command() {
    let c = Case::new("landing");
    let server = c.w.root.join("r.git");
    let has =
        |b: &str| c.w.cmd("git", &server).args(["rev-parse", "-q", "--verify", b]).output().unwrap().status.success();
    let undo = || c.w.ok(&c.w.app, &["op", "undo"]);
    // a commit, with its files, and again
    c.land("base", "hello\n");
    c.start("one");
    c.write("new.txt", "new\n");
    c.w.ok(&c.w.app, &["commit"]);
    undo();
    assert!(!c.w.app.join("new.txt").exists());
    let last = c.w.ok(&c.w.app, &["op", "log"])["ops"][0]["seq"].clone();
    c.w.ok(&c.w.app, &["op", "undo", &last.to_string()]);
    assert_eq!(c.file("new.txt"), "new\n");
    // a start, here and on the server
    c.w.ok(&c.w.app, &["switch", "--detach"]);
    c.start("two");
    assert!(has("two"));
    undo();
    assert!(!has("two") && c.w.git(&c.w.app, &["branch", "--list", "two"]).is_empty());
    // a landing: the opposite lands at once, and the task is open again
    c.land("shout", "HELLO\n");
    let v = undo();
    assert_eq!(c.on_main("greeting.txt"), "hello", "{v:#}");
    assert_eq!(c.w.ok(&c.w.app, &["branch", "show", "shout"])["status"], "open");
    // not over what moved since
    c.w.ok(&c.w.app, &["switch", "one"]);
    c.write("new.txt", "newer\n");
    c.w.ok(&c.w.app, &["commit"]);
    let n = c.w.ok(&c.w.app, &["op", "log"])["ops"][0]["seq"].to_string();
    c.write("new.txt", "newest\n");
    c.w.ok(&c.w.app, &["commit"]);
    let out = c.w.spruce(&c.w.app, &["--json", "op", "undo", &n]);
    assert_eq!(out.status.code(), Some(5), "{}", String::from_utf8_lossy(&out.stdout));
}
