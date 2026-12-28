//! Landings by an agent through the library: what main has to say for one, that nothing else can say it, what is asked at
//! exactly the commit that lands, what the record and the trailers keep of it, and how `verify` judges it afterwards.

use spruce_vcs_core::config::{self, DEFAULT_CONFIG};
use spruce_vcs_core::landing::{self, Attribution, Checked, Landing, Report};
use spruce_vcs_core::meta::{self, BranchMeta, Status};
use spruce_vcs_core::ops::{branch, merge, setup, work};
use spruce_vcs_core::policy::{BlockerKind, PolicyOverride};
use spruce_vcs_core::review::{self, Verdict};
use spruce_vcs_core::threads::Resolution;
use spruce_vcs_core::{
    Adopt, AgentLanding, Blocker, Identity, LandingMode, Main, MergeError, MergeOpts, Merged, NewCheck, NewThread,
    Options, Outcome, Point, Repo, Side, oplog,
};
use std::path::{Path, PathBuf};
use std::process::Command;

const OFF: BlockerKind = BlockerKind::AgentLandingOff;
const UNKNOWN: BlockerKind = BlockerKind::AgentNotRegistered;
const NO_SPONSOR: BlockerKind = BlockerKind::NoSponsor;

const CLAUDE: &str = "claude@agents.example";
const AGENT: &str = "Claude <claude@agents.example>";
const SPONSOR: &str = "Ann <ann@example.com>";

const PEOPLE: &str = r#"
[[people]]
name = "Ann"
email = "ann@example.com"

[[people]]
name = "Dev"
email = "dev@example.com"

[[people]]
name = "Claude"
email = "claude@agents.example"
role = "agent"
on_behalf_of = "ann@example.com"

[[people]]
name = "Codex"
email = "codex@agents.example"
role = "agent"

[[people]]
name = "Lost"
email = "lost@agents.example"
role = "agent"
on_behalf_of = "gone@example.com"

[[people]]
name = "Kin"
email = "kin@agents.example"
role = "agent"
on_behalf_of = "claude@agents.example"

[[people]]
name = "Queue"
email = "queue@example.com"
role = "external_agent"
on_behalf_of = "ann@example.com"
"#;

fn isolated() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        // no fsmonitor daemon for test repositories
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .to_vec()
}

fn opts(who: &str) -> Options {
    let email = match who {
        "Claude" => CLAUDE.into(),
        _ => format!("{}@example.com", who.to_lowercase()),
    };
    Options {
        identity: Some(Identity { name: who.into(), email, signing_key: None }),
        git_env: isolated(),
        ..Options::default()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .envs(isolated())
        .env("GIT_AUTHOR_NAME", "Else")
        .env("GIT_AUTHOR_EMAIL", "else@example.com")
        .env("GIT_COMMITTER_NAME", "Else")
        .env("GIT_COMMITTER_EMAIL", "else@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn put(p: PathBuf, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// The config of a project with `line` where a new one has `agent = true`.
fn config(line: &str) -> String {
    let c = DEFAULT_CONFIG.replacen("agent = true ", &format!("{line} "), 1);
    assert!(line == "agent = true" || c != DEFAULT_CONFIG, "a new project's config has the key");
    c
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Remote,
    /// Main is a branch of the clone, which has no remote.
    Local,
}

struct World {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    remote: PathBuf,
    place: Place,
}

impl World {
    /// A new project whose first commit has this config and these people (`""`: no file).
    fn with(place: Place, config: &str, people: &str) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (dir, remote) = (root.join("work"), root.join("remote.git"));
        put(dir.join("a.txt"), "a\n");
        if !people.is_empty() {
            put(dir.join(".spruce/people.toml"), people);
        }
        let mut o = opts("Dev");
        let to = match place {
            Place::Remote => Some(remote.clone()),
            Place::Local => {
                o.main = Some(Main::Local("main".into()));
                None
            }
        };
        setup::init(dir.clone(), None, to, config, o).unwrap();
        World { _tmp: tmp, dir, remote, place }
    }

    fn new() -> World {
        World::with(Place::Remote, DEFAULT_CONFIG, PEOPLE)
    }

    fn by(&self, who: &str) -> Repo {
        Repo::open(&self.dir, opts(who)).unwrap()
    }

    fn dev(&self) -> Repo {
        self.by("Dev")
    }

    /// A task of `who` with these files, not marked ready.
    fn task_of(&self, who: &str, name: &str, on: Option<&str>, files: &[(&str, &str)]) -> String {
        let r = self.by(who);
        branch::start_on(&r, &format!("Task {name}"), Some(name.into()), false, None, on.map(String::from)).unwrap();
        self.push(who, files)
    }

    fn push(&self, who: &str, files: &[(&str, &str)]) -> String {
        for (f, text) in files {
            put(self.dir.join(f), text);
        }
        let r = self.by(who);
        work::commit(&r, vec![], true, false).unwrap();
        r.head().unwrap()
    }

    fn ready(&self) -> Vec<String> {
        branch::ready(&self.dev(), false).unwrap().next
    }

    /// A task of Dev, ready to land; its head.
    fn task(&self, name: &str) -> String {
        let head = self.task_of("Dev", name, None, &[(&format!("{name}.txt"), "1\n")]);
        self.ready();
        head
    }

    /// Dev lands a change of these files.
    fn change(&self, name: &str, files: &[(&str, &str)]) -> String {
        self.task_of("Dev", name, None, files);
        self.ready();
        self.dev().branch_merge(name, &MergeOpts::default()).unwrap().commit.unwrap()
    }

    fn agent(&self, name: &str) -> Result<Merged, MergeError> {
        self.dev().branch_merge_as_agent(name, CLAUDE, &MergeOpts::default()).map(|r| r.merged)
    }

    fn by_agent(&self, name: &str) -> Option<AgentLanding> {
        self.dev().agent_landing(name).unwrap()
    }

    fn attribution(&self, commit: &str) -> Attribution {
        let r = self.dev();
        let log = landing::log_attributed(&r, None).unwrap().into_iter().find(|a| a.landing.commit == commit).unwrap();
        // `verify` says the same of it
        let (report, by) = landing::verify_attributed(&r).unwrap();
        assert_eq!(report.checked.len(), by.len());
        let at = report.checked.iter().position(|c| c.landing.commit == commit).unwrap();
        assert_eq!(by[at], log.by);
        log.by
    }

    fn refs(&self) -> Vec<String> {
        let of = |d: &Path| git(d, &["for-each-ref", "--format=%(refname) %(objectname)"]);
        let there = if self.place == Place::Remote { of(&self.remote) } else { String::new() };
        let all = of(&self.dir) + "\n--\n" + &there;
        all.lines().filter(|l| !l.starts_with("refs/remotes/")).map(String::from).collect()
    }

    /// `f` ends with an error, and neither main nor the tasks changed; `open` still are.
    fn stays<T: std::fmt::Debug, E>(&self, open: &[&str], f: impl FnOnce() -> Result<T, E>) -> E {
        let before = self.refs();
        let e = f().map(|t| format!("{t:?}")).expect_err("refused");
        assert_eq!(self.refs(), before, "a refusal moves nothing");
        for name in open {
            assert_eq!(self.record(name).status, Status::Open);
        }
        e
    }

    fn refused<T: std::fmt::Debug>(
        &self,
        name: &str,
        kinds: &[BlockerKind],
        f: impl FnOnce() -> Result<T, MergeError>,
    ) -> Vec<Blocker> {
        match self.stays(&[name], f) {
            MergeError::Policy { blockers } => {
                assert_eq!(blockers.iter().map(|b| b.kind).collect::<Vec<_>>(), kinds, "{blockers:#?}");
                blockers
            }
            e => panic!("another refusal: {e:?}"),
        }
    }

    fn main(&self) -> String {
        match self.place {
            Place::Remote => git(&self.remote, &["rev-parse", "main"]),
            Place::Local => git(&self.dir, &["rev-parse", "main"]),
        }
    }

    fn record(&self, name: &str) -> BranchMeta {
        meta::read(&self.dev().git, name).unwrap().unwrap().0
    }

    fn mode(&self, name: &str) -> LandingMode {
        self.dev().landing_mode(Some(name)).unwrap()
    }

    fn personal(&self, text: &str) {
        put(self.dir.join(".git/spruce/config.toml"), text);
    }

    fn verify(&self) -> Report {
        self.dev().verify().unwrap()
    }

    fn checked(&self, commit: &str) -> Checked {
        self.verify().checked.into_iter().find(|c| c.landing.commit == commit).unwrap()
    }

    /// A commit put on main without spruce: `files` on top of it, with this message.
    fn force(&self, files: &[(&str, &str)], message: &str) -> String {
        let r = self.dev();
        r.fetch().unwrap();
        git(&self.dir, &["switch", "-q", "--detach", &r.main_head().unwrap()]);
        for (f, text) in files {
            put(self.dir.join(f), text);
        }
        git(&self.dir, &["add", "-A"]);
        git(&self.dir, &["commit", "-q", "-m", message]);
        match self.place {
            Place::Remote => git(&self.dir, &["push", "-q", "origin", "HEAD:main"]),
            Place::Local => git(&self.dir, &["update-ref", "refs/heads/main", "HEAD"]),
        };
        r.fetch().unwrap();
        self.main()
    }
}

fn dry() -> MergeOpts {
    MergeOpts { dry_run: true, ..MergeOpts::default() }
}

fn kinds(c: &Checked) -> Vec<&str> {
    c.violations.iter().map(|v| v.kind.as_str()).collect()
}

fn landed() -> AgentLanding {
    AgentLanding { method: "agent".into(), agent: AGENT.into(), sponsor: SPONSOR.into() }
}

// ---- a landing

#[test]
fn an_agent_lands_what_it_checked_under_a_human_identity() {
    for place in [Place::Remote, Place::Local] {
        let w = World::with(place, DEFAULT_CONFIG, PEOPLE);
        let before = w.main();
        let head = w.task("t1");
        let m = w.mode("t1");
        assert!(m.eligible && m.mode == "agent" && m.setting == Some(true), "{m:#?}");
        let at = MergeOpts { head: Some(head.clone()), ..MergeOpts::default() };
        // a preview says the same and moves nothing
        let refs = w.refs();
        let r = w.dev().branch_merge_as_agent("t1", CLAUDE, &MergeOpts { dry_run: true, ..at.clone() }).unwrap();
        assert_eq!((r.merged.commit, r.agent_landing, w.refs()), (None, landed(), refs));
        // (an address is the same in any case; the record has it as registered)
        let r = w.dev().branch_merge_as_agent("t1", "Claude@Agents.Example", &at).unwrap();
        let commit = r.merged.commit.unwrap();
        assert_eq!((r.merged.head, r.agent_landing), (head.clone(), landed()));
        assert_eq!((w.main(), git(&w.dir, &["rev-parse", &format!("{commit}^")])), (commit.clone(), before));
        let m = w.record("t1");
        assert_eq!((m.status, m.merged_as.as_deref()), (Status::Merged, Some(commit.as_str())));
        assert_eq!((m.merged_by.as_deref(), w.by_agent("t1")), (Some(AGENT), Some(landed())));
        let said = git(&w.dir, &["log", "-1", "--format=%(trailers)", &commit]);
        for t in [
            format!("Spruce-Head: {head}"),
            format!("Spruce-Merged-By: {AGENT}"),
            "Spruce-Landed-Via: agent".into(),
            format!("Spruce-Sponsor: {SPONSOR}"),
        ] {
            assert_eq!(said.lines().filter(|l| **l == t).count(), 1, "{t}: {said}");
        }
        assert_eq!(git(&w.dir, &["log", "-1", "--format=%cn", &commit]), "Dev", "the identity here is nobody else's");
        let c = w.checked(&commit);
        assert_eq!((kinds(&c), c.role.as_deref(), c.on_behalf_of.as_deref()), (vec![], Some("agent"), Some(SPONSOR)));
        let a = w.attribution(&commit);
        assert_eq!((a.landed_via.as_deref(), a.sponsor.as_deref()), (Some("agent"), Some(SPONSOR)));
        // once more: nothing lands twice, and it is told what became of it
        match w.agent("t1").unwrap_err() {
            MergeError::AlreadyMerged => {}
            e => panic!("{e:?}"),
        }
        let e = merge::merge_as(&w.dev(), "t1".into(), &MergeOpts::default(), Some(CLAUDE)).map(|_| ()).unwrap_err();
        assert_eq!((&e.data["merged_as"], &e.data["merged_by"]), (&commit.as_str().into(), &AGENT.into()));
        assert_eq!(w.main(), commit);
    }
}

#[test]
fn people_and_programs_land_as_before() {
    let w = World::new();
    w.task("t1");
    let r = w.dev().branch_merge("t1", &MergeOpts::default()).unwrap();
    let m = w.record("t1");
    assert_eq!((m.merged_by.as_deref(), w.by_agent("t1")), (Some("Dev <dev@example.com>"), None));
    let said = git(&w.dir, &["log", "-1", "--format=%B", &r.commit.clone().unwrap()]);
    assert!(!said.contains("Landed-Via") && !said.contains("Sponsor"), "{said}");
    // a train: it moves main, then says so
    w.task("t2");
    let queue = "Queue <queue@example.com>";
    let landed = BranchMeta { merged_by: Some(queue.into()), ..w.record("t2") };
    let said = spruce_vcs_core::trailers(&landed);
    assert_eq!(said.lines().count(), 4, "what a train appends is what it was: {said}");
    let sha = w.force(&[("t2.txt", "1\n")], &format!("Task t2\n\n{said}Committed-By: Queue"));
    let m = w.dev().branch_merged("t2", &sha, Some(queue.into())).unwrap();
    assert_eq!((m.merged_by.as_deref(), w.by_agent("t2")), (Some(queue), None));
    let c = w.checked(&sha);
    assert_eq!((c.role.as_deref(), c.on_behalf_of.as_deref()), (Some("external_agent"), Some(SPONSOR)));
    assert_eq!(w.attribution(&sha), Attribution::default());
    // an agent that lands without saying so: as it always was, also where agents may land
    w.task("t3");
    let r = w.by("Claude").branch_merge("t3", &MergeOpts::default()).unwrap();
    let c = w.checked(&r.commit.unwrap());
    assert_eq!((kinds(&c), c.role.as_deref()), (vec!["agent_landed"], Some("agent")));
    assert_eq!(w.verify().violations, 1);
}

// ---- who may

#[test]
fn main_has_to_allow_it() {
    let broken = config("agent = true") + "\n[merge\n";
    let table: &[(&str, &str, &str, BlockerKind, &str)] = &[
        (&config("#"), PEOPLE, CLAUDE, OFF, "merge.agent is not set in .spruce/config.toml on main"),
        (&config("agent = false"), PEOPLE, CLAUDE, OFF, "merge.agent = false on main"),
        (DEFAULT_CONFIG, "", CLAUDE, UNKNOWN, "a person adds it there with role = \"agent\""),
        (DEFAULT_CONFIG, PEOPLE, "claude@elsewhere.example", UNKNOWN, "claude@elsewhere.example"),
        (DEFAULT_CONFIG, PEOPLE, "Claude", UNKNOWN, "no agent with the address 'Claude'"),
        (DEFAULT_CONFIG, PEOPLE, AGENT, UNKNOWN, "no agent with the address"),
        (DEFAULT_CONFIG, PEOPLE, "", UNKNOWN, "no agent with the address ''"),
        (DEFAULT_CONFIG, PEOPLE, "ann@example.com", UNKNOWN, "registered as person"),
        (DEFAULT_CONFIG, PEOPLE, "queue@example.com", UNKNOWN, "registered as external_agent"),
        (DEFAULT_CONFIG, PEOPLE, "codex@agents.example", NO_SPONSOR, "has no on_behalf_of"),
        (DEFAULT_CONFIG, PEOPLE, "lost@agents.example", NO_SPONSOR, "'gone@example.com', who is not listed"),
        (DEFAULT_CONFIG, PEOPLE, "kin@agents.example", NO_SPONSOR, "'claude@agents.example', who is not listed"),
        (DEFAULT_CONFIG, "[[people]]\nrole = \"boss\"\n", CLAUDE, UNKNOWN, "cannot be read"),
    ];
    // (one project for a config and its people: each is a repository of its own to make)
    let mut worlds: Vec<(&str, &str, World)> = vec![];
    for (config, people, who, kind, says) in table {
        if !worlds.iter().any(|(c, p, _)| (c, p) == (config, people)) {
            let w = World::with(Place::Remote, config, people);
            w.task("t1");
            w.task_of("Dev", "t2", Some("t1"), &[("t2.txt", "1\n")]);
            w.ready();
            worlds.push((config, people, w));
        }
        let w = &worlds.iter().find(|(c, p, _)| (c, p) == (config, people)).unwrap().2;
        let b = w.refused("t1", &[*kind], || w.dev().branch_merge_as_agent("t1", who, &MergeOpts::default()));
        assert!(b[0].message.contains(says), "{who}: {}", b[0].message);
        assert_eq!(b[0].next, ["spruce merge t1   # by a person"]);
        w.refused("t1", &[*kind], || w.dev().branch_merge_as_agent("t1", who, &dry()));
        let offline = MergeOpts { offline: true, ..dry() };
        w.refused("t1", &[*kind], || w.dev().branch_merge_as_agent("t1", who, &offline));
        let stack =
            || merge::merge_stack_as_agent(&w.dev(), "t2".into(), who).map(|o| o.data).map_err(MergeError::from);
        w.refused("t1", &[*kind, *kind], stack);
        assert_eq!(w.record("t2").status, Status::Open);
    }
    // the way out is told once, and only where the key was never set
    let unset = |w: &World| w.mode("t1").message.unwrap().contains("To let agents land verified work");
    assert!(unset(&worlds[0].2) && !unset(&worlds[1].2));
    assert_eq!((worlds[0].2.mode("t1").setting, worlds[1].2.mode("t1").setting), (None, Some(false)));
    // people land there as ever
    worlds[0].2.dev().branch_merge("t1", &MergeOpts::default()).unwrap();
    // a config on main that is wrong allows nothing; a person lands its fix
    for (bad, says) in [(config("agent = \"yes\""), "neither true nor false"), (broken, "not valid TOML")] {
        let w = World::new();
        let r = w.dev();
        w.force(&[(".spruce/config.toml", &bad)], "Bad config");
        branch::start_on(&r, "Fix the config", Some("t1".into()), false, None, None).unwrap();
        w.push("Dev", &[(".spruce/config.toml", DEFAULT_CONFIG)]);
        w.ready();
        let b = w.refused("t1", &[OFF], || w.agent("t1"));
        assert!(b[0].message.contains(says), "{}", b[0].message);
        w.dev().branch_merge("t1", &MergeOpts::default()).unwrap();
    }
}

#[test]
fn neither_a_personal_config_nor_a_branch_lets_an_agent_in() {
    let w = World::with(Place::Remote, &config("#"), "");
    w.task("t1");
    // everything this clone can say for itself
    w.personal("[merge]\nagent = true\n");
    w.refused("t1", &[OFF], || w.agent("t1"));
    // a branch that allows it, and registers the agent: it does not land by its own word
    let files = [(".spruce/config.toml", DEFAULT_CONFIG), (".spruce/people.toml", PEOPLE)];
    w.task_of("Dev", "grab", None, &files);
    w.ready();
    w.refused("grab", &[OFF], || w.agent("grab"));
    assert_eq!(w.mode("grab").mode, "manual");
    // nor as the first of a stack, for what is on top of it
    w.task_of("Dev", "top", Some("grab"), &[("top.txt", "1\n")]);
    w.ready();
    w.refused("top", &[OFF], || {
        merge::merge_stack_as_agent(&w.dev(), "top".into(), CLAUDE).map(|o| o.data).map_err(MergeError::from)
    });
    // a person lands it: from then on it counts
    git(&w.dir, &["switch", "-q", "--detach", "origin/main"]);
    w.dev().branch_merge("grab", &MergeOpts::default()).unwrap();
    let by_agent = w.agent("t1").unwrap().commit.unwrap();
    assert_eq!(kinds(&w.checked(&by_agent)), [""; 0]);
    // a personal config can say no
    w.task("t4");
    w.personal("[merge]\nagent = false\n");
    let b = w.refused("t4", &[OFF], || w.agent("t4"));
    assert!(b[0].message.contains("personal config"), "{}", b[0].message);
    // and is not guessed at
    w.personal("[merge]\nagent = \"yes\"\n");
    let e = Repo::open(&w.dir, opts("Dev")).err().unwrap();
    assert_eq!(e.slug, "bad_merge_policy");
}

// ---- the merge policy holds

#[test]
fn an_agent_has_no_override_and_writes_its_own_trailers() {
    let w = World::new();
    w.task_of("Dev", "t1", None, &[("t1.txt", "1\n")]);
    w.refused("t1", &[BlockerKind::NotReady], || w.agent("t1"));
    let over = MergeOpts { override_reason: Some("quick".into()), ..MergeOpts::default() };
    for o in [over.clone(), MergeOpts { dry_run: true, ..over }] {
        let e = w.stays(&["t1"], || w.dev().branch_merge_as_agent("t1", CLAUDE, &o));
        assert_eq!(e.slug(), "agent_override");
    }
    w.ready();
    for key in ["Spruce-Sponsor", "spruce-merged-by"] {
        let o = MergeOpts { trailers: vec![(key.into(), "Eve <eve@example.com>".into())], ..MergeOpts::default() };
        let e = w.stays(&["t1"], || w.dev().branch_merge_as_agent("t1", CLAUDE, &o));
        assert_eq!(e.slug(), "bad_trailer");
    }
    let o = MergeOpts { trailers: vec![("Refs".into(), "#1".into())], ..MergeOpts::default() };
    let r = w.dev().branch_merge_as_agent("t1", CLAUDE, &o).unwrap().merged;
    assert!(git(&w.dir, &["log", "-1", "--format=%B", &r.commit.unwrap()]).ends_with("Refs: #1"));
}

#[test]
fn an_agent_does_not_approve_its_own_work() {
    let approvals = config("agent = true").replace("required_approvals = 0 ", "required_approvals = 1 ");
    let w = World::with(Place::Remote, &approvals, PEOPLE);
    let missing = [BlockerKind::MissingApprovals];
    w.task_of("Dev", "t1", None, &[("t1.txt", "1\n")]);
    w.ready();
    w.refused("t1", &missing, || w.agent("t1"));
    // as itself, and as the author, whose identity it works under
    for who in ["Claude", "Dev"] {
        review::add(&w.by(who), "t1", Verdict::Approve, "fine").unwrap();
        let b = w.refused("t1", &missing, || w.agent("t1"));
        assert!(b[0].message.contains("do not count") && b[0].approvals == 0, "{b:#?}");
    }
    let m = w.mode("t1");
    assert!(!m.eligible && m.reason.as_deref() == Some("missing_approvals"), "{m:#?}");
    // people count them as ever
    assert!(w.dev().merge_blockers("t1", None).unwrap().is_empty());
    // a request for changes is not ended by the agent's own approval
    review::add(&w.by("Bob"), "t1", Verdict::RequestChanges, "rename it").unwrap();
    w.ready();
    review::add(&w.dev(), "t1", Verdict::Approve, "it is fine").unwrap();
    w.refused("t1", &[BlockerKind::ChangesRequested, BlockerKind::MissingApprovals], || w.agent("t1"));
    // someone else's word is what it takes
    review::add(&w.by("Bob"), "t1", Verdict::Approve, "now it is").unwrap();
    assert!(w.mode("t1").eligible);
    w.agent("t1").unwrap();
}

#[test]
fn a_requested_fix_is_not_done_because_the_agent_says_so() {
    let open = [BlockerKind::ChangesRequested];
    for place in [Place::Remote, Place::Local] {
        let w = World::with(place, DEFAULT_CONFIG, PEOPLE);
        w.task("t1");
        let from = Point { path: "t1.txt".into(), side: Side::New, line: 1 };
        let ask = NewThread { from, to: None, text: "Say 2".into(), request_fix: true, at: None };
        let id = w.by("Bob").review_comment("t1", &ask).unwrap().id;
        w.ready();
        let b = w.refused("t1", &open, || w.agent("t1"));
        assert_eq!((&b[0].threads, b[0].message.contains("counts once")), (&vec![id.clone()], false));
        // resolved by the agent, and by the author, under whose identity it works, with the branch as it was: for people
        // the thread is done
        for who in ["Claude", "Dev"] {
            w.by(who).review_resolve("t1", &id, Some("It is fine")).unwrap();
            assert!(w.dev().merge_blockers("t1", None).unwrap().is_empty());
            let b = w.refused("t1", &open, || w.agent("t1"));
            assert!(
                b[0].threads == [id.clone()] && b[0].message.contains("counts once something was committed"),
                "{b:#?}"
            );
            assert!(b[0].next.iter().all(|n| !n.contains("--resolve")), "{b:#?}");
            w.refused("t1", &open, || w.dev().branch_merge_as_agent("t1", CLAUDE, &dry()));
            assert_eq!(w.mode("t1").reason.as_deref(), Some("changes_requested"));
            w.by("Bob").review_reopen("t1", &id, None).unwrap();
            w.ready();
        }
        // with a commit since, it is an answer
        w.push("Dev", &[("t1.txt", "2\n")]);
        w.dev().review_resolve("t1", &id, Some("It says 2")).unwrap();
        w.ready();
        assert!(w.mode("t1").eligible);
        // asked for again, what was committed before is none
        w.by("Bob").review_reopen("t1", &id, Some("In words")).unwrap();
        w.dev().review_resolve("t1", &id, None).unwrap();
        w.ready();
        w.refused("t1", &open, || w.agent("t1"));
        // or whoever reviews says so
        w.by("Bob").review_reopen("t1", &id, None).unwrap();
        w.by("Bob").review_resolve("t1", &id, Some("Leave it")).unwrap();
        w.ready();
        w.agent("t1").unwrap();
    }
}

#[test]
fn a_fix_resolved_on_github_counts_by_who_did_it() {
    let w = World::with(Place::Local, DEFAULT_CONFIG, PEOPLE);
    w.task("t1");
    let from = Point { path: "t1.txt".into(), side: Side::New, line: 1 };
    let ask = NewThread { from, to: None, text: "Say 2".into(), request_fix: true, at: None };
    w.by("Bob").review_comment("t1", &ask).unwrap();
    w.ready();
    // what a sync writes: the pull request of `dev-gh`, and who resolved the thread there
    let resolved_by = |who: &str| {
        let r = w.dev();
        let (m, old) = meta::read(&r.git, "t1").unwrap().unwrap();
        let mut review = review::read(&r.git, "t1");
        review.threads[0].resolved = Some(Resolution { author: who.into(), time: "2026-12-01T00:00:00Z".into() });
        let pr = "host = \"github.com\"\nrepo = \"o/r\"\nnumber = 1\nurl = \"https://github.com/o/r/pull/1\"\n\
                  author = \"dev-gh\"\n";
        let blob = |text: &str| r.git.hash_blob(text.as_bytes()).unwrap();
        let files =
            [("pr.toml".to_string(), blob(pr)), ("review.toml".to_string(), blob(&toml::to_string(&review).unwrap()))];
        let new = meta::write_with(&r.git, &m, &[old, m.head.clone()], "sync", &files).unwrap();
        git(&w.dir, &["update-ref", "refs/spruce/branches/t1", &new]);
    };
    // its author, or nobody knows who (GitHub names no app)
    for who in ["github:@Dev-GH", "github"] {
        resolved_by(who);
        assert!(w.dev().merge_blockers("t1", None).unwrap().is_empty());
        w.refused("t1", &[BlockerKind::ChangesRequested], || w.agent("t1"));
    }
    resolved_by("github:@bob");
    w.agent("t1").unwrap();
}

#[test]
fn required_checks_hold_whoever_recorded_the_result() {
    let missing = [BlockerKind::MissingChecks];
    let line = "required_checks = [] ";
    let checks = DEFAULT_CONFIG.replace(line, "required_checks = [\"test\"] ");
    assert_ne!(checks, DEFAULT_CONFIG);
    for place in [Place::Remote, Place::Local] {
        let w = World::with(place, &checks, PEOPLE);
        let say = |who: &str, name: &str, outcome| {
            let at = Some(w.record(name).head);
            let new = NewCheck { task: Some(name.into()), commit: at, ..NewCheck::new("test", outcome) };
            w.by(who).record_check(&new).unwrap();
        };
        w.task("t1");
        let b = w.refused("t1", &missing, || w.agent("t1"));
        assert_eq!(
            (&b[0].checks[..], b[0].next[0].contains("spruce run --check test -- ")),
            (&["test".into()][..], true)
        );
        w.refused("t1", &missing, || w.dev().branch_merge_as_agent("t1", CLAUDE, &dry()));
        assert_eq!(w.mode("t1").reason.as_deref(), Some("missing_checks"));
        say("Claude", "t1", Outcome::Failure);
        w.refused("t1", &[BlockerKind::FailedChecks], || w.agent("t1"));
        // the last result counts, the agent's too; but not at another commit, and a branch cannot do without it
        say("Claude", "t1", Outcome::Success);
        assert!(w.mode("t1").eligible);
        let old = w.record("t1").head;
        w.push("Dev", &[("t1.txt", "2\n"), (".spruce/config.toml", DEFAULT_CONFIG)]);
        w.ready();
        let b = w.refused("t1", &missing, || w.agent("t1"));
        assert!(b[0].message.contains(&old[..7]), "it names the older one: {}", b[0].message);
        say("Claude", "t1", Outcome::Success);
        git(&w.dir, &["checkout", "-q", "HEAD~1", "--", ".spruce/config.toml"]);
        w.push("Dev", &[]);
        w.ready();
        say("Dev", "t1", Outcome::Success);
        // nor is it said for what is stacked on it
        w.task_of("Dev", "top", Some("t1"), &[("top.txt", "1\n")]);
        w.ready();
        let stack =
            || merge::merge_stack_as_agent(&w.dev(), "top".into(), CLAUDE).map(|o| o.data).map_err(MergeError::from);
        let b = w.refused("t1", &missing, stack);
        assert_eq!((b[0].branch.as_str(), w.record("top").status), ("top", Status::Open));
        say("Claude", "top", Outcome::Success);
        assert_eq!(stack().unwrap()["merged"], serde_json::json!(["t1", "top"]));
        assert_eq!(w.verify().violations, 0);
    }
}

#[test]
fn path_owners_are_not_the_agent_either() {
    let owners = "/pay/ dev@example.com bob@example.com\n";
    let w = World::new();
    w.change("rules", &[(".spruce/owners", owners)]);
    w.task_of("Dev", "t1", None, &[("pay/a", "1\n")]);
    w.ready();
    review::add(&w.dev(), "t1", Verdict::Approve, "mine").unwrap();
    assert!(w.dev().merge_blockers("t1", None).unwrap().is_empty(), "for a person it is enough");
    w.refused("t1", &[BlockerKind::MissingOwnerApprovals], || w.agent("t1"));
    review::add(&w.by("Bob"), "t1", Verdict::Approve, "ok").unwrap();
    let r = w.agent("t1").unwrap();
    assert_eq!(r.path_owners.unwrap().paths[0].approved_by, ["Bob <bob@example.com>"]);
    assert_eq!(kinds(&w.checked(&r.commit.unwrap())), [""; 0]);
}

#[test]
fn only_the_checked_head_lands() {
    let w = World::new();
    let old = w.task("t1");
    let at = |h: &str| MergeOpts { head: Some(h.into()), ..MergeOpts::default() };
    let new = w.push("Dev", &[("t1.txt", "2\n")]);
    // the one that was checked is ready, and would have landed for a program that names it
    for o in [at(&old), MergeOpts { dry_run: true, ..at(&old) }] {
        let e = w.stays(&["t1"], || w.dev().branch_merge_as_agent("t1", CLAUDE, &o));
        assert_eq!(e.slug(), "head_moved");
        let MergeError::Other(e) = e else { panic!("{e:?}") };
        assert_eq!(
            (e.code(), &e.data["head"], &e.data["expected_head"]),
            (5, &new.clone().into(), &old.clone().into())
        );
    }
    w.refused("t1", &[BlockerKind::NotReady], || w.agent("t1"));
    w.ready();
    // what is only here is not left behind
    put(w.dir.join("more.txt"), "x\n");
    let head = w.dev().head().unwrap();
    let e = w.stays(&["t1"], || w.dev().branch_merge_as_agent("t1", CLAUDE, &at(&head)));
    assert_eq!(e.slug(), "dirty");
    assert_eq!(w.mode("t1").reason, None, "(`spruce status` looks at the work tree)");
    std::fs::remove_file(w.dir.join("more.txt")).unwrap();
    let r = w.dev().branch_merge_as_agent("t1", CLAUDE, &at(&head)).unwrap().merged;
    assert_eq!(r.head, head);
    assert!(!git(&w.remote, &["for-each-ref", "refs/heads"]).contains("t1"), "the branch is gone");
}

// ---- stacks and retries

#[test]
fn a_stack_lands_whole_or_not_at_all() {
    let stack = |w: &World, top: &str| {
        merge::merge_stack_as_agent(&w.dev(), top.into(), CLAUDE).map(|o| o.data).map_err(MergeError::from)
    };
    let pair = |w: &World, files: &[(&str, &str)]| {
        w.task_of("Dev", "low", None, files);
        w.ready();
        w.task_of("Dev", "top", Some("low"), &[("top.txt", "1\n")]);
    };
    let w = World::new();
    pair(&w, &[("low.txt", "1\n")]);
    w.refused("low", &[BlockerKind::NotReady], || stack(&w, "top"));
    // alone, the upper one waits
    assert_eq!(w.mode("top").reason.as_deref(), Some("parent_open"));
    w.ready();
    let e = w.stays(&["low", "top"], || w.agent("top"));
    assert_eq!(e.slug(), "parent_open");
    let v = stack(&w, "top").unwrap();
    assert_eq!(v["merged"], serde_json::json!(["low", "top"]));
    for (i, name) in ["low", "top"].iter().enumerate() {
        assert_eq!(v["landings"][i]["agent_landing"]["sponsor"], SPONSOR);
        assert_eq!((w.by_agent(name), w.record(name).status), (Some(landed()), Status::Merged));
    }
    assert_eq!(w.verify().violations, 0);

    // the first would take the permission away from the second: neither lands
    for (file, text, kind) in [
        (".spruce/config.toml", config("agent = false"), OFF),
        (
            ".spruce/people.toml",
            PEOPLE.replace(
                "on_behalf_of = \"ann@example.com\"\n\n[[people]]\nname = \"Codex\"",
                "\n[[people]]\nname = \"Codex\"",
            ),
            NO_SPONSOR,
        ),
    ] {
        let w = World::new();
        pair(&w, &[(file, &text)]);
        w.ready();
        w.refused("low", &[kind], || stack(&w, "top"));
        // alone it may land what takes its own permission away
        w.agent("low").unwrap();
        w.refused("top", &[kind], || w.agent("top"));
    }

    // the second conflicts with main: the first does not land alone
    let w = World::new();
    pair(&w, &[("low.txt", "1\n")]);
    w.push("Dev", &[("a.txt", "mine\n")]);
    w.ready();
    git(&w.dir, &["switch", "-q", "--detach", "origin/main"]);
    w.change("other", &[("a.txt", "theirs\n")]);
    let e = w.stays(&["low", "top"], || stack(&w, "top"));
    assert_eq!(e.slug(), "conflict");
}

#[test]
fn a_landing_that_lost_the_race_asks_the_new_main() {
    let w = World::new();
    // what main will be when the agent's push arrives
    let before = w.main();
    let off = w.change("off", &[(".spruce/config.toml", &config("agent = false"))]);
    git(&w.remote, &["update-ref", "refs/heads/main", &before]);
    w.dev().fetch().unwrap();
    git(&w.dir, &["switch", "-q", "--detach", "origin/main"]);
    w.task("t1");
    let hook = w.remote.join("hooks/pre-receive");
    let script = format!(
        "#!/bin/sh\nrm -f hooks/pre-receive\nunset GIT_QUARANTINE_PATH GIT_OBJECT_DIRECTORY \
         GIT_ALTERNATE_OBJECT_DIRECTORIES\ngit update-ref refs/heads/main {off}\n"
    );
    put(hook.clone(), &script);
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    match w.agent("t1").unwrap_err() {
        MergeError::Policy { blockers } => assert_eq!(blockers[0].kind, OFF),
        e => panic!("{e:?}"),
    }
    assert!(!hook.exists(), "the push was tried");
    assert_eq!((w.main(), w.record("t1").status), (off, Status::Open));
}

// ---- what verify says afterwards

#[test]
fn a_landing_is_judged_by_the_main_right_before_it() {
    let w = World::new();
    w.task("t1");
    let good = w.agent("t1").unwrap().commit.unwrap();
    // the permission, the agent and its sponsor go: what landed stays allowed
    let only_dev = "[[people]]\nname = \"Dev\"\nemail = \"dev@example.com\"\n";
    w.change("off", &[(".spruce/config.toml", &config("agent = false")), (".spruce/people.toml", only_dev)]);
    let c = w.checked(&good);
    assert_eq!((kinds(&c), c.on_behalf_of.as_deref()), (vec![], Some(SPONSOR)));
    assert_eq!(w.verify().violations, 0);
    // a commit that allows itself what main did not: pushed round spruce, with everything spruce would write
    let trailers = |by: &str, sponsor: &str| {
        format!(
            "Spruce-Branch: x\nSpruce-Head: {good}\nSpruce-Author: Dev\nSpruce-Merged-By: {by}\n\
             Spruce-Landed-Via: agent\nSpruce-Sponsor: {sponsor}"
        )
    };
    let files = [(".spruce/config.toml", DEFAULT_CONFIG), (".spruce/people.toml", PEOPLE)];
    let own = w.force(&files, &format!("Let me in\n\n{}", trailers(AGENT, SPONSOR)));
    assert_eq!(kinds(&w.checked(&own)), ["no_meta", "agent_landed", "unknown_lander"]);
    // nor does it allow what comes after it: its change of the policy did not pass, and counts for nothing
    let next = w.force(&[("y.txt", "y")], &format!("And again\n\n{}", trailers(AGENT, SPONSOR)));
    assert_eq!(kinds(&w.checked(&next)), ["no_meta", "agent_landed", "unknown_lander"]);
    let warned: Vec<_> = w.verify().warnings.into_iter().map(|w| (w.kind, w.commit)).collect();
    assert_eq!(warned, vec![("policy_not_trusted".to_string(), own); 2], "the people and merge.agent");
    // a landing that passes takes it back, another allows it
    w.change("back", &[(".spruce/config.toml", &config("agent = false")), (".spruce/people.toml", only_dev)]);
    assert_eq!(w.verify().warnings, []);
    w.change("on", &[(".spruce/config.toml", DEFAULT_CONFIG), (".spruce/people.toml", PEOPLE)]);
    // allowed from here on; but not anyone, nor for anyone
    for (by, sponsor, want) in [
        (AGENT, SPONSOR, vec!["no_meta"]),
        (AGENT, "Dev <dev@example.com>", vec!["no_meta", "no_sponsor"]),
        ("Codex <codex@agents.example>", SPONSOR, vec!["no_meta", "no_sponsor"]),
        ("Claude <eve@example.com>", SPONSOR, vec!["no_meta", "unknown_lander"]),
        ("Dev <dev@example.com>", SPONSOR, vec!["no_meta", "unknown_lander"]),
    ] {
        let sha = w.force(&[("x.txt", &format!("{by}{sponsor}"))], &format!("X\n\n{}", trailers(by, sponsor)));
        assert_eq!(kinds(&w.checked(&sha)), want, "{by} for {sponsor}");
    }
    assert_eq!(kinds(&w.checked(&good)), [""; 0]);
}

#[test]
fn a_local_people_file_has_no_past() {
    let w = World::with(Place::Remote, DEFAULT_CONFIG, "");
    let local = w.dir.join(".git/spruce/people.toml");
    w.task("t1");
    w.refused("t1", &[UNKNOWN], || w.agent("t1"));
    put(local.clone(), PEOPLE);
    let sha = w.agent("t1").unwrap().commit.unwrap();
    let c = w.checked(&sha);
    assert_eq!((kinds(&c), c.role.as_deref()), (vec![], Some("agent")));
    // it says what it says today
    put(local.clone(), &PEOPLE.replace(CLAUDE, "other@agents.example"));
    assert_eq!(kinds(&w.checked(&sha)), ["unknown_lander"]);
    // without it (another clone, CI) nobody can tell who landed, but main still says that agents may
    std::fs::remove_file(&local).unwrap();
    let c = w.checked(&sha);
    assert_eq!((kinds(&c), c.role.as_deref(), w.attribution(&sha).sponsor.as_deref()), (vec![], None, Some(SPONSOR)));
    // main's own file wins as soon as it is there, for what lands then
    put(local, PEOPLE);
    w.change("people", &[(".spruce/people.toml", "[[people]]\nname = \"Dev\"\nemail = \"dev@example.com\"\n")]);
    w.task("t2");
    w.refused("t2", &[UNKNOWN], || w.agent("t2"));
    assert_eq!(w.verify().violations, 0);
}

/// On top of the commit `spruce init` made, which lets agents land and lists nobody.
#[test]
fn a_landing_that_registers_its_own_agent_does_not_pass() {
    let w = World::with(Place::Remote, DEFAULT_CONFIG, "");
    let local = w.dir.join(".git/spruce/people.toml");
    // the agent talks its own clone into it; the record and the trailers are as spruce writes them
    put(local.clone(), PEOPLE);
    w.task_of("Dev", "own", None, &[(".spruce/people.toml", PEOPLE)]);
    w.ready();
    let own = w.agent("own").unwrap().commit.unwrap();
    assert_eq!(kinds(&w.checked(&own)), [""; 0], "the local file is the policy where it is");
    // any other clone has only main, which did not list the agent before this landing
    std::fs::remove_file(&local).unwrap();
    let v = landing::verify_signed(&w.dev()).unwrap();
    let (c, j) = (&v.report.checked[0], &v.judged[0]);
    assert_eq!((kinds(c), &c.role, &c.on_behalf_of), (vec!["unknown_lander"], &None, &None));
    assert_eq!((v.report.violations, &j.judged_by), (1, &None));
    assert_eq!((j.by.landed_via.as_deref(), j.by.sponsor.as_deref()), (Some("agent"), Some(SPONSOR)));
    // so its list is not the policy: neither for what the agent lands next, nor when it is gone again
    assert!(!j.policy_change.as_ref().unwrap().trusted);
    assert_eq!(v.report.warnings.iter().map(|w| w.kind.as_str()).collect::<Vec<_>>(), ["policy_not_trusted"]);
    w.task("next");
    let next = w.agent("next").unwrap().commit.unwrap();
    assert_eq!(kinds(&w.checked(&next)), ["unknown_lander"]);
    w.task("gone");
    std::fs::remove_file(w.dir.join(".spruce/people.toml")).unwrap();
    w.push("Dev", &[]);
    w.ready();
    let gone = w.agent("gone").unwrap().commit.unwrap();
    for sha in [&own, &next, &gone] {
        assert_eq!(kinds(&w.checked(sha)), ["unknown_lander"]);
    }
    // a person lands the list: from there on the agent is known
    w.change("people", &[(".spruce/people.toml", PEOPLE)]);
    w.task("known");
    let known = w.agent("known").unwrap().commit.unwrap();
    assert_eq!(kinds(&w.checked(&known)), [""; 0]);
    assert_eq!((w.verify().violations, w.verify().warnings), (3, vec![]));
}

#[test]
fn a_people_file_that_comes_later_allows_nothing_from_before_it() {
    let w = World::with(Place::Remote, DEFAULT_CONFIG, "");
    let local = w.dir.join(".git/spruce/people.toml");
    put(local.clone(), PEOPLE);
    w.task("early");
    let early = w.agent("early").unwrap().commit.unwrap();
    std::fs::remove_file(&local).unwrap();
    assert_eq!(w.verify().violations, 0, "main has never listed anyone: landers are not checked");
    let people = w.change("people", &[(".spruce/people.toml", PEOPLE)]);
    assert_eq!(kinds(&w.checked(&early)), ["unknown_lander"]);
    // people who landed before the list are not checked, so somebody can bring it
    assert_eq!(kinds(&w.checked(&people)), [""; 0]);
    // where the local file still is, it speaks for the time before main's
    put(local, PEOPLE);
    assert_eq!(kinds(&w.checked(&early)), [""; 0]);
}

#[test]
fn old_records_are_read_and_an_undone_landing_is_forgotten() {
    let old = "format = 1\nname = \"t1\"\nauthor = \"Dev\"\ncreated = \"2026-12-01T00:00:00Z\"\nbase = \"b\"\n\
               status = \"merged\"\nhead = \"h\"\nmerged_as = \"c\"\nmerged_by = \"CM <cm@localhost>\"\n";
    let m: BranchMeta = toml::from_str(old).unwrap();
    assert_eq!(m.merged_by.as_deref(), Some("CM <cm@localhost>"));
    let w = World::with(Place::Local, DEFAULT_CONFIG, PEOPLE);
    // a file of its own, about this landing; branch.toml has nothing that older versions would drop
    w.task("kept");
    let sha = w.agent("kept").unwrap().commit.unwrap();
    let file = |name: &str| git(&w.dir, &["show", &format!("refs/spruce/branches/kept:{name}")]);
    assert!(file("agent_landing.toml").contains(&sha) && !file("branch.toml").contains("agent_landing"));
    // what is written later (here a review) leaves it alone
    review::add(&w.dev(), "kept", Verdict::Comment, "seen").unwrap();
    assert_eq!((w.by_agent("kept"), file("review.toml").contains("seen")), (Some(landed()), true));
    let list = branch::list(&w.dev(), true, false).unwrap().data;
    assert_eq!(list["branches"][0]["agent_landing"]["sponsor"], SPONSOR);
    for place in [Place::Local, Place::Remote] {
        let w = World::with(place, DEFAULT_CONFIG, PEOPLE);
        w.task("t1");
        w.agent("t1").unwrap();
        assert_eq!(w.by_agent("t1"), Some(landed()));
        // undone (with a remote: by a landing that takes it back, and the record goes on)
        oplog::undo(&w.dev(), None, false).unwrap();
        let m = w.record("t1");
        assert_eq!((m.status, m.merged_by, w.by_agent("t1")), (Status::Open, None, None));
        let files = git(&w.dir, &["ls-tree", "--name-only", "refs/spruce/branches/t1"]);
        assert_eq!(files.contains("agent_landing.toml"), place == Place::Remote, "{files}");
        // landed anew by a person: the agent's landing, still told in the record, is not taken for this one
        branch::switch(&w.dev(), Some("t1".into()), false).unwrap();
        w.push("Dev", &[("t1.txt", "2\n")]);
        w.ready();
        w.dev().branch_merge("t1", &MergeOpts::default()).unwrap();
        assert_eq!((w.record("t1").status, w.by_agent("t1")), (Status::Merged, None));
        let list = branch::list(&w.dev(), true, false).unwrap().data;
        assert!(list["branches"][0]["agent_landing"].is_null(), "{list}");
    }
}

// ---- setting up

#[test]
fn only_a_new_project_gets_the_permission() {
    let text = |w: &World| std::fs::read_to_string(w.dir.join(".spruce/config.toml")).unwrap();
    let again = |w: &World| {
        let r = setup::init(w.dir.clone(), None, None, DEFAULT_CONFIG, opts("Dev")).unwrap();
        assert_eq!(r.data["seeded_main"], false);
        r
    };
    let w = World::new();
    assert!(text(&w).lines().any(|l| l.starts_with("agent = true ")));
    assert_eq!(again(&w).data["landing"]["mode"], "agent");
    for line in ["agent = false", "#"] {
        let w = World::with(Place::Remote, &config(line), PEOPLE);
        let (before, main) = (text(&w), w.main());
        let r = again(&w);
        assert_eq!((text(&w), w.main()), (before, main));
        assert_eq!(r.data["landing"]["mode"], "manual");
        assert_eq!(r.human.contains("To let agents land"), line == "#", "{}", r.human);
    }
    // a project that had a history, or a config of its own, before spruce came
    for history in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("old");
        put(dir.join("a.txt"), "a\n");
        git(&dir, &["init", "-q", "-b", "main"]);
        if history {
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "-m", "old"]);
        } else {
            put(dir.join(".spruce/config.toml"), "[merge]\nrequired_approvals = 1\n");
        }
        let r = setup::init(dir.clone(), None, Some(tmp.path().join("r.git")), DEFAULT_CONFIG, opts("Dev")).unwrap();
        assert_eq!((&r.data["landing"]["mode"], &r.data["landing"]["setting"]), (&"manual".into(), &().into()));
        assert_eq!(dir.join(".spruce/config.toml").exists(), !history);
    }
}

/// What programs build as literals has the fields it had: this does not compile otherwise.
#[test]
fn literals_of_programs_still_build() {
    let identity = Identity { name: "A".into(), email: "a@example.com".into(), signing_key: None };
    let _ =
        Adopt { name: "n".into(), base: None, description: "d".into(), external_id: None, push: false, parent: None };
    let _ = MergeOpts {
        dry_run: false,
        offline: false,
        head: None,
        expect_main: None,
        expect_tree: None,
        auto_pull: true,
        trailers: vec![],
        local_only: false,
        gh: None,
        override_reason: None,
        commit_as: None,
    };
    let revision = "c0ffee".to_string();
    let _ = BranchMeta {
        format: 1,
        name: "n".into(),
        author: "A".into(),
        created: "2026-12-01T00:00:00Z".into(),
        base: revision.clone(),
        status: Status::Merged,
        head: revision.clone(),
        ready_head: None,
        merged_as: None,
        closed_reason: None,
        merged_by: None,
        external_id: None,
        parent: None,
        parent_head: None,
        structural: vec![],
        split_from: None,
        forked_from: None,
        revisions: vec![],
        conflicts: vec![],
        reverted: vec![],
        pr: None,
        policy_override: None,
        landed_review: None,
        description: "d".into(),
    };
    let _ = Merged {
        branch: "n".into(),
        commit: None,
        tree: revision.clone(),
        main_before: revision.clone(),
        head: revision.clone(),
        structural: vec![],
        ready: true,
        certified: true,
        stat: String::new(),
        journals: vec![],
        auto_pull: serde_json::Value::Null,
        policy_override: None,
        path_owners: None,
    };
    let landing = Landing {
        commit: revision,
        title: "t".into(),
        time: "2026-12-01T00:00:00Z".into(),
        branch: None,
        head: None,
        author: None,
        merged_by: "A".into(),
        merged_by_source: "committer".into(),
        journals: vec![],
        review: None,
    };
    let checked =
        Checked { landing, role: None, on_behalf_of: None, violations: vec![], accepted: None, record_pending: false };
    let _ = Report {
        checked: vec![checked],
        before_spruce: 0,
        people: false,
        people_file: None,
        verify_file: None,
        marks: vec![],
        violations: 0,
        accepted: 0,
        warnings: vec![],
    };
    let _ = config::Merge { structural: "builtin".into(), required_approvals: 0, required_checks: vec![] };
    let _ = PolicyOverride { reason: "r".into(), bypassed: vec![] };
    let _ = spruce_vcs_core::people::Person {
        name: "A".into(),
        email: "a@example.com".into(),
        role: spruce_vcs_core::people::Role::Agent,
        signing_key: identity.signing_key,
        on_behalf_of: None,
    };
}
