//! docs/privacy.md against what really leaves the clone: the task of an agent with every setting the page tells of, and a
//! look into the server afterwards.

use crate::doc::Doc;
use crate::github;
use crate::world::{Path, PathBuf, Value, World, json, put, read};
use std::io::Write;

const CATEGORIES: [&str; 6] = [
    "Code and history",
    "Task records",
    "Agent journals",
    "GitHub data",
    "What the agent sends to its provider",
    "The viewer on a phone",
];
const PARTS: [&str; 5] = ["What", "Who gets it", "When", "By default", "Restrict it"];

fn page() -> Doc {
    Doc::of("docs/privacy.md")
}

#[test]
fn each_kind_of_data_has_its_recipients_triggers_defaults_and_restrictions() {
    let d = page();
    let part = d.section("What can leave this computer");
    let kinds: Vec<&str> = part.lines().filter_map(|l| l.strip_prefix("### ")).take(CATEGORIES.len()).collect();
    assert_eq!(kinds, CATEGORIES);
    for c in CATEGORIES {
        let text = d.section(c);
        let told: Vec<&str> =
            text.lines().filter_map(|l| l.strip_prefix("- **")).map(|l| l.split("**").next().unwrap()).collect();
        assert_eq!(told, PARTS, "{c}");
        for item in text.split("\n- **") {
            let words = item.split_whitespace().count();
            assert!(words > 6 || item.trim().is_empty(), "{c}: too little is said: {item}");
        }
    }
    // the README says it before it has the agent started
    let readme = Doc::of("README.md").text;
    let at = |s: &str| readme.find(s).unwrap_or_else(|| panic!("no {s:?}"));
    assert!(at("### Before you start the agent: what leaves your computer") < at("<!-- quickstart: task -->"));
    assert!(at("](docs/privacy.md)") < at("<!-- quickstart: task -->"));
}

// ---- a task by an agent

const PROMPT: &str = "PROMPTTEXT say hello";

struct Case {
    w: World,
}

impl Case {
    fn new(private: bool, config: &str) -> Case {
        let mut w = World::empty();
        w.ok(&w.root, &["init", "--create-remote", "remote.git", "app"]);
        if private {
            let file = w.root.join("gitconfig");
            put(&file, &(read(&file) + &github::private_remotes(&w.root)));
        }
        // (also where nobody must ask it: the log shows that)
        let gh = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/bin/gh");
        std::os::unix::fs::symlink(gh, w.bin.join("gh")).unwrap();
        std::fs::create_dir(w.home.join(".gh")).unwrap();
        w.set("SPRUCE_AGENT", "");
        let c = Case { w };
        c.config(config);
        c
    }

    fn config(&self, text: &str) {
        put(&self.w.app.join(".git/spruce/config.toml"), text);
    }

    fn hook(&self, event: &str, mut data: Value) -> String {
        data["hook_event_name"] = json!(event);
        data["session_id"] = json!("s1");
        data["cwd"] = json!(self.w.app);
        let mut c = self.w.cmd(crate::world::SPRUCE, &self.w.app);
        c.args(["agent", "hook", "claude"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        let mut child = c.stderr(std::process::Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(data.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{event}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// One turn of an agent in the task `secret-plan`.
    fn turn(&self) {
        self.w.ok(&self.w.app, &["start", "--name", "secret-plan", "SUMMARYTEXT"]);
        self.hook("UserPromptSubmit", json!({ "prompt": PROMPT }));
        self.edit("code.txt", "CODETEXT\n");
        self.hook("Stop", json!({ "last_assistant_message": "REPLYTEXT done" }));
    }

    fn edit(&self, file: &str, text: &str) -> String {
        put(&self.w.app.join(file), text);
        let done = json!({ "tool_name": "Write", "tool_input": { "file_path": self.w.app.join(file), "content": text },
                           "tool_response": { "stdout": "OUTPUTTEXT" } });
        self.hook("PostToolUse", done)
    }

    fn land(&self) {
        self.w.ok(&self.w.app, &["review", "--comment", "REVIEWTEXT"]);
        self.w.ok(&self.w.app, &["finish", "--desc", "DESCRIPTIONTEXT"]);
        self.w.ok(&self.w.app, &["merge", "secret-plan"]);
    }

    fn server(&self) -> PathBuf {
        self.w.root.join("remote.git")
    }

    fn refs(&self, repo: &Path) -> Vec<String> {
        self.w.git(repo, &["for-each-ref", "--format=%(refname)"]).lines().map(String::from).collect()
    }

    /// Everything a repository holds, whatever ref leads to it.
    fn holds(&self, repo: &Path) -> String {
        let out = self.w.cmd("git", repo).args(["cat-file", "--batch-all-objects", "--batch"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// What `repo` has: code, records and journal in the words of the table.
    fn has(&self, repo: &Path) -> [&'static str; 3] {
        let (refs, all) = (self.refs(repo), self.holds(repo));
        let refs_in = |part: &str| refs.iter().any(|r| r.starts_with(part));
        let texts = ["PROMPTTEXT", "REPLYTEXT", "OUTPUTTEXT"].map(|t| all.contains(t));
        let code = if all.contains("CODETEXT") { "yes" } else { "no" };
        let journal = match (refs_in("refs/spruce/journal/"), refs_in("refs/spruce/journal-meta/")) {
            (true, false) => "in full",
            (false, true) => "steps without text",
            (false, false) => "no",
            both => panic!("{both:?}: {refs:?}"),
        };
        assert_eq!(texts, [journal == "in full"; 3], "{journal}: {refs:?}");
        let named = refs.iter().any(|r| r == "refs/spruce/branches/secret-plan");
        let records = match (refs_in("refs/spruce/branches/"), named) {
            (true, true) => "in full",
            (true, false) => "anonymous",
            _ => "no",
        };
        assert_eq!(all.contains("REVIEWTEXT"), records == "in full", "{refs:?}");
        [code, records, journal]
    }
}

/// `journal.push = "all"` as a config, `none` as an empty one.
fn config(told: &str, journal_repo: &Path) -> String {
    if told == "none" {
        return String::new();
    }
    let text = format!("{}\n", told.trim_matches('`'));
    assert!(text.contains(" = "), "no setting: {told}");
    let more = format!("journal.remote = \"{}\"\n", journal_repo.display());
    if text.contains("\"remote\"") { text + &more } else { text }
}

#[test]
fn the_table_of_settings_is_what_the_server_gets() {
    let text = page().section("Each setting, and what the server gets");
    let rows = Doc::table(text.split("<!-- privacy-table -->\n").nth(1).expect("the table"));
    let look = |row: &Vec<String>| {
        let [server, setting, code, records, journal] = row.as_slice() else { panic!("{row:?}") };
        let private = match server.as_str() {
            "public or unknown" => false,
            "private on github.com" => true,
            s => panic!("{s}"),
        };
        let c = Case::new(private, "");
        let own = c.w.root.join("journals.git");
        c.w.git(&c.w.root, &["init", "-q", "--bare", "journals.git"]);
        c.config(&config(setting, &own));
        c.turn();
        c.land();
        let (journal, there) = journal.split_once("; ").unwrap_or((journal, ""));
        assert_eq!(c.has(&c.server()), [code.as_str(), records, journal], "{server}, {setting}");
        let [_, _, in_own] = c.has(&own);
        let want = if there.is_empty() { "no" } else { "in full" };
        assert_eq!(in_own, want, "{setting}: the journal repository");
        assert!(there.is_empty() || there == "in full to the journal repository", "{there}");
        // the line about the id of the session, right after the table
        let main = c.w.git(&c.server(), &["log", "-1", "--format=%B", "main"]);
        let normal = !setting.contains("journal.mode");
        assert_eq!(main.contains("Spruce-Journal: "), normal, "{setting}: {main}");
        // only a server that is github.com is asked about, when records or journals are to go there, and nothing but that
        let asked = std::fs::read_to_string(c.w.home.join(".gh/log")).unwrap_or_default();
        assert_eq!(!asked.is_empty(), private && records != "no", "{setting}: {asked}");
        assert!(asked.lines().all(|l| l.starts_with("repo view github.com/fixture/")), "{asked}");
    };
    assert_eq!(rows.len(), 12);
    std::thread::scope(|s| rows.iter().for_each(|r| drop(s.spawn(|| look(r)))));
}

#[test]
fn a_setting_retracts_nothing_that_was_sent() {
    let c = Case::new(false, "journal.push = \"all\"\n");
    c.turn();
    assert_eq!(c.has(&c.server())[2], "in full");
    c.config("records = \"local\"\n[journal]\npush = \"none\"\n");
    c.edit("code.txt", "CODETEXT 2\n");
    c.hook("Stop", json!({ "last_assistant_message": "NEWREPLY" }));
    let all = c.holds(&c.server());
    assert!(all.contains("PROMPTTEXT") && !all.contains("NEWREPLY"), "what was there stays, nothing is added");
    assert!(c.refs(&c.server()).contains(&"refs/spruce/journal/s1".to_string()));
    // doctor names it and the command, and does not delete
    c.config("journal.push = \"none\"\n");
    let r = c.w.report(&c.w.app, &["--json", "doctor", "--fix"]);
    let p = r.find("publications", "").unwrap_or_else(|| panic!("{:#}", r.json));
    assert_eq!(p["severity"], "warning", "{p:#}");
    let said = p.to_string();
    let delete = "git push origin --delete ";
    assert!(said.contains(delete) && said.contains("refs/spruce/journal/s1"), "{p:#}");
    assert!(c.holds(&c.server()).contains("PROMPTTEXT"));
    c.w.git(&c.w.app, &["push", "-q", "origin", "--delete", "refs/spruce/journal/s1"]);
    assert_eq!(c.refs(&c.server()).iter().filter(|r| r.contains("/journal/")).count(), 0);
}

#[test]
fn what_restricts_code_and_journals_does_so() {
    // the end of a turn sends the code; without `checkpoint_on_stop` it does not
    for (config, sent) in [("", true), ("journal.checkpoint_on_stop = false\n", false)] {
        let c = Case::new(false, config);
        c.turn();
        assert_eq!(c.has(&c.server())[0] == "yes", sent, "{config}");
        assert_eq!(c.w.git(&c.w.app, &["status", "--short"]).is_empty(), sent, "{config}");
    }
    // nothing recorded at all
    let c = Case::new(true, "journal.enabled = false\n");
    c.turn();
    c.land();
    assert_eq!(c.has(&c.server()), ["yes", "in full", "no"]);
    assert!(!c.holds(&c.w.app).contains("PROMPTTEXT"));
    // a secret in the talk is masked, `.env` is in no snapshot, another file is there as it is; git that ignores a file
    // keeps it out of all
    let token = format!("ghp_{}", "Zt8Qw2Lk9Xv4Rb7Nc3Md6Hs1Jf5Pg0Ta2WuE");
    let c = Case::new(true, "");
    c.w.ok(&c.w.app, &["start", "--name", "t", "T"]);
    put(&c.w.app.join(".gitignore"), ".env\nignored.txt\n");
    put(&c.w.app.join(".env"), "ENVTEXT=1\n");
    put(&c.w.app.join("ignored.txt"), "IGNOREDTEXT\n");
    c.hook("UserPromptSubmit", json!({ "prompt": format!("use {token}") }));
    c.edit("code.txt", "UNCOMMITTEDTEXT\n");
    let all = c.holds(&c.w.app);
    assert!(!all.contains(&token) && !all.contains("ENVTEXT") && !all.contains("IGNOREDTEXT"));
    assert!(all.contains("UNCOMMITTEDTEXT") && all.contains("use "));
}

#[test]
fn locks_go_as_they_are_and_records_stay_when_told() {
    for (config, sent) in [("", true), ("records = \"local\"\n", false)] {
        let c = Case::new(false, config);
        c.w.ok(&c.w.app, &["start", "--name", "secret-plan", "T"]);
        c.w.ok(&c.w.app, &["lock", "logo.png", "--reason", "REASONTEXT"]);
        let all = c.holds(&c.server());
        for t in ["REASONTEXT", "logo.png", "secret-plan"] {
            assert_eq!(all.contains(t), sent, "{config}{t}");
        }
    }
}

#[test]
fn an_agent_is_told_of_a_conflict_unless_that_is_off() {
    // what the hook says goes to the model; settings about journals and records do not change that
    for (config, told) in [
        ("", true),
        ("records = \"local\"\n[journal]\nmode = \"local\"\n", true),
        ("journal.warn_conflicts = false\n", false),
    ] {
        let c = Case::new(false, config);
        let start = |name: &str| c.w.ok(&c.w.app, &["start", "--name", name, name]);
        start("base");
        put(&c.w.app.join("same.txt"), "0\n");
        c.w.ok(&c.w.app, &["finish"]);
        c.w.ok(&c.w.app, &["merge", "base"]);
        start("other-task");
        put(&c.w.app.join("same.txt"), "1\n");
        c.w.ok(&c.w.app, &["commit", "--push"]);
        c.w.ok(&c.w.app, &["switch", "--detach"]);
        start("mine");
        let said = c.edit("same.txt", "2\n");
        assert_eq!(said.contains("additionalContext") && said.contains("other-task"), told, "{config}: {said}");
    }
}
