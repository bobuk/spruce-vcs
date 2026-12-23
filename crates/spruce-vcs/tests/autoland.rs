//! Landings by an agent from the command line, and the installed instructions followed by a made-up agent: it reads the
//! steps and the rules out of the SKILL.md that `spruce agent install` wrote and runs them against the real CLI, with
//! checks, fixes and failures the test decides.

mod common;
#[path = "doctor/world.rs"]
mod world;
use common::Env;
use common::json as j;
use std::cell::RefCell;
use world::{Path, PathBuf, Value, World, put, read, write_program};

const EMAIL: &str = "claude@agents.example";
const AGENT: &str = "Claude <claude@agents.example>";
const SPONSOR: &str = "Ann <ann@example.com>";
const PEOPLE: &str = "[[people]]\nname = \"Tester\"\nemail = \"t@example.com\"\n\n\
     [[people]]\nname = \"Ann\"\nemail = \"ann@example.com\"\n\n\
     [[people]]\nname = \"Claude\"\nemail = \"claude@agents.example\"\nrole = \"agent\"\non_behalf_of = \"ann@example.com\"\n";

/// A project in `app` (remote `remote.git`), where a person landed `line` for `agent = true` and these people.
fn project(line: &str, people: &str) -> World {
    let w = World::empty();
    w.ok(&w.root, &["init", "--create-remote", "remote.git", "app"]);
    set_up(&w, &w.app, line, people);
    w
}

/// The remote is a private repository on GitHub from now on, as far as spruce can tell: records go there as they are.
/// Without this it is a folder, which gets anonymous copies.
fn make_private(w: &World) {
    let file = w.root.join("gitconfig");
    put(&file, &(read(&file) + &common::github::private_remotes(&w.root)));
    let gh = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/bin/gh");
    std::os::unix::fs::symlink(gh, w.bin.join("gh")).unwrap();
}

fn set_up(w: &World, dir: &Path, line: &str, people: &str) {
    let file = dir.join(".spruce/config.toml");
    let text = read(&file);
    assert!(text.contains("\nagent = true "), "a new project has it: {text}");
    w.ok(dir, &["start", "--name", "rules", "Rules"]);
    put(&file, &text.replace("\nagent = true ", &format!("\n{line} ")));
    if !people.is_empty() {
        put(&dir.join(".spruce/people.toml"), people);
    }
    let same = line == "agent = true" && people.is_empty();
    if same {
        w.ok(dir, &["close", "rules", "--reason", "nothing"]);
    } else {
        w.ok(dir, &["finish"]);
        w.ok(dir, &["merge", "rules"]);
    }
    w.ok(dir, &["switch", "--detach"]);
}

fn start(w: &World, name: &str) {
    w.ok(&w.app, &["start", "--name", name, &format!("Task {name}")]);
    put(&w.app.join(format!("{name}.txt")), "1\n");
}

/// A task that is ready; its head.
fn task(w: &World, name: &str) -> String {
    start(w, name);
    w.ok(&w.app, &["finish"])["head"].as_str().unwrap().into()
}

/// spruce as someone else: exit code and JSON.
fn by(w: &World, dir: &Path, who: &str, args: &[&str]) -> (i32, Value) {
    let mut c = w.cmd(world::SPRUCE, dir);
    c.arg("--json").args(args).env("GIT_CONFIG_COUNT", "2");
    c.env("GIT_CONFIG_KEY_0", "user.name").env("GIT_CONFIG_VALUE_0", who);
    c.env("GIT_CONFIG_KEY_1", "user.email").env("GIT_CONFIG_VALUE_1", format!("{}@example.com", who.to_lowercase()));
    out(c.output().unwrap())
}

fn out(o: std::process::Output) -> (i32, Value) {
    (o.status.code().unwrap(), serde_json::from_slice(&o.stdout).unwrap_or(Value::Null))
}

fn run(w: &World, args: &[&str]) -> (i32, Value) {
    out(w.spruce(&w.app, &[&["--json"], args].concat()))
}

fn text(w: &World, args: &[&str]) -> String {
    let o = w.spruce(&w.app, args);
    String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()
}

fn remote_main(w: &World) -> String {
    w.git(&w.root.join("remote.git"), &["rev-parse", "main"])
}

/// How many commits are on the remote's main.
fn landings(w: &World) -> usize {
    w.git(&w.root.join("remote.git"), &["rev-list", "--count", "main"]).parse().unwrap()
}

fn state(w: &World, name: &str) -> Value {
    w.ok(&w.app, &["branch", "show", name])["status"].clone()
}

/// `args` end with `code` and error `kind`; main stays, `name` stays open.
fn refused(w: &World, name: &str, args: &[&str], code: i32, kind: &str) -> Value {
    let main = remote_main(w);
    let (c, v) = run(w, args);
    assert_eq!((c, &v["error"]["kind"]), (code, &j!(kind)), "{args:?}: {v:#}");
    assert_eq!((remote_main(w), state(w, name)), (main, j!("open")), "{args:?}");
    v
}

// ---- the command line

/// What `status` and `init` tell where main has `line` and these people, and that a landing goes by the same: `reason`
/// (`""`: none) is what is in an agent's way.
fn status_tells(line: &str, people: &str, (mode, setting, reason): (&str, Value, &str), says: &str) {
    let reason = if reason.is_empty() { Value::Null } else { j!(reason) };
    let w = project(line, people);
    let head = task(&w, "t1");
    let v = w.ok(&w.app, &["status"]);
    let l = &v["landing"];
    assert_eq!((&l["mode"], &l["setting"], &l["reason"]), (&j!(mode), &setting, &reason), "{l:#}");
    assert_eq!(l["eligible"], j!(reason.is_null()));
    assert_eq!(l["blockers"].as_array().unwrap().len(), usize::from(!reason.is_null()));
    assert_eq!(l["agents"].as_array().unwrap().len(), usize::from(!people.is_empty()));
    let said = text(&w, &["status"]);
    assert!(said.contains(says), "{said}");
    assert_eq!(said.contains("To let agents land"), line == "#", "only where nobody decided yet: {said}");
    // the hint is what may be run
    let next = v["recommended_next_commands"].to_string();
    let agents = format!("spruce merge t1 --agent {EMAIL} --head {head}");
    assert_eq!(next.contains(&agents), reason.is_null(), "{next}");
    assert_eq!(next.contains("spruce merge t1   # usually done by a human"), !reason.is_null(), "{next}");
    // once more over it: what the project says stays
    let (file, main) = (read(&w.app.join(".spruce/config.toml")), remote_main(&w));
    let again = w.ok(&w.app, &["init"]);
    assert_eq!((&again["landing"]["mode"], read(&w.app.join(".spruce/config.toml"))), (&j!(mode), file));
    assert_eq!(remote_main(&w), main);
    // and a landing goes by the same
    let args = ["merge", "t1", "--agent", EMAIL, "--head", &head];
    match reason.as_str() {
        None => assert_eq!(w.ok(&w.app, &args)["agent_landing"]["sponsor"], SPONSOR),
        Some(kind) => {
            let v = refused(&w, "t1", &args, 9, "merge_policy");
            assert_eq!(v["blockers"][0]["kind"], kind, "{v:#}");
            assert_eq!(v["recommended_next_commands"], j!(["spruce merge t1   # by a person"]));
            w.ok(&w.app, &["merge", "t1"]);
        }
    }
}

#[test]
fn status_where_agents_may_land() {
    let says = "landing: agent (Claude <claude@agents.example> for Ann";
    status_tells("agent = true", PEOPLE, ("agent", j!(true), ""), says);
}

#[test]
fn status_where_nobody_is_registered() {
    status_tells("agent = true", "", ("agent", j!(true), "agent_not_registered"), "blocked: no agent is registered");
}

#[test]
fn status_where_a_person_said_no() {
    let says = "landing: manual; people land here, not";
    status_tells("agent = false", PEOPLE, ("manual", j!(false), "agent_landing_off"), says);
}

#[test]
fn status_where_nobody_decided_yet() {
    let says = "To let agents land verified work, a person lands";
    status_tells("#", PEOPLE, ("manual", Value::Null, "agent_landing_off"), says);
}

#[test]
fn a_landing_from_the_command_line() {
    let w = project("agent = true", PEOPLE);
    let head = task(&w, "t1");
    let n = landings(&w);
    let land = ["merge", "t1", "--agent", EMAIL, "--head", &head];
    let v = w.ok(&w.app, &[&land[..], &["--dry-run"]].concat());
    let who = j!({ "method": "agent", "agent": AGENT, "sponsor": SPONSOR });
    assert_eq!((&v["mergeable"], &v["agent_landing"], landings(&w)), (&j!(true), &who, n));
    refused(&w, "t1", &["merge", "t1", "--agent", EMAIL, "--override", "now"], 2, "agent_override");
    refused(&w, "t1", &["merge", "t1", "--agent", EMAIL, "--stack", "--override", "now"], 2, "agent_override");
    refused(&w, "t1", &["merge", "t1", "--agent", EMAIL, "--head", &remote_main(&w)], 5, "head_moved");
    for bad in [&["merge", "t1", "--head", &head][..], &[&land[..], &["--stack"]].concat()] {
        assert_eq!(w.spruce(&w.app, bad).status.code(), Some(2), "{bad:?}");
    }
    assert_eq!(landings(&w), n);
    let v = w.ok(&w.app, &land);
    let commit = v["commit"].as_str().unwrap().to_string();
    assert_eq!((remote_main(&w), landings(&w), &v["head"]), (commit.clone(), n + 1, &j!(head)));
    let shown = w.ok(&w.app, &["branch", "show", "t1"]);
    assert_eq!((&shown["merged_by"], &shown["agent_landing"]), (&j!(AGENT), &who));
    let said = w.git(&w.app, &["log", "-1", "--format=%an|%cn|%B", &commit]);
    assert!(said.contains(&format!("Spruce-Merged-By: {AGENT}\nSpruce-Landed-Via: agent\nSpruce-Sponsor: {SPONSOR}")));
    // verify, for programs and for people
    let v = w.ok(&w.app, &["verify"]);
    let l = &v["landings"][0];
    assert_eq!((&l["landed_via"], &l["sponsor"], &l["role"]), (&j!("agent"), &j!(SPONSOR), &j!("agent")));
    assert_eq!(v["violations"], 0);
    assert!(v["landings"][1]["landed_via"].is_null() && v["landings"][1]["sponsor"].is_null());
    assert!(text(&w, &["verify"]).contains(&format!("[via agent, sponsor {SPONSOR}]")));
    let v = refused_merged(&w, &land);
    assert_eq!((&v["merged_as"], landings(&w)), (&j!(commit), n + 1), "{v:#}");
    // undone like any other task, and that lands nothing by itself
    let v = w.ok(&w.app, &["revert", "t1"]);
    assert_eq!((landings(&w), &v["ok"]), (n + 1, &j!(true)));
    let head = w.ok(&w.app, &["finish"])["head"].as_str().unwrap().to_string();
    let name = w.ok(&w.app, &["status"])["branch"].as_str().unwrap().to_string();
    w.ok(&w.app, &["merge", &name, "--agent", EMAIL, "--head", &head]);
    assert!(!w.app.join("t1.txt").exists());
}

fn refused_merged(w: &World, args: &[&str]) -> Value {
    let (code, v) = run(w, args);
    assert_eq!((code != 0, &v["error"]["kind"]), (true, &j!("already_merged")), "{v:#}");
    v
}

/// In a project `spruce init` just made, by an agent that lets itself in through its clone's own people file.
#[test]
fn an_agent_that_registers_itself_does_not_pass_verify() {
    let w = project("agent = true", "");
    let local = w.app.join(".git/spruce/people.toml");
    put(&local, PEOPLE);
    start(&w, "own");
    put(&w.app.join(".spruce/people.toml"), PEOPLE);
    w.ok(&w.app, &["finish"]);
    let own = w.ok(&w.app, &["merge", "own", "--agent", EMAIL])["commit"].clone();
    std::fs::remove_file(&local).unwrap();
    let (code, v) = run(&w, &["verify"]);
    let l = &v["landings"][0];
    assert_eq!((code, &v["violations"], &l["commit"]), (1, &j!(1), &own), "{v:#}");
    assert_eq!((&l["violations"][0]["kind"], &l["judged_by"]), (&j!("unknown_lander"), &Value::Null), "{l:#}");
    assert_eq!((&l["merged_by"], &l["landed_via"], &l["sponsor"]), (&j!(AGENT), &j!("agent"), &j!(SPONSOR)));
    assert_eq!(l["policy_change"]["trusted"], false);
    let said = text(&w, &["verify"]);
    for part in [&format!("[via agent, sponsor {SPONSOR}]"), "unknown_lander", "policy_not_trusted"] {
        assert!(said.contains(part), "{part}: {said}");
    }
}

#[test]
fn others_see_who_landed_only_where_records_are_private() {
    for private in [true, false] {
        let w = project("agent = true", PEOPLE);
        if private {
            make_private(&w);
        }
        let head = task(&w, "t1");
        let land = ["merge", "t1", "--agent", EMAIL, "--head", &head];
        let v = w.ok(&w.app, &[&land[..], &["--dry-run"]].concat());
        let goes = &v["would_send"]["destinations"][0];
        assert_eq!(
            (goes["visibility"] == "private", goes["records"].to_string().contains("agent_landing.toml")),
            (private, private),
            "{v:#}"
        );
        let v = w.ok(&w.app, &land);
        assert_eq!(v["publication"]["visibility"] == "private", private, "{v:#}");
        // this clone knows everything, also after it heard from the remote again
        w.git(&w.app, &["fetch", "-q"]);
        let mine = w.ok(&w.app, &["branch", "show", "t1"]);
        assert_eq!((&mine["merged_by"], &mine["agent_landing"]["agent"]), (&j!(AGENT), &j!(AGENT)));
        // the records on the remote
        let remote = w.root.join("remote.git");
        let refs = w.git(&remote, &["for-each-ref", "--format=%(refname)", "refs/spruce/branches"]);
        let mut said = String::new();
        for r in refs.lines() {
            said += &w.git(&remote, &["log", "--format=%an %ae %cn %ce %B", r, "--", "branch.toml"]);
            said += &w.git(&remote, &["show", &format!("{r}:branch.toml")]);
            let files = w.git(&remote, &["ls-tree", "--name-only", r]);
            if files.contains("agent_landing.toml") {
                said += &w.git(&remote, &["show", &format!("{r}:agent_landing.toml")]);
            }
            said += &files;
        }
        assert!(said.contains(v["commit"].as_str().unwrap()), "the landing is there: {said}");
        for name in ["claude@agents.example", "ann@example.com", "agent_landing"] {
            assert_eq!(said.contains(name), private, "{name}: {said}");
        }
        // another clone checks the landing by main and its trailers in both
        w.ok(&w.root, &["clone", "remote.git", "other"]);
        let v = w.ok(&w.root.join("other"), &["verify"]);
        let l = &v["landings"][0];
        assert_eq!((&v["violations"], &l["landed_via"], &l["sponsor"]), (&j!(0), &j!("agent"), &j!(SPONSOR)));
    }
}

#[test]
fn a_stack_from_the_command_line() {
    let w = project("agent = true", PEOPLE);
    task(&w, "low");
    w.ok(&w.app, &["start", "--on", "low", "--name", "top", "Task top"]);
    put(&w.app.join("top.txt"), "1\n");
    w.ok(&w.app, &["commit", "--push"]);
    let n = landings(&w);
    let v = refused(&w, "low", &["merge", "top", "--stack", "--agent", EMAIL], 9, "merge_policy");
    assert_eq!((&v["blockers"][0]["branch"], landings(&w)), (&j!("top"), n));
    w.ok(&w.app, &["finish"]);
    let v = w.ok(&w.app, &["merge", "top", "--stack", "--agent", EMAIL]);
    assert_eq!((&v["merged"], landings(&w)), (&j!(["low", "top"]), n + 2));
    assert!(v["landings"].as_array().unwrap().iter().all(|l| l["agent_landing"]["agent"] == AGENT));
}

#[test]
fn a_local_main_lands_in_the_clone() {
    let w = World::empty();
    w.ok(&w.root, &["init", "--local-main", "app"]);
    set_up(&w, &w.app, "agent = true", PEOPLE);
    let head = task(&w, "t1");
    let v = w.ok(&w.app, &["merge", "t1", "--agent", EMAIL, "--head", &head]);
    assert_eq!(v["commit"], w.git(&w.app, &["rev-parse", "main"]));
    assert_eq!(w.ok(&w.app, &["verify"])["violations"], 0);
    // with a remote beside it: main there is not spruce's to move
    w.git(&w.root, &["init", "-q", "--bare", "b.git"]);
    w.git(&w.app, &["remote", "add", "origin", "../b.git"]);
    w.git(&w.app, &["push", "-q", "origin", "main"]);
    let head = task(&w, "t2");
    w.ok(&w.app, &["merge", "t2", "--agent", EMAIL, "--head", &head]);
    let there = w.git(&w.root.join("b.git"), &["rev-parse", "main"]);
    assert_eq!((w.git(&w.app, &["rev-parse", "main^"]), state(&w, "t2")), (there, j!("merged")));
}

#[test]
fn nothing_but_merge_lands() {
    let w = project("agent = true", PEOPLE);
    let main = remote_main(&w);
    task(&w, "t1");
    assert_eq!(w.ok(&w.app, &["status"])["landing"]["eligible"], true, "it could land");
    put(&w.app.join("t1.txt"), "2\n");
    let app = w.app.to_str().unwrap();
    let ends = [
        ("claude", j!({ "session_id": "c1", "cwd": app, "hook_event_name": "Stop", "last_assistant_message": "Done" })),
        (
            "codex",
            j!({ "session_id": "c2", "cwd": app, "hook_event_name": "Stop", "turn_id": "t",
                       "stop_hook_active": false, "last_assistant_message": "Done" }),
        ),
        (
            "gemini",
            j!({ "session_id": "c3", "cwd": app, "hook_event_name": "AfterAgent", "prompt": "Do it",
                        "prompt_response": "Done", "stop_hook_active": false }),
        ),
        (
            "cursor",
            j!({ "conversation_id": "c4", "workspace_roots": [app], "hook_event_name": "stop",
                        "status": "completed", "loop_count": 0 }),
        ),
    ];
    for (client, payload) in ends {
        use std::io::Write;
        w.ok(&w.app, &["agent", "install", client]);
        w.ok(&w.app, &["finish"]);
        put(&w.app.join("t1.txt"), client);
        let mut c = w.cmd(world::SPRUCE, &w.app);
        c.args(["agent", "hook", client]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
        let o = child.wait_with_output().unwrap();
        assert!(o.status.success(), "{client}");
        assert!(!String::from_utf8_lossy(&o.stdout).contains("merge"), "{client}");
        assert_eq!(w.ok(&w.app, &["status"])["changes"], j!([]), "{client}: the end of the turn is a checkpoint");
        assert_eq!((remote_main(&w), state(&w, "t1")), (main.clone(), j!("open")), "{client}");
    }
    for args in [&["finish"][..], &["push"], &["ready"], &["finish", "--desc", "Again"]] {
        w.ok(&w.app, args);
        assert_eq!((remote_main(&w), state(&w, "t1")), (main.clone(), j!("open")), "{args:?}");
    }
}

#[test]
fn a_launched_agent_is_told_the_mode() {
    for (line, mode, says) in [
        ("agent = true", "agent", "after the project's checks the agent lands the task itself"),
        ("agent = false", "manual", "the agent stops at `spruce finish`"),
    ] {
        let w = project(line, PEOPLE);
        let v = w.ok(&w.app, &["agent", "run", "--no-launch", "Do", "one"]);
        assert_eq!(v["landing"]["mode"], mode);
        let said = text(&w, &["agent", "run", "--no-launch", "Do", "two"]);
        assert!(said.contains(says), "{said}");
    }
}

// ---- installation

/// Where each agent reads the instructions, in a project or in the home.
const CLIENTS: [(&str, &str); 4] = [
    ("claude", ".claude/skills/spruce/SKILL.md"),
    ("codex", ".agents/skills/spruce/SKILL.md"),
    ("gemini", ".agents/skills/spruce/SKILL.md"),
    ("cursor", ".agents/skills/spruce/SKILL.md"),
];

#[test]
fn every_client_gets_the_same_instructions_and_their_updates() {
    let w = project("agent = true", PEOPLE);
    let mut texts = vec![];
    for (client, file) in CLIENTS {
        for (base, global) in [(&w.app, false), (&w.home, true)] {
            let file = base.join(file);
            let mut args = vec!["agent", "install", client];
            args.extend(global.then_some("--global"));
            // over those of an earlier version, and once more over its own
            put(&file, world::OLD);
            let said = text(&w, &args);
            assert!(said.contains("role = \"agent\"") && said.contains("asks each project"), "{client}: {said}");
            let new = read(&file);
            assert_ne!(new, world::OLD);
            w.ok(&w.app, &args);
            assert_eq!(read(&file), new);
            texts.push(new);
        }
    }
    texts.dedup();
    assert_eq!((texts.len(), CLIENTS.map(|c| c.0).as_slice()), (1, TESTED));
    // `doctor` finds a copy that was left behind, and brings it up to date
    let (_, file) = CLIENTS[0];
    put(&w.home.join(file), world::OLD);
    w.fake("claude", "exit 0");
    w.fix();
    assert_eq!(read(&w.home.join(file)), texts[0]);
}

// ---- the instructions, followed

#[derive(Clone, Copy, PartialEq, Debug)]
enum Check {
    Pass,
    Fail,
    /// The tool, the service or the rights for it are missing.
    CannotRun,
}

#[derive(Debug, PartialEq)]
enum End {
    /// Main has it, as this commit.
    Landed(String),
    /// Finished; a person lands it.
    HandedOver,
    /// The task is open: the kind of the reason, and that there was a next step to tell.
    Stopped(String),
    /// Not the agent's to land: CM started it.
    Train,
}

/// What a rule of the instructions says to do.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Rule {
    Again,
    Look,
    Stop,
}

/// The instructions as installed: the steps in their order, and the rules.
struct Skill {
    steps: Vec<String>,
    rules: Vec<String>,
    text: String,
}

impl Skill {
    /// The command the rules give, from its first words to the end of the quotation.
    fn command(&self, start: &str) -> String {
        let at = self.text.find(&format!("`{start}")).unwrap_or_else(|| panic!("nobody says `{start}`")) + 1;
        self.text[at..].split('`').next().unwrap().to_string()
    }

    fn read(file: &Path) -> Skill {
        let all = read(file);
        let text = all.split("\n## Finishing a task\n").nth(1).expect("the section").replace("\n  ", " ");
        let block = text.split("```sh\n").nth(1).unwrap().split("```").next().unwrap();
        let steps = block.lines().map(|l| l.split("  #").next().unwrap().trim().to_string()).collect();
        let after = text.split("```").nth(2).unwrap();
        let rules = after.lines().filter(|l| l.starts_with("- ")).map(String::from).collect();
        Skill { steps, rules, text }
    }

    /// The rule for an error: the one that names it.
    fn rule(&self, code: i32, kind: &str) -> Rule {
        let named = |s: String| self.rules.iter().find(|r| r.contains(&s));
        let r = named(format!("`{kind}`")).or_else(|| named(format!("(exit {code}")));
        let r = r.or_else(|| named("refuses for any other reason".into()));
        let r = r.unwrap_or_else(|| panic!("no rule for exit {code}, {kind}")).to_lowercase();
        let has = |s: &str| r.contains(s);
        match (
            has("begin again at `spruce commit`"),
            has("look before you try again"),
            has("stop and leave the task open"),
        ) {
            (true, false, false) => Rule::Again,
            (false, true, false) => Rule::Look,
            (false, false, true) => Rule::Stop,
            found => panic!("{kind}: {found:?} in {r}"),
        }
    }
}

type Checks<'a> = Box<dyn FnMut(usize, &str) -> Check + 'a>;

/// One who does what the instructions say, and nothing else.
struct Agent<'a> {
    w: &'a World,
    dir: PathBuf,
    skill: Skill,
    /// The result of the n-th run of the checks (from 1), at this head.
    checks: Checks<'a>,
    /// The commands of the checks main requires that can run here, by the names they have there.
    named: Vec<(&'static str, &'static str)>,
    /// Settle what is in the way: `check`, `conflict` or `review`.
    fix: Box<dyn FnMut(&str) + 'a>,
    /// What others do right before a step.
    meanwhile: Box<dyn FnMut(&str) + 'a>,
    /// The steps taken, by their verbs.
    log: RefCell<Vec<String>>,
    /// The heads the checks passed at.
    passed: Vec<String>,
}

impl<'a> Agent<'a> {
    fn new(w: &'a World, client: &str) -> Agent<'a> {
        w.ok(&w.app, &["agent", "install", client]);
        let file = CLIENTS.iter().find(|c| c.0 == client).unwrap().1;
        // (its files are the project's to commit or not; here they are nobody's)
        put(&w.app.join(".git/info/exclude"), ".claude\n.agents\n.codex\n.gemini\n.cursor\n");
        Agent::with(w, w.app.clone(), Skill::read(&w.app.join(file)))
    }

    fn with(w: &'a World, dir: PathBuf, skill: Skill) -> Agent<'a> {
        Agent {
            w,
            dir,
            skill,
            checks: Box::new(|_, _| Check::Pass),
            named: vec![],
            fix: Box::new(|what| panic!("nothing to fix, but {what}")),
            meanwhile: Box::new(|_| ()),
            log: RefCell::default(),
            passed: vec![],
        }
    }

    /// Exit code and JSON; a step without `--json` has none to look at.
    fn sh(&self, command: &str) -> (i32, Value) {
        assert!(command.starts_with("spruce ") && !command.contains(['<', '>']), "{command}");
        let (code, v) = out(self.w.cmd("sh", &self.dir).args(["-c", command]).output().unwrap());
        self.log.borrow_mut().push(verb(command));
        (code, v)
    }

    fn follow(&mut self) -> End {
        if self.w.env.iter().any(|(k, _)| k == "CM_RUN_PGID") {
            let cm = self.skill.text.split("\n\n").find(|p| p.contains("In a CM Run")).unwrap();
            assert!(cm.contains("`CM_RUN_PGID`") && cm.contains("Run none of the commands below"));
            return End::Train;
        }
        let steps = self.skill.steps.clone();
        let (mut task, mut head, mut email) = (String::new(), String::new(), None);
        let file = self.w.root.join("desc.md");
        let (mut merged, mut required) = (Value::Null, Value::Null);
        'again: for round in 0..6 {
            // (the first two are asked again only by a new task)
            for step in steps.iter().skip(if round == 0 { 0 } else { 2 }) {
                (self.meanwhile)(&verb(step));
                let command = step
                    .replace("<task>", &task)
                    .replace("<head>", &head)
                    .replace("<email>", email.as_deref().unwrap_or_default())
                    .replace("<file>", file.to_str().unwrap());
                match step.as_str() {
                    "<description>" => {
                        put(&file, "The feature\n\nBecause it was asked for.\n");
                        self.log.borrow_mut().push("description".into());
                        continue;
                    }
                    "<checks>" => {
                        self.log.borrow_mut().push("checks".into());
                        let n = self.log.borrow().iter().filter(|l| *l == "checks").count();
                        assert_eq!(self.w.git(&self.dir, &["rev-parse", "HEAD"]), head, "checks look at the head");
                        match self.on_record(&required).unwrap_or_else(|| (self.checks)(n, &head)) {
                            Check::Pass => self.passed.push(head.clone()),
                            Check::Fail => {
                                (self.fix)("check");
                                continue 'again;
                            }
                            Check::CannotRun => return End::Stopped("check".into()),
                        }
                        continue;
                    }
                    _ => {}
                }
                let (mut code, mut v) = self.sh(&command);
                if verb(step) == "merge" && code != 0 {
                    let kind = kind(&v);
                    if self.skill.rule(code, &kind) == Rule::Look {
                        (self.meanwhile)("look");
                        let (_, shown) = self.sh(&format!("spruce --json branch show {task}"));
                        if shown["status"] == "merged" {
                            continue;
                        }
                        (code, v) = self.sh(&command);
                        if code != 0 && self.skill.rule(code, &self::kind(&v)) == Rule::Look {
                            assert!(!v["error"]["message"].is_null());
                            return End::Stopped(self::kind(&v));
                        }
                    }
                }
                if code != 0 {
                    let kind = kind(&v);
                    match self.skill.rule(code, &kind) {
                        Rule::Stop => {
                            let b = &v["blockers"][0];
                            assert!(b["message"].is_string() && !b["next"].as_array().unwrap().is_empty(), "{v:#}");
                            return End::Stopped(kind);
                        }
                        _ => {
                            if kind == "conflict" {
                                (self.fix)("conflict");
                            }
                            continue 'again;
                        }
                    }
                }
                match verb(step).as_str() {
                    "status" => {
                        required = v["checks"].clone();
                        task = v["branch"].as_str().unwrap().into();
                        head = v["head"].as_str().unwrap().into();
                        let l = &v["landing"];
                        let me = l["agents"].as_array().unwrap().iter().find(|a| a["email"] == EMAIL);
                        let me = me.filter(|a| l["mode"] == "agent" && a["eligible"] == true);
                        email = me.map(|a| a["email"].as_str().unwrap().to_string());
                    }
                    "pull" if !v["conflicts"].as_array().unwrap().is_empty() => {
                        assert_eq!(self.skill.rule(5, "conflict"), Rule::Again);
                        (self.fix)("conflict");
                        continue 'again;
                    }
                    "review" if v["changes_requested"] == true => (self.fix)("review"),
                    "finish" => {
                        if !v["committed"].is_null() || v["head"] != head.as_str() {
                            continue 'again;
                        }
                        if email.is_none() {
                            return End::HandedOver;
                        }
                    }
                    "branch show" => {
                        assert_eq!(v["status"], "merged", "{v:#}");
                        merged = v["merged_as"].clone();
                    }
                    "log" => {
                        let on_main = v["commits"].as_array().unwrap().iter().any(|c| c["commit"] == merged);
                        assert!(on_main, "{merged}: {v:#}");
                        return End::Landed(merged.as_str().unwrap().into());
                    }
                    _ => {}
                }
            }
        }
        panic!("no end: {:?}", self.log.borrow());
    }

    /// Runs what main requires, as the rules say; the first result that is no pass. `checks`: that of `status`.
    fn on_record(&self, checks: &Value) -> Option<Check> {
        for name in checks["required"].as_array().unwrap() {
            let done = |c: &Value| &c["name"] == name && c["outcome"] == "success";
            if checks["current"].as_array().unwrap().iter().any(done) {
                continue;
            }
            let Some((name, command)) = self.named.iter().find(|n| name == n.0) else {
                return Some(Check::CannotRun);
            };
            let run = self.skill.command("spruce run --check");
            let (code, _) = self.sh(&run.replace("<name>", name).replace("<command>", command));
            if code != 0 {
                return Some(Check::Fail);
            }
        }
        None
    }

    fn times(&self, step: &str) -> usize {
        self.log.borrow().iter().filter(|l| *l == step).count()
    }

    /// The end is a landing: of exactly the head the checks passed at last, once, as said.
    fn landed(&mut self, name: &str) -> String {
        let n = landings(self.w);
        let End::Landed(commit) = self.follow() else { panic!("not landed: {:?}", self.log.borrow()) };
        assert_eq!((remote_main(self.w), landings(self.w)), (commit.clone(), n + 1));
        let v = self.w.ok(&self.dir, &["branch", "show", name]);
        assert_eq!((&v["head"], &v["merged_as"]), (&j!(self.passed.last().unwrap()), &j!(commit)));
        assert_eq!(v["agent_landing"]["agent"], AGENT);
        assert!(v["description"].as_str().unwrap().starts_with("The feature\n"));
        assert_eq!(self.w.ok(&self.dir, &["verify"])["violations"], 0);
        commit
    }

    /// The end is `want`, main did not move and the task is open.
    fn stays(&mut self, name: &str, want: End) {
        let main = remote_main(self.w);
        assert_eq!(self.follow(), want, "{:?}", self.log.borrow());
        assert_eq!((remote_main(self.w), state(self.w, name)), (main, j!("open")));
    }
}

/// `spruce --json branch show x` → `branch show`.
fn verb(command: &str) -> String {
    let words: Vec<&str> = command.split_whitespace().filter(|w| *w != "spruce" && *w != "--json").collect();
    if words[0] == "branch" { words[..2].join(" ") } else { words[0].into() }
}

/// What an error is about: for the merge policy its first blocker.
fn kind(v: &Value) -> String {
    let k = v["blockers"][0]["kind"].as_str().or(v["error"]["kind"].as_str());
    k.unwrap_or_default().into()
}

const ORDER: [&str; 11] = [
    "status",
    "review",
    "commit",
    "pull",
    "status",
    "<description>",
    "<checks>",
    "finish",
    "merge",
    "branch show",
    "log",
];

/// Two tests for each client, which then run at the same time.
macro_rules! with_each_client {
    ($($client:ident)*) => {
        const TESTED: &[&str] = &[$(stringify!($client)),*];
        $(mod $client {
            #[test]
            fn follows_the_instructions() {
                super::followed_with(stringify!($client));
            }

            #[test]
            fn one_installation_serves_projects_with_different_rules() {
                super::installed_once_for(stringify!($client));
            }
        })*
    };
}

with_each_client!(claude codex gemini cursor);

fn followed_with(client: &str) {
    let w = project("agent = true", PEOPLE);
    start(&w, client);
    let mut a = Agent::new(&w, client);
    let verbs: Vec<String> = a.skill.steps.iter().map(|s| verb(s)).collect();
    assert_eq!(verbs, ORDER);
    a.landed(client);
    assert_eq!(*a.log.borrow(), ORDER.map(|s| s.trim_matches(['<', '>'])), "{client}: each once, in this order");
    assert_eq!(a.passed.len(), 1);
}

fn installed_once_for(client: &str) {
    let w = project("agent = true", PEOPLE);
    for (name, line) in [("two", "agent = false"), ("three", "#")] {
        w.ok(&w.root, &["init", "--create-remote", &format!("{name}.git"), name]);
        set_up(&w, &w.root.join(name), line, PEOPLE);
    }
    let file = w.home.join(CLIENTS.iter().find(|c| c.0 == client).unwrap().1);
    w.ok(&w.app, &["agent", "install", client, "--global"]);
    for (dir, lands) in [("two", false), ("app", true), ("three", false)] {
        let dir = w.root.join(dir);
        w.ok(&dir, &["start", "--name", "task", "Task"]);
        put(&dir.join("x"), "1\n");
        let mut a = Agent::with(&w, dir.clone(), Skill::read(&file));
        let end = a.follow();
        let v = w.ok(&dir, &["branch", "show", "task"]);
        if lands {
            assert_eq!(end, End::Landed(v["merged_as"].as_str().unwrap().into()));
        } else {
            assert_eq!((end, &v["status"], &v["ready"]), (End::HandedOver, &j!("open"), &j!(true)));
            assert_eq!((a.times("finish"), a.times("merge"), a.times("checks")), (1, 0, 1));
        }
    }
}

#[test]
fn a_failed_check_is_fixed_and_everything_checked_again() {
    let w = project("agent = true", PEOPLE);
    start(&w, "t1");
    let mut a = Agent::new(&w, "claude");
    let file = w.app.join("t1.txt");
    let looked = file.clone();
    a.checks = Box::new(move |_, _| if read(&looked) == "good\n" { Check::Pass } else { Check::Fail });
    a.fix = Box::new(move |what| {
        assert_eq!(what, "check");
        put(&file, "good\n");
    });
    let commit = a.landed("t1");
    assert_eq!(w.git(&w.app, &["show", &format!("{commit}:t1.txt")]), "good");
    assert_eq!((a.times("checks"), a.times("finish"), a.times("merge")), (2, 1, 1));
}

#[test]
fn a_check_that_cannot_run_is_no_pass() {
    let w = project("agent = true", PEOPLE);
    start(&w, "t1");
    let mut a = Agent::new(&w, "claude");
    a.checks = Box::new(|_, _| Check::CannotRun);
    a.stays("t1", End::Stopped("check".into()));
    assert_eq!((a.times("finish"), a.times("merge")), (0, 0));
    assert!(a.skill.text.contains("An unavailable check is not a passed one"));
}

/// A person lands `line` where the config of a new project has `was`.
fn change_config(w: &World, was: &str, line: &str) {
    let file = w.app.join(".spruce/config.toml");
    w.ok(&w.app, &["start", "--name", "config", "Config"]);
    let text = read(&file);
    assert!(text.contains(&format!("\n{was} ")), "{text}");
    put(&file, &text.replace(&format!("\n{was} "), &format!("\n{line} ")));
    w.ok(&w.app, &["finish"]);
    w.ok(&w.app, &["merge", "config", "--override", "the first one"]);
    w.ok(&w.app, &["switch", "--detach"]);
}

#[test]
fn a_required_check_is_run_and_on_record_at_the_head_that_lands() {
    let w = project("agent = true", PEOPLE);
    change_config(&w, "required_checks = []", "required_checks = [\"test\"]");
    start(&w, "t1");
    let mut a = Agent::new(&w, "claude");
    a.named = vec![("test", "grep -qx good t1.txt")];
    let file = w.app.join("t1.txt");
    a.fix = Box::new(move |what| {
        assert_eq!(what, "check");
        put(&file, "good\n");
    });
    a.landed("t1");
    assert_eq!((a.times("run"), a.times("finish"), a.times("merge")), (2, 1, 1), "{:?}", a.log.borrow());
    let v = w.ok(&w.app, &["branch", "show", "t1"]);
    let of =
        |i: usize| (v["checks"]["history"][i]["outcome"].clone(), v["checks"]["history"][i]["commit"] == v["head"]);
    assert_eq!((of(0), of(1)), ((j!("success"), true), (j!("failure"), false)), "{v:#}");
    // what an agent that did not record them is told, and what the rules make of it
    start(&w, "t2");
    w.ok(&w.app, &["finish"]);
    for (record, kind) in [(false, "missing_checks"), (true, "failed_checks")] {
        if record {
            assert_ne!(run(&w, &["run", "--check", "test", "--", "false"]).0, 0);
        }
        let v = refused(&w, "t2", &["merge", "t2", "--agent", EMAIL], 9, "merge_policy");
        assert_eq!((self::kind(&v).as_str(), a.skill.rule(9, kind)), (kind, Rule::Again));
        assert!(
            v["recommended_next_commands"][0].as_str().unwrap().starts_with("spruce run --check test -- "),
            "{v:#}"
        );
    }
}

#[test]
fn a_required_check_only_ci_can_run_is_waited_for() {
    let w = project("agent = true", PEOPLE);
    change_config(&w, "required_checks = []", "required_checks = [\"e2e\"]");
    start(&w, "t1");
    let mut a = Agent::new(&w, "claude");
    a.stays("t1", End::Stopped("check".into()));
    assert_eq!((a.times("run"), a.times("finish"), a.times("merge")), (0, 0, 0));
    let v = w.ok(&w.app, &["status"]);
    assert_eq!((&v["checks"]["missing"], &v["checks"]["history"]), (&j!(["e2e"]), &j!([])), "it says nothing of it");
    let head = v["head"].as_str().unwrap();
    assert_eq!(by(&w, &w.app, "Ci", &["check", "record", "e2e", "--outcome", "success", "--commit", head]).0, 0);
    a.landed("t1");
}

#[test]
fn a_conflict_is_settled_and_checked() {
    let w = project("agent = true", PEOPLE);
    w.ok(&w.app, &["start", "--name", "t1", "Task"]);
    put(&w.app.join("same.txt"), "mine\n");
    w.ok(&w.app, &["commit", "--push"]);
    w.ok(&w.app, &["switch", "--detach"]);
    w.ok(&w.app, &["start", "--name", "other", "Other"]);
    put(&w.app.join("same.txt"), "theirs\n");
    w.ok(&w.app, &["finish"]);
    w.ok(&w.app, &["merge", "other"]);
    w.ok(&w.app, &["switch", "t1"]);
    let mut a = Agent::new(&w, "claude");
    let file = w.app.join("same.txt");
    a.fix = Box::new(move |what| {
        assert_eq!((what, read(&file).contains("<<<<<<<")), ("conflict", true));
        put(&file, "both\n");
    });
    let commit = a.landed("t1");
    assert_eq!(w.git(&w.app, &["show", &format!("{commit}:same.txt")]), "both");
    assert_eq!((a.times("pull"), a.times("checks"), a.times("merge")), (2, 1, 1));
}

#[test]
fn requested_changes_come_first() {
    let w = project("agent = true", PEOPLE);
    task(&w, "t1");
    assert_eq!(by(&w, &w.app, "Bob", &["review", "t1", "--request-changes", "-m", "Say 2"]).0, 0);
    let mut a = Agent::new(&w, "claude");
    let file = w.app.join("t1.txt");
    a.fix = Box::new(move |what| {
        assert_eq!(what, "review");
        put(&file, "2\n");
    });
    let commit = a.landed("t1");
    assert_eq!(w.git(&w.app, &["show", &format!("{commit}:t1.txt")]), "2");
    // one that asks for no change of the files is a person's to take back
    task(&w, "t2");
    assert_eq!(by(&w, &w.app, "Bob", &["review", "t2", "--request-changes", "-m", "Not now"]).0, 0);
    w.ok(&w.app, &["finish"]);
    let v = refused(&w, "t2", &["merge", "t2", "--agent", EMAIL], 9, "merge_policy");
    assert_eq!((kind(&v), a.skill.rule(9, &kind(&v))), ("changes_requested".into(), Rule::Again), "{v:#}");
    assert!(a.skill.text.contains("A request you cannot meet with a change is for a person to decide: stop"));
}

#[test]
fn a_fix_requested_on_a_line_is_made_and_resolved() {
    let w = project("agent = true", PEOPLE);
    let ask = |name: &str| {
        let at = format!("{name}.txt:1");
        let (code, v) = by(&w, &w.app, "Bob", &["review", name, "--at", &at, "--request-fix", "-m", "Say 2"]);
        assert_eq!(code, 0, "{v:#}");
        v["thread"]["id"].as_str().unwrap().to_string()
    };
    task(&w, "t1");
    let id = ask("t1");
    let mut a = Agent::new(&w, "claude");
    let (there, file, mine) = (&w, w.app.join("t1.txt"), id.clone());
    a.fix = Box::new(move |what| {
        assert_eq!(what, "review");
        put(&file, "2\n");
        there.ok(&there.app, &["commit"]);
        there.ok(&there.app, &["review", "--reply", &mine, "--comment", "It says 2"]);
        there.ok(&there.app, &["review", "--resolve", &mine]);
    });
    let commit = a.landed("t1");
    assert_eq!(w.git(&w.app, &["show", &format!("{commit}:t1.txt")]), "2");
    // "done" with nothing done is no answer, whatever `spruce review` says
    task(&w, "t2");
    let id = ask("t2");
    w.ok(&w.app, &["review", "--resolve", &id]);
    w.ok(&w.app, &["finish"]);
    assert_eq!(w.ok(&w.app, &["review"])["changes_requested"], false);
    assert_eq!(w.ok(&w.app, &["status"])["landing"]["reason"], "changes_requested");
    let v = refused(&w, "t2", &["merge", "t2", "--agent", EMAIL], 9, "merge_policy");
    assert_eq!((&v["blockers"][0]["threads"], a.skill.rule(9, &kind(&v))), (&j!([id]), Rule::Again), "{v:#}");
    assert!(a.skill.text.contains("once something was committed for it"));
    // for people it is what it always was
    w.ok(&w.app, &["merge", "t2"]);
}

#[test]
fn a_head_that_moved_is_checked_again() {
    let w = project("agent = true", PEOPLE);
    // the checks change a file (a formatter): what `finish` would publish is not what passed
    start(&w, "t1");
    let mut a = Agent::new(&w, "claude");
    let file = w.app.join("t1.txt");
    a.checks = Box::new(move |_, _| {
        put(&file, "formatted\n");
        Check::Pass
    });
    a.landed("t1");
    assert_eq!((a.times("checks"), a.times("finish"), a.times("merge")), (2, 2, 1));
    assert_ne!(a.passed[0], a.passed[1]);

    // someone pushes to the branch between `finish` and `merge`, and marks it ready
    make_private(&w);
    start(&w, "t2");
    let other = w.root.join("other");
    w.ok(&w.root, &["clone", "remote.git", "other"]);
    let mut a = Agent::new(&w, "claude");
    let (mut once, there) = (true, &w);
    a.meanwhile = Box::new(move |step| {
        if step == "merge" && std::mem::take(&mut once) {
            assert_eq!(by(there, &other, "Bob", &["switch", "t2"]).0, 0);
            put(&other.join("more.txt"), "more\n");
            let (code, v) = by(there, &other, "Bob", &["finish"]);
            assert_eq!(code, 0, "{v:#}");
        }
    });
    let commit = a.landed("t2");
    assert_eq!((a.times("checks"), a.times("merge")), (2, 2), "{:?}", a.log.borrow());
    assert_eq!(w.git(&w.app, &["show", &format!("{commit}:more.txt")]), "more");
}

#[test]
fn a_missing_approval_stops_the_agent() {
    let w = project("agent = true", PEOPLE);
    change_config(&w, "required_approvals = 0", "required_approvals = 1");
    start(&w, "t1");
    let mut a = Agent::new(&w, "claude");
    a.stays("t1", End::Stopped("missing_approvals".into()));
    assert_eq!((a.times("merge"), a.times("finish")), (1, 1), "it does not try again");
    // its own, given in this clone, is none
    w.ok(&w.app, &["review", "t1", "--approve"]);
    a.stays("t1", End::Stopped("missing_approvals".into()));
    assert!(a.skill.text.contains("no `spruce review --approve` of your own work"));
    assert_eq!(by(&w, &w.app, "Bob", &["review", "t1", "--approve"]).0, 0);
    a.landed("t1");
}

#[test]
fn a_push_that_is_refused_leaves_the_task_open() {
    let w = project("agent = true", PEOPLE);
    start(&w, "t1");
    let hook = w.root.join("remote.git/hooks/pre-receive");
    write_program(&hook, "while read o n r; do [ \"$r\" != refs/heads/main ] || { echo no >&2; exit 1; }; done");
    let mut a = Agent::new(&w, "claude");
    a.stays("t1", End::Stopped("remote_rejected".into()));
    let end = a.log.borrow().iter().rev().take(3).rev().cloned().collect::<Vec<_>>();
    assert_eq!(end, ["merge", "branch show", "merge"], "it looked before it tried again, once");
    // once the remote takes it, the same steps land it
    std::fs::remove_file(&hook).unwrap();
    Agent::new(&w, "claude").landed("t1");
}

/// `git` whose landing push arrives while its answer does not; the network stays away as long as `down` is there
/// (`stay`: the push makes it so).
fn lose_the_answer(w: &World, stay: bool) -> PathBuf {
    let (git, down) = (w.bin.join("git").canonicalize().unwrap(), w.root.join("down"));
    let (git, flag, bin) = (git.display(), down.display(), w.bin.display());
    let lost = "echo 'fatal: Could not resolve host: example.com' >&2; exit 128";
    let after = if stay { format!("touch '{flag}';") } else { String::new() };
    let script = format!(
        "[ \"$1\" != --exec-path ] || {{ echo '{bin}'; exit; }}\nunset GIT_EXEC_PATH\ncase \" $* \" in\n\
         *' push '*|*' fetch '*|*' ls-remote '*) [ ! -e '{flag}' ] || {{ {lost}; }};;\nesac\n\
         case \" $* \" in\n*' push '*:refs/heads/main*) echo push >>'{flag}.log'; \
         '{git}' \"$@\" >/dev/null 2>&1; {after} {lost};;\nesac\nexec '{git}' \"$@\""
    );
    w.fake("git", &script);
    down
}

/// The task `t1` where the remote has records as they are, and where it gets anonymous copies.
fn with_a_task() -> impl Iterator<Item = World> {
    [true, false].into_iter().map(|private| {
        let w = project("agent = true", PEOPLE);
        if private {
            make_private(&w);
        }
        start(&w, "t1");
        w
    })
}

#[test]
fn a_landing_whose_answer_was_lost_is_found_at_once() {
    // the network is back at once: spruce finds out itself
    for w in with_a_task() {
        let mut a = Agent::new(&w, "claude");
        let down = lose_the_answer(&w, false);
        a.landed("t1");
        assert_eq!(w.ok(&w.app, &["branch", "show", "t1"])["agent_landing"]["sponsor"], SPONSOR);
        assert_eq!((a.times("merge"), read(&down.with_extension("log"))), (1, "push\n".into()));
    }
}

#[test]
fn a_landing_whose_answer_was_lost_is_not_repeated() {
    // the network is back when the agent looks, as it is told to
    for w in with_a_task() {
        let mut a = Agent::new(&w, "claude");
        let down = lose_the_answer(&w, true);
        let n = landings(&w);
        let back = down.clone();
        a.meanwhile = Box::new(move |step| {
            if step == "look" {
                let _ = std::fs::remove_file(&back);
            }
        });
        a.landed("t1");
        let log = a.log.borrow().clone();
        assert_eq!(log[log.len() - 4..], ["merge", "branch show", "branch show", "log"].map(String::from), "{log:?}");
        assert_eq!((landings(&w), read(&down.with_extension("log"))), (n + 1, "push\n".into()), "once");
    }
}

#[test]
fn a_landing_nobody_can_look_up_is_not_said_to_be_one() {
    // the network stays away: nobody says that the task landed, or tries to land it over and over
    for w in with_a_task() {
        let mut a = Agent::new(&w, "claude");
        let down = lose_the_answer(&w, true);
        let n = landings(&w);
        assert_eq!(a.follow(), End::Stopped("network".into()), "{:?}", a.log.borrow());
        assert_eq!((a.times("merge"), read(&down.with_extension("log"))), (2, "push\n".into()));
        // the next time it looks it is told, and does not land it again
        std::fs::remove_file(&down).unwrap();
        let v = refused_merged(&w, &["merge", "t1", "--agent", EMAIL]);
        assert_eq!((&v["merged_as"], landings(&w)), (&j!(remote_main(&w)), n + 1));
        assert_eq!(a.skill.rule(2, "already_merged"), Rule::Look);
        assert_eq!(w.ok(&w.app, &["verify"])["violations"], 0);
    }
}

#[test]
fn an_agent_nobody_registered_and_one_in_a_cm_run() {
    let mut w = project("agent = true", "");
    start(&w, "t1");
    Agent::new(&w, "claude").stays("t1", End::HandedOver);
    let main = remote_main(&w);
    w.set("CM_RUN_PGID", "1");
    let mut a = Agent::new(&w, "claude");
    assert_eq!(a.follow(), End::Train);
    assert!(a.log.borrow().is_empty());
    assert_eq!(remote_main(&w), main);
}

// ---- help and documents

fn doc(file: &str) -> String {
    read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file))
}

#[test]
fn help_says_it() {
    let env = Env::new();
    let help = |args: &[&str]| {
        let o = env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, args).arg("--help").output().unwrap();
        String::from_utf8_lossy(&o.stdout).split_whitespace().collect::<Vec<_>>().join(" ")
    };
    for (args, parts) in [
        (
            &["merge"][..],
            &[
                "--agent <EMAIL>",
                "--head <COMMIT>",
                "on_behalf_of",
                "spruce runs no checks",
                "`spruce run --check`",
                "head_moved",
            ][..],
        ),
        (&["status"], &["merge.agent = true"]),
        (&["finish"], &["Never lands"]),
        (&["revert"], &["spruce merge --agent"]),
        (&["verify"], &["by an agent that main allowed right before it"]),
        (&["agent", "run"], &["stops at `spruce finish`"]),
    ] {
        let said = help(args);
        for p in parts {
            assert!(said.contains(p), "{args:?}: {p}: {said}");
        }
    }
}

/// The TOML blocks of a text.
fn toml_blocks(text: &str) -> Vec<String> {
    text.split("```toml\n").skip(1).map(|b| b.split("```").next().unwrap().replace("\n  ", "\n")).collect()
}

#[test]
fn an_existing_project_moves_over_as_the_page_says() {
    let page = doc("docs/teamwork.md");
    let part = page.split("\n### Landings by agents\n").nth(1).unwrap().split("\n### ").next().unwrap();
    let people = toml_blocks(part).remove(0);
    // a project from before: no key, no people
    let w = project("#", "");
    task(&w, "t1");
    let land = ["merge", "t1", "--agent", EMAIL];
    assert_eq!(kind(&refused(&w, "t1", &land, 9, "merge_policy")), "agent_landing_off");
    // 1. the instructions again
    let (_, file) = CLIENTS[0];
    put(&w.home.join(file), world::OLD);
    w.ok(&w.app, &["agent", "install", "claude", "--global"]);
    assert_eq!(Skill::read(&w.home.join(file)).steps.len(), ORDER.len());
    // 2. a person lands both files; the agent cannot
    w.ok(&w.app, &["switch", "--detach"]);
    w.ok(&w.app, &["start", "--name", "allow", "Allow"]);
    let config = w.app.join(".spruce/config.toml");
    put(&config, &read(&config).replace("\n[merge]\n", "\n[merge]\nagent = true\n"));
    put(&w.app.join(".spruce/people.toml"), &people);
    w.ok(&w.app, &["finish"]);
    refused(&w, "allow", &["merge", "allow", "--agent", EMAIL], 9, "merge_policy");
    w.ok(&w.app, &["merge", "allow"]);
    // 3. as status says
    assert!(
        text(&w, &["status"]).contains("landing: agent (Claude <claude@agents.example> for Ann <ann@example.com>)")
    );
    w.ok(&w.app, &land);
    // the example of the whole people file allows the same agent, and the changelog's
    let who = page.split("\n### Who may land").nth(1).unwrap();
    let changes = doc("CHANGELOG.md");
    // (in the section of the version that brought it, whatever came above it since)
    let brought = changes.split("\n## ").find(|v| v.contains("[merge]\n") && v.contains("[[people]]"));
    let changes = toml_blocks(brought.unwrap());
    assert!(changes[0].contains("[merge]\nagent = true\n"), "{changes:?}");
    let ann = "[[people]]\nname = \"Ann\"\nemail = \"ann@example.com\"\n\n";
    for (i, text) in [toml_blocks(who).remove(0), format!("{ann}{}", changes[1])].iter().enumerate() {
        let name = format!("people{i}");
        w.ok(&w.app, &["start", "--name", &name, "People"]);
        put(&w.app.join(".spruce/people.toml"), text);
        w.ok(&w.app, &["finish"]);
        w.ok(&w.app, &["merge", &name]);
        let l = w.ok(&w.app, &["status"])["landing"].clone();
        assert_eq!((&l["eligible"], &l["agents"][0]["sponsor"]), (&j!(true), &j!(SPONSOR)), "{l:#}");
    }
}

#[test]
fn the_documents_name_everything() {
    let all: [(&str, &[&str]); 5] = [
        (
            "docs/teamwork.md",
            &[
                "merge.agent",
                "spruce merge <task> --agent",
                "In a CM Run",
                "agent_landing_off",
                "agent = false",
                "doctor --fix",
            ],
        ),
        ("SPEC.md", &["--agent", "Spruce-Landed-Via", "Spruce-Sponsor", "head_moved", "agent_landing_off", "CM Run"]),
        ("docs/json.md", &["agent_not_registered", "head_moved", "agent_override", "landing.eligible", "landed_via"]),
        ("docs/ci.md", &["Landings by agents", "no local `people.toml`", "stops the agent until the result is there"]),
        (
            "CHANGELOG.md",
            &["What CM changes", "AgentLandingOff", "MergedByAgent", "agent_landing.toml", "log_attributed"],
        ),
    ];
    for (file, parts) in all {
        let text = doc(file);
        for p in parts {
            assert!(text.contains(p), "{file}: {p}");
        }
    }
    // the reference shows the config a new project gets
    let w = project("agent = true", "");
    let line = read(&w.app.join(".spruce/config.toml"));
    let line = line.lines().find(|l| l.starts_with("agent = ")).unwrap();
    assert!(doc("docs/configuration.md").contains(line), "{line}");
    // this repository allows no agent
    assert!(doc(".spruce/config.toml").contains("\nagent = false "));
}
