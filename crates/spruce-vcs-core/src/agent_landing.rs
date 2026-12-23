//! Landings by an agent (`spruce merge --agent <email>`, [`Repo::branch_merge_as_agent`]): who may, and why not.
//!
//! What allows one is on main, as it is right before the landing: `[merge] agent = true` in `.spruce/config.toml`, and an
//! entry in `.spruce/people.toml` with exactly that address, `role = "agent"` and `on_behalf_of` a person listed there.
//! (With no `people.toml` on main, the local one of [`people::LOCAL`] is read, as everywhere.) A branch's copy of these
//! files counts once it is on main; a personal config can only say no. The merge policy ([`crate::policy`]) is asked as
//! for everyone, with no override, and what the agent, the task's author and the identity of this clone say of the work
//! does not count, for the agent works under all three: not their approvals, and not that a requested fix is done while
//! nothing was committed since ([`crate::review::without`]). Results of checks do count, whoever recorded them.

use crate::config;
use crate::error::Result;
use crate::git::Git;
use crate::meta::{BranchMeta, Status};
use crate::people::{self, People, Person, Role, split_ident};
use crate::policy::{self, Blocker, BlockerKind};
use crate::repo::Repo;
use crate::review::Own;
use serde::{Deserialize, Serialize};

/// The value of [`AgentLanding::method`] and of the trailer [`VIA`].
pub const METHOD: &str = "agent";
/// The trailer that names the method of a landing; none: landed by whoever `Spruce-Merged-By` says, in the usual way.
pub const VIA: &str = "Spruce-Landed-Via";
/// The trailer that names the person an agent landed for.
pub const SPONSOR: &str = "Spruce-Sponsor";

/// In the record of a landing: an agent made it, allowed by main as it was right before.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct AgentLanding {
    /// [`METHOD`].
    pub method: String,
    /// `Name <email>`, as registered.
    pub agent: String,
    /// The person it acts for, `Name <email>`.
    pub sponsor: String,
}

impl AgentLanding {
    /// The trailers of the landing about it, after those of [`crate::meta::trailers`].
    pub(crate) fn trailers(&self) -> String {
        format!("{VIA}: {}\n{SPONSOR}: {}\n", self.method, self.sponsor)
    }

    /// `Claude <claude@example.com> for Ann <ann@example.com>`.
    pub fn human(&self) -> String {
        format!("{} for {}", self.agent, self.sponsor)
    }
}

/// The file in a task's metadata commit, next to `branch.toml`, that says an agent landed it. A file of its own: versions
/// of spruce that do not know it carry it along, and public copies of records ([`crate::record_public`]) are without it.
pub const FILE: &str = "agent_landing.toml";
const FORMAT: u32 = 1;

/// [`FILE`]. It is about one landing: undone, or landed anew by someone else, the task was not landed by the agent.
#[derive(Serialize, Deserialize)]
struct Recorded {
    #[serde(default)]
    format: u32,
    /// The landing commit.
    commit: String,
    method: String,
    agent: String,
    sponsor: String,
}

/// [`FILE`] for the landing `commit`, written: its name and blob.
pub(crate) fn record(repo: &Repo, commit: &str, l: &AgentLanding) -> Result<(String, String)> {
    let AgentLanding { method, agent, sponsor } = l.clone();
    let text = toml::to_string(&Recorded { format: FORMAT, commit: commit.into(), method, agent, sponsor })?;
    repo.check_record(FILE, text.as_bytes(), "")?;
    Ok((FILE.into(), repo.write_blob(text.as_bytes())?))
}

/// What [`FILE`] with this text says of the landing `m` has now.
fn recorded(m: &BranchMeta, text: Option<Vec<u8>>) -> Result<Option<AgentLanding>> {
    let Some(text) = text else { return Ok(None) };
    let r: Recorded = toml::from_str(&String::from_utf8_lossy(&text))?;
    crate::util::check_format("agent landing", &m.name, r.format, FORMAT)?;
    let now = m.status == Status::Merged && m.merged_as.as_deref() == Some(r.commit.as_str());
    Ok(now.then_some(AgentLanding { method: r.method, agent: r.agent, sponsor: r.sponsor }))
}

/// The agent's landing of the task `m`, from its record here; `None`: it is not landed, or was in the usual way.
pub(crate) fn of_task(repo: &Repo, m: &BranchMeta) -> Result<Option<AgentLanding>> {
    if m.status != Status::Merged {
        return Ok(None);
    }
    let found = repo.git.read_commit_files(&crate::meta::meta_ref(&m.name), &[FILE], &[])?;
    recorded(m, found.and_then(|mut f| f.files.remove(0)).map(|(_, text)| text))
}

/// [`of_task`] of many, each with its metadata commit, at once.
pub(crate) fn of_tasks(git: &Git, tasks: &[(BranchMeta, String)]) -> Result<Vec<Option<AgentLanding>>> {
    let landed = || tasks.iter().filter(|(m, _)| m.status == Status::Merged);
    let specs: Vec<String> = landed().map(|(_, c)| format!("{c}:{FILE}")).collect();
    let mut texts = if specs.is_empty() { vec![] } else { git.read_many(&specs)? }.into_iter();
    let one = |(m, _): &(BranchMeta, String)| match m.status {
        Status::Merged => recorded(m, texts.next().flatten()),
        _ => Ok(None),
    };
    tasks.iter().map(one).collect()
}

/// `[merge] agent` as it counts.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Setting {
    On,
    Off,
    /// The project was set up before the key existed, or keeps its config out of the tree.
    Unset,
    /// On for the project, off in the personal config of this clone.
    OffHere,
    Invalid(String),
}

impl Setting {
    /// What the config text of a commit of `main` says.
    fn of(config: Option<&str>, main: &str) -> Setting {
        match config.map(toml::from_str::<toml::Value>) {
            None => Setting::Unset,
            Some(Err(_)) => Setting::Invalid(format!("{} on {main} is not valid TOML", config::PATH)),
            Some(Ok(v)) => match config::agent_landing(&v, config::PATH) {
                Ok(Some(true)) => Setting::On,
                Ok(Some(false)) => Setting::Off,
                Ok(None) => Setting::Unset,
                Err(e) => Setting::Invalid(e.0.message),
            },
        }
    }
}

/// Two config texts say the same of whether agents land.
pub(crate) fn same_setting(a: Option<&str>, b: Option<&str>) -> bool {
    Setting::of(a, "main") == Setting::of(b, "main")
}

/// Why an agent may not land.
#[derive(Clone, Debug)]
pub(crate) struct Refused {
    pub kind: BlockerKind,
    pub message: String,
}

impl Refused {
    fn new(kind: BlockerKind, message: String) -> Refused {
        Refused { kind, message }
    }

    /// As a condition of the merge policy; what is missing is a person's to give.
    pub(crate) fn blocker(self, repo: &Repo, m: &BranchMeta, head: &str) -> Blocker {
        Blocker {
            kind: self.kind,
            branch: m.name.clone(),
            head: head.to_string(),
            ready_head: m.ready_head.clone(),
            approvals: 0,
            required_approvals: policy::required_approvals(repo, repo.main_head().as_deref()),
            message: self.message,
            next: vec![by_a_person(&m.name)],
            path_owners: None,
            threads: vec![],
            checks: vec![],
        }
    }
}

pub(crate) fn by_a_person(name: &str) -> String {
    format!("spruce merge {name}   # by a person")
}

/// What one commit of main says about landings by agents.
pub(crate) struct Rules {
    setting: Setting,
    /// `Err`: the file cannot be read.
    people: std::result::Result<Option<People>, String>,
    file: String,
}

/// The files [`Rules::now`] is made from, for [`Git::read_many`].
fn files(commit: &str) -> [String; 2] {
    [format!("{commit}:{}", config::PATH), format!("{commit}:{}", people::PATH)]
}

impl Rules {
    /// The rules now: of `main`, read through `git`, and what this clone's personal config says against them.
    pub(crate) fn now(repo: &Repo, git: &Git, main: &str) -> Result<Rules> {
        let mut found = git.read_many(&files(main))?.into_iter();
        let mut text = || found.next().flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
        let (config, people) = (text(), text());
        let mut rules = Rules::of(repo, config, people)?;
        let own = std::fs::read_to_string(repo.common_dir.join("spruce/config.toml")).unwrap_or_default();
        let own = toml::from_str::<toml::Value>(&own).ok();
        let own = own.and_then(|v| config::agent_landing(&v, "the personal config").ok().flatten());
        if rules.setting == Setting::On && own == Some(false) {
            rules.setting = Setting::OffHere;
        }
        Ok(rules)
    }

    /// The rules of a commit with these texts of its two files.
    fn of(repo: &Repo, config: Option<String>, in_main: Option<String>) -> Result<Rules> {
        let found = people::policy_file(repo, in_main, people::PATH, people::LOCAL)?;
        let file = found.as_ref().map_or(people::PATH.to_string(), |(_, f)| f.clone());
        let people = found.map(|(t, f)| People::parse_file(&t, &f).map_err(|e| e.0.message)).transpose();
        Ok(Rules::with(config.as_deref(), &repo.main, people, file))
    }

    /// The rules of the config text `config` and of the people of `file`.
    pub(crate) fn with(
        config: Option<&str>,
        main: &str,
        people: std::result::Result<Option<People>, String>,
        file: String,
    ) -> Rules {
        Rules { setting: Setting::of(config, main), people, file }
    }

    /// There is a people file (or a broken one); `false`: nobody can tell who the lander is.
    pub(crate) fn knows_people(&self) -> bool {
        !matches!(self.people, Ok(None))
    }

    /// Main lets agents land.
    pub(crate) fn allowed(&self, main: &str) -> std::result::Result<(), Refused> {
        let why = match &self.setting {
            Setting::On => return Ok(()),
            Setting::Off => format!("people land here, not agents: merge.agent = false on {main}"),
            Setting::OffHere => "people land here, not agents: merge.agent = false in the personal config".into(),
            Setting::Invalid(e) => format!("agents cannot land: {e}"),
            Setting::Unset => format!(
                "people land here: merge.agent is not set in {} on {main}. To let agents land verified work, a person \
                 lands `agent = true` under [merge] there and registers the agent in {}",
                config::PATH,
                people::PATH
            ),
        };
        Err(Refused::new(BlockerKind::AgentLandingOff, why))
    }

    /// Whether `email` may land, and for whom.
    pub(crate) fn check(&self, main: &str, email: &str) -> std::result::Result<AgentLanding, Refused> {
        self.allowed(main)?;
        self.registered(email)
    }

    /// The agent registered with exactly this address (in any case), and its sponsor.
    pub(crate) fn registered(&self, email: &str) -> std::result::Result<AgentLanding, Refused> {
        let not = |why: String| Err(Refused::new(BlockerKind::AgentNotRegistered, why));
        let people = match &self.people {
            Ok(p) => p.as_ref(),
            Err(e) => return not(format!("who may land cannot be read: {e}")),
        };
        // not `People::find`: a name or a key is no proof of who asks
        let found = people.and_then(|p| {
            Some((p, p.people.iter().find(|x| !x.email.is_empty() && x.email.eq_ignore_ascii_case(email.trim()))?))
        });
        let Some((people, who)) = found else {
            return not(format!(
                "no agent with the address '{}' is registered in {}: a person adds it there with role = \"agent\" and \
                 on_behalf_of = \"<their address>\", and lands that",
                one(email),
                self.file
            ));
        };
        match who.role {
            Role::Agent => sponsored(people, who, &self.file),
            role => not(format!(
                "{} is registered as {} in {}, not as an agent: it lands without --agent",
                ident(who),
                role.as_str(),
                self.file
            )),
        }
    }

    fn agents(&self) -> Vec<&Person> {
        let all = self.people.iter().flatten().flat_map(|p| &p.people);
        all.filter(|p| p.role == Role::Agent && !p.email.is_empty()).collect()
    }
}

fn sponsored(people: &People, who: &Person, file: &str) -> std::result::Result<AgentLanding, Refused> {
    if let Some(s) = people.sponsor(who) {
        return Ok(AgentLanding { method: METHOD.into(), agent: ident(who), sponsor: ident(s) });
    }
    let why = match who.on_behalf_of.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        None => "has no on_behalf_of".to_string(),
        Some(w) => format!("acts for '{}', who is not listed as a person", one(w)),
    };
    let message = format!("{} {why} in {file}: the person who answers for it adds themselves there", ident(who));
    Err(Refused::new(BlockerKind::NoSponsor, message))
}

/// `s` on one line: it goes into trailers and messages.
fn one(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ident(p: &Person) -> String {
    one(&format!("{} <{}>", p.name, p.email))
}

/// An agent of the people file, for [`LandingMode`].
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RegisteredAgent {
    pub name: String,
    pub email: String,
    /// The person it acts for, `Name <email>`.
    pub sponsor: Option<String>,
    /// It has a sponsor: main's rules let it land what the merge policy lets land.
    pub eligible: bool,
    /// Why it is not.
    pub message: Option<String>,
}

/// Something in the way of a landing by an agent.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Obstacle {
    /// A [`BlockerKind`], or the `error.kind` the landing would end with (`dirty`, `unpushed`, `parent_open`, ...).
    pub kind: String,
    pub message: String,
    pub next: Vec<String>,
}

impl Obstacle {
    pub(crate) fn new(kind: &str, message: impl Into<String>, next: &[&str]) -> Obstacle {
        Obstacle { kind: kind.into(), message: message.into(), next: next.iter().map(|s| s.to_string()).collect() }
    }
}

impl From<&Blocker> for Obstacle {
    fn from(b: &Blocker) -> Obstacle {
        Obstacle { kind: b.kind.as_str().into(), message: b.message.clone(), next: b.next.clone() }
    }
}

/// Who lands here, people or also agents, and what is in an agent's way (`landing` of `spruce status`). As this clone
/// knows main: a landing fetches and asks again.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LandingMode {
    /// `agent`: registered agents land too; `manual`: only people do.
    pub mode: String,
    /// `merge.agent` on main; `None`: not set (or no boolean).
    pub setting: Option<bool>,
    /// An agent could land now: the task of this branch, or without one any task that is ready.
    pub eligible: bool,
    /// The first of `blockers`: its kind and message.
    pub reason: Option<String>,
    pub message: Option<String>,
    /// The agents registered on main.
    pub agents: Vec<RegisteredAgent>,
    pub blockers: Vec<Obstacle>,
    /// The addresses `eligible` is about.
    #[serde(skip)]
    pub(crate) landers: Vec<String>,
}

/// The task [`mode`] is asked about.
pub(crate) struct Task<'a> {
    pub meta: &'a BranchMeta,
    pub record: &'a str,
    /// What the merge policy has against it for everyone.
    pub blockers: &'a [Blocker],
    /// What else a landing would stop at here.
    pub other: Vec<Obstacle>,
}

impl LandingMode {
    pub fn is_agent(&self) -> bool {
        self.mode == METHOD
    }

    /// One more thing in the way, after the others.
    pub(crate) fn block(&mut self, o: Obstacle) {
        self.reason.get_or_insert_with(|| o.kind.clone());
        self.message.get_or_insert_with(|| o.message.clone());
        self.eligible = false;
        self.blockers.push(o);
    }

    /// For people, on one line.
    pub fn line(&self) -> String {
        let why = self.message.as_deref().unwrap_or_default();
        if !self.is_agent() {
            return format!("landing: manual; {why}");
        }
        let who = self.agents.iter().filter(|a| a.eligible);
        let who: Vec<String> =
            who.map(|a| format!("{} <{}> for {}", a.name, a.email, a.sponsor.as_deref().unwrap_or_default())).collect();
        let who = if who.is_empty() { String::new() } else { format!(" ({})", who.join(", ")) };
        match self.eligible {
            true => format!("landing: agent{who}, nothing in the way"),
            false => format!("landing: agent{who}, blocked: {why}"),
        }
    }

    /// The landing of `name` at `head`, for the agent to run.
    pub(crate) fn command(&self, name: &str, head: &str) -> String {
        let who = match self.landers.as_slice() {
            [one] => crate::util::sh_quote(one),
            _ => "<your registered email>".into(),
        };
        format!("spruce merge {name} --agent {who} --head {head}   # by that agent, once the checks pass at this head")
    }
}

/// See [`LandingMode`]. Nothing here is an error: what cannot be read is a reason.
pub(crate) fn mode(repo: &Repo, task: Option<Task>) -> LandingMode {
    let main = repo.main_head();
    let rules = main.as_deref().map(|m| Rules::now(repo, &repo.git, m)).transpose();
    let mut found = LandingMode {
        mode: "manual".into(),
        setting: None,
        eligible: false,
        reason: None,
        message: None,
        agents: vec![],
        blockers: vec![],
        landers: vec![],
    };
    match rules {
        Ok(Some(rules)) => look(repo, &rules, task, &mut found),
        Ok(None) => found.blockers.push(Obstacle::new("no_main", format!("no {} yet", repo.main), &[])),
        Err(e) => found.blockers.push(Obstacle::new(&e.slug, e.message.clone(), &[])),
    }
    found.eligible = found.is_agent() && found.blockers.is_empty();
    found.reason = found.blockers.first().map(|b| b.kind.clone());
    found.message = found.blockers.first().map(|b| b.message.clone());
    found
}

fn look(repo: &Repo, rules: &Rules, task: Option<Task>, found: &mut LandingMode) {
    found.setting = match rules.setting {
        Setting::On | Setting::OffHere => Some(true),
        Setting::Off => Some(false),
        _ => None,
    };
    let mut can: Vec<AgentLanding> = vec![];
    let mut cannot: Option<Refused> = None;
    for a in rules.agents() {
        let r = rules.registered(&a.email);
        found.agents.push(RegisteredAgent {
            name: one(&a.name),
            email: one(&a.email),
            sponsor: r.as_ref().ok().map(|l| l.sponsor.clone()),
            eligible: r.is_ok(),
            message: r.as_ref().err().map(|e| e.message.clone()),
        });
        match r {
            Ok(l) => can.push(l),
            Err(e) => cannot = cannot.or(Some(e)),
        }
    }
    let obstacle = |r: Refused| Obstacle::new(r.kind.as_str(), r.message, &[]);
    if let Err(r) = rules.allowed(&repo.main) {
        return found.blockers.push(obstacle(r));
    }
    found.mode = METHOD.into();
    if can.is_empty() {
        let none = || {
            let e = rules.people.as_ref().err().map(|e| format!("who may land cannot be read: {e}"));
            let e = e.unwrap_or_else(|| {
                format!(
                    "no agent is registered in {}: a person adds it there with role = \"agent\" and on_behalf_of = \
                     \"<their address>\", and lands that",
                    rules.file
                )
            });
            Refused::new(BlockerKind::AgentNotRegistered, e)
        };
        return found.blockers.push(obstacle(cannot.unwrap_or_else(none)));
    }
    let email = |l: &AgentLanding| split_ident(&l.agent).1;
    let Some(t) = task else {
        found.landers = can.iter().map(email).collect();
        return;
    };
    found.blockers = state_of(repo, t.meta);
    found.blockers.extend(t.other);
    // what one of them says of its own work is nothing to itself
    let mut first: Option<Vec<Obstacle>> = None;
    for l in &can {
        let left: Vec<Obstacle> = match own_blockers(repo, t.meta, t.record, l) {
            Ok(Some(b)) => b.iter().map(Obstacle::from).collect(),
            Ok(None) => t.blockers.iter().map(Obstacle::from).collect(),
            Err(e) => vec![Obstacle::new(&e.slug, e.message.clone(), &[])],
        };
        match left.is_empty() {
            true => found.landers.push(email(l)),
            false => first = first.or(Some(left)),
        }
    }
    if found.landers.is_empty() {
        found.blockers.extend(first.unwrap_or_default());
    }
}

/// What a landing stops at before the merge policy is asked.
fn state_of(repo: &Repo, m: &BranchMeta) -> Vec<Obstacle> {
    let name = &m.name;
    let parent = crate::stack::parent(repo, m).ok().flatten().filter(|p| p.status == Status::Open);
    match m.status {
        Status::Merged => vec![Obstacle::new("already_merged", format!("{name} is already merged"), &[])],
        Status::Closed => vec![Obstacle::new("closed", format!("{name} is closed"), &[])],
        Status::Open if !m.conflicts.is_empty() => {
            let e = crate::meta::unresolved(m);
            vec![Obstacle::new(&e.slug, e.message.clone(), &["spruce resolve <path>"])]
        }
        Status::Open => {
            let open = parent.map(|p| {
                let why = format!("{name} is stacked on {}, which is not merged yet", p.name);
                Obstacle::new("parent_open", why, &[&format!("spruce branch show {}", p.name)])
            });
            open.into_iter().collect()
        }
    }
}

/// The merge policy for a landing by `l`, when something said of the work may not count for it; `None`: it is as for
/// everyone.
fn own_blockers(repo: &Repo, m: &BranchMeta, record: &str, l: &AgentLanding) -> Result<Option<Vec<Blocker>>> {
    let own = Own::of(repo, m, record, &l.agent)?;
    if m.status != Status::Open || own.is_nobody() {
        return Ok(None);
    }
    Ok(Some(policy::standing_without(repo, m, record, &own)?.blockers))
}
