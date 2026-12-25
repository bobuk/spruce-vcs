//! The agents: which of the four are here, whether spruce's hooks and instructions are where each reads them, and whether
//! those are the ones this spruce installs. The definitions are those of `spruce agent install`. No agent is started.

use super::machine::{Compared, compared, found_program, program_of};
use super::*;
use crate::agent::{CLAUDE, CLAUDE_LOCAL, OLD_SKILLS, SKILL};
use crate::agents::{ADAPTERS, Adapter, Own, codex, cursor, gemini};
use std::os::fd::AsRawFd;

/// The agents doctor knows, with the names of their programs.
const AGENTS: [(&Adapter, &[&str]); 4] = [
    (&CLAUDE, &["claude"]),
    (&codex::ADAPTER, &["codex"]),
    (&gemini::ADAPTER, &["gemini"]),
    (&cursor::ADAPTER, &["cursor-agent", "cursor"]),
];

const GLOBAL: &str = "global";
const PROJECT: &str = "project";
const LOCAL: &str = "local";

/// One agent, as its files are now.
#[derive(Clone)]
pub struct Found {
    pub adapter: &'static Adapter,
    program: Option<PathBuf>,
    /// The user has a configuration of it.
    configured: Option<PathBuf>,
    pub hooks: Vec<Hooks>,
    pub skills: Vec<Skill>,
}

/// A file that may hold hooks.
#[derive(Clone)]
pub struct Hooks {
    pub scope: &'static str,
    pub path: PathBuf,
    pub state: State,
}

#[derive(Clone)]
pub enum State {
    /// There is no such file, or no hook of spruce's in it.
    None,
    /// `commented`: with comments, which spruce does not write back.
    Ours { own: Vec<Hook>, commented: bool },
    /// Not readable as a config: where (line, column); `ours`: spruce's hooks seem to be in it.
    Malformed { at: Option<(usize, usize)>, ours: bool },
}

/// One of spruce's hooks in a config.
#[derive(Clone)]
pub struct Hook {
    event: String,
    pub command: String,
    /// It runs when and as long as the one spruce installs.
    stock: bool,
}

/// A place for the instructions.
#[derive(Clone)]
pub struct Skill {
    pub scope: &'static str,
    pub path: PathBuf,
    pub state: Text,
    /// Of old ones: another agent with hooks in this place that reads the same file.
    other: Option<&'static Adapter>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    Missing,
    Current,
    /// As an earlier spruce installed it: nobody touched it since.
    Old,
    Edited,
    /// Not even the head of the instructions is there.
    Malformed,
}

pub fn text_of(path: &Path) -> Text {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Text::Missing,
        Err(_) => return Text::Malformed,
    };
    if bytes == SKILL.as_bytes() {
        Text::Current
    } else if OLD_SKILLS.contains(&sha1_smol::Sha1::from(&bytes).digest().to_string().as_str()) {
        Text::Old
    } else if bytes.starts_with(b"---\nname: spruce\n") {
        Text::Edited
    } else {
        Text::Malformed
    }
}

/// JSON with the comments Gemini CLI allows blanked out; `None`: there are none.
fn without_comments(text: &str) -> Option<String> {
    let (mut out, mut chars, mut found) = (String::with_capacity(text.len()), text.chars().peekable(), false);
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match (quoted, c, chars.peek()) {
            (true, '\\', _) => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            (_, '"', _) => quoted = !quoted,
            (false, '/', Some('/')) => {
                found = true;
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
                continue;
            }
            (false, '/', Some('*')) => {
                found = true;
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push(c);
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    found.then_some(out)
}

/// The hooks in one file.
pub fn state_of(a: &Adapter, path: &Path) -> State {
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            return State::None;
        }
        Err(_) => return State::Malformed { at: None, ours: false },
    };
    let ours = text.contains(&format!("agent hook {}", a.name));
    let plain = if a.name == gemini::ADAPTER.name { without_comments(&text) } else { None };
    let commented = plain.is_some();
    let text = plain.unwrap_or(text);
    if text.trim().is_empty() {
        return State::None;
    }
    let settings: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return State::Malformed { at: Some((e.line(), e.column())), ours },
    };
    let table = &settings["hooks"];
    let lists = table.as_object().is_none_or(|t| a.events.iter().all(|(e, ..)| t.get(*e).is_none_or(Value::is_array)));
    if !settings.is_object() || !(table.is_null() || table.is_object()) || !lists {
        return State::Malformed { at: None, ours };
    }
    let own: Vec<Hook> = a.own_hooks(&settings).into_iter().map(|o| hook(a, o)).collect();
    if own.is_empty() { State::None } else { State::Ours { own, commented } }
}

fn hook(a: &Adapter, o: Own) -> Hook {
    // no matcher, an empty one and `*` all mean every tool
    let every = |m: Option<&str>| m.is_none_or(|m| matches!(m, "" | "*"));
    let known = a.events.iter().find(|(e, ..)| *e == o.event);
    let stock = known
        .is_some_and(|(_, m, t)| every(*m) == every(o.matcher.as_deref()) && o.timeout.is_none_or(|own| own >= *t));
    Hook { stock: stock && program_of(&o.command, &tail(a)).is_some(), event: o.event, command: o.command }
}

/// What follows the program in the command of a hook.
pub fn tail(a: &Adapter) -> String {
    format!(" agent hook {}", a.name)
}

/// Look at the files of every agent: the user's, and those of the project with this root.
pub fn look(root: Option<&Path>) -> Vec<Found> {
    AGENTS.iter().map(|(a, programs)| look_at(a, programs, root)).collect()
}

fn look_at(a: &'static Adapter, programs: &[&str], root: Option<&Path>) -> Found {
    let (mut hooks, mut skills) = (vec![], vec![]);
    let mut add = |scope, dir: Option<&Path>| {
        if let Ok(path) = a.config_path_in(dir)
            && !hooks.iter().any(|h: &Hooks| h.path == path)
        {
            let local = path.with_file_name(CLAUDE_LOCAL);
            hooks.push(Hooks { scope, state: state_of(a, &path), path });
            if dir.is_some() && a.name == CLAUDE.name {
                hooks.push(Hooks { scope: LOCAL, state: state_of(a, &local), path: local });
            }
        }
        if let Ok(d) = a.skill_dir_in(dir) {
            let path = d.join("SKILL.md");
            if !skills.iter().any(|s: &Skill| s.path == path) {
                let state = text_of(&path);
                let other = if state == Text::Old { a.shares_skill_with(dir) } else { None };
                skills.push(Skill { scope, path, state, other });
            }
        }
    };
    add(GLOBAL, None);
    if root.is_some() {
        add(PROJECT, root);
    }
    // (Antigravity keeps its files in ~/.gemini too)
    let own_config = |d: PathBuf| if a.name == gemini::ADAPTER.name { d.join(a.file) } else { d };
    let configured = (a.config_dir)(None).ok().map(own_config).filter(|p| p.exists());
    Found { adapter: a, program: programs.iter().find_map(|p| machine::in_path(p)), configured, hooks, skills }
}

impl Found {
    fn is_here(&self) -> bool {
        self.program.is_some() || self.configured.is_some()
    }

    /// The places with spruce's hooks.
    pub fn installed(&self) -> impl Iterator<Item = (&Hooks, &Vec<Hook>)> {
        self.hooks.iter().filter_map(|h| match &h.state {
            State::Ours { own, .. } => Some((h, own)),
            _ => None,
        })
    }

    pub fn installed_in(&self, scope: &str) -> bool {
        self.installed().any(|(h, _)| h.scope == scope || scope == PROJECT && h.scope == LOCAL)
    }
}

impl Hooks {
    /// Events without a hook of spruce's.
    pub fn missing(&self, a: &Adapter) -> Vec<&'static str> {
        let State::Ours { own, .. } = &self.state else { return vec![] };
        a.events.iter().map(|(e, ..)| *e).filter(|e| !own.iter().any(|h| h.event == *e)).collect()
    }

    /// The one command all of them run, as spruce writes it.
    pub fn command(&self) -> Option<&str> {
        let State::Ours { own, .. } = &self.state else { return None };
        let first = own.first()?;
        own.iter().all(|h| h.stock && h.command == first.command).then_some(first.command.as_str())
    }
}

/// Files spruce installs in the project that git tracks.
pub fn tracked(root: &Path, limit: Limit) -> Option<Vec<String>> {
    let mut c = git(root);
    c.args(["ls-files", "-z", "--"]);
    for a in look_paths(root) {
        c.arg(format!(":(top,literal){a}"));
    }
    Some(limit.run(&mut c).text()?.split_terminator('\0').map(String::from).collect())
}

fn look_paths(root: &Path) -> Vec<String> {
    let mut all = vec![];
    for (a, _) in &AGENTS {
        all.extend(a.config_path_in(Some(root)).ok());
        all.extend(a.skill_dir_in(Some(root)).ok().map(|d| d.join("SKILL.md")));
    }
    all.push(root.join(".claude").join(CLAUDE_LOCAL));
    let mut all: Vec<String> =
        all.iter().filter_map(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().into_owned()).collect();
    all.sort();
    all.dedup();
    all
}

fn is_tracked(f: &Facts, path: &Path) -> bool {
    let rel = f.root().and_then(|r| path.strip_prefix(r).ok().map(|p| p.to_string_lossy().into_owned()));
    rel.is_some_and(|r| f.tracked.iter().flatten().any(|t| *t == r))
}

/// The absolute programs hooks run.
pub fn programs(f: &Facts) -> Vec<PathBuf> {
    let of = |a: &Found| -> Vec<PathBuf> {
        let own = a.installed().flat_map(|(_, own)| own);
        own.filter_map(|h| program_of(&h.command, &tail(a.adapter))).filter(|p| p.is_absolute()).collect()
    };
    f.agents.iter().flat_map(of).collect()
}

/// `agent install codex --global`, for a scope.
fn setup(what: &str, a: &Adapter, scope: &str) -> String {
    let flag = match scope {
        GLOBAL => " --global",
        LOCAL => " --local",
        _ => "",
    };
    format!("agent {what} {}{flag}", a.name)
}

/// Take spruce's hooks out of a place and put them there again. What was changed by hand in the instructions is kept
/// beside: both steps would lose it.
fn reinstall(me: &str, a: &Found, scope: &'static str, absolute: bool) -> String {
    let at = if scope == GLOBAL { GLOBAL } else { PROJECT };
    let edited = a.skills.iter().find(|s| s.scope == at && matches!(s.state, Text::Edited | Text::Malformed));
    let keep = edited.map(|s| format!("{} && ", put_beside(&s.path))).unwrap_or_default();
    let flag = if absolute && scope != GLOBAL { " --absolute" } else { "" };
    let (off, on) = (setup("uninstall", a.adapter, scope), setup("install", a.adapter, scope));
    format!("{keep}{me} {off} && {me} {on}{flag}")
}

/// The command that moves instructions somebody changed out of the folder spruce writes to and removes.
fn put_beside(skill: &Path) -> String {
    let dir = skill.parent().and_then(Path::parent).unwrap_or(Path::new("/"));
    let free = (0..).map(|n| if n == 0 { "spruce-edited.md".into() } else { format!("spruce-edited-{n}.md") });
    let to = free.map(|n| dir.join(n)).find(|p| std::fs::symlink_metadata(p).is_err()).unwrap_or_default();
    format!("mv {} {}", arg(skill), arg(&to))
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink())
}

// ---- checks ----

pub fn checks(f: &Facts) -> Vec<Check> {
    f.agents.iter().flat_map(|a| of_agent(f, a)).collect()
}

fn of_agent(f: &Facts, a: &Found) -> Vec<Check> {
    let (name, title) = (a.adapter.name, a.adapter.title);
    let id = |part: &str| format!("agent.{name}{part}");
    // what is wrong for an agent that is not here is in nobody's way
    let most = if a.is_here() { Severity::Blocker } else { Severity::Warning };
    let of_it = |all: Vec<Check>| all.into_iter().map(|c| c.of(name).at_most(most)).collect();
    let mut all = vec![];
    if (a.adapter.config_dir)(None).is_err() {
        let why = "HOME is not set: the files of this user cannot be found";
        all.push(Check::incomplete(id(""), GLOBAL, "no_home", why).run("export HOME=\"$(cd ~ && pwd)\""));
    } else if let Some(p) = &a.program {
        all.push(Check::ok(id(""), GLOBAL, "found", format!("{title} is installed")).at(p));
    } else if let Some(p) = &a.configured {
        let why = format!("{title} has a configuration here, but its program is not in PATH");
        all.push(Check::ok(id(""), GLOBAL, "configured", why).at(p));
    } else {
        all.push(Check::not_applicable(
            id(""),
            GLOBAL,
            format!("{title} is not here: nothing has to be installed for it"),
        ));
    }
    all.extend(a.hooks.iter().filter_map(|h| hooks_check(f, a, h)));
    if !a.is_here() && a.installed().next().is_none() {
        return of_it(all);
    }
    let me = me(f);
    if a.installed().next().is_none() && !a.hooks.iter().any(|h| matches!(h.state, State::Malformed { .. })) {
        let why = format!("{title} has no hooks of spruce's: its steps are not in the journal");
        let mut c = Check::warning(id(".hooks"), GLOBAL, "missing", why)
            .run(format!("{me} {}", setup("install", a.adapter, GLOBAL)));
        c.path = a.hooks.iter().find(|h| h.scope == GLOBAL).map(|h| h.path.clone());
        all.push(c);
    }
    all.extend(a.installed().flat_map(|(h, own)| command_check(f, a, h, own)));
    all.extend(skill_checks(f, a));
    let places: Vec<&Hooks> = a.installed().map(|(h, _)| h).collect();
    if places.len() > 1 {
        all.push(duplicate(f, a, &places));
    }
    of_it(all)
}

fn hooks_check(f: &Facts, a: &Found, h: &Hooks) -> Option<Check> {
    let id = format!("agent.{}.hooks", a.adapter.name);
    let me = me(f);
    let own = match &h.state {
        State::None => return None,
        State::Malformed { at, ours } => {
            let at = at.map(|(l, c)| format!(" (line {l}, column {c})")).unwrap_or_default();
            if !*ours && !a.is_here() {
                return None;
            }
            let what = if *ours { ": no hook in it works" } else { "" };
            let why = format!("this configuration cannot be read{at}{what}; correct it by hand, then install again");
            let kind = if *ours { Check::blocker } else { Check::warning };
            let c = kind(id, h.scope, "malformed", why).at(&h.path);
            return Some(c.run(format!("{me} {}", setup("install", a.adapter, h.scope))));
        }
        State::Ours { own, .. } => own,
    };
    let missing = h.missing(a.adapter);
    let absolute = own.iter().any(|o| program_of(&o.command, &tail(a.adapter)).is_some_and(|p| p.is_absolute()));
    let again = reinstall(&me, a, h.scope, absolute);
    let mut why = vec![];
    let mut repeated: Vec<&str> = vec![];
    for (n, x) in own.iter().enumerate() {
        if own[..n].iter().any(|y| y.event == x.event) && !repeated.contains(&x.event.as_str()) {
            repeated.push(&x.event);
        }
    }
    let (changed, repeated) = (h.command().is_none(), one_of(a.adapter, &repeated));
    if !missing.is_empty() {
        why.push(format!("no hook for {}: these steps are not in the journal", missing.join(", ")));
    }
    if changed {
        why.push("some hooks are not as spruce installs them (command, matcher or a shorter timeout)".into());
    }
    if !repeated.is_empty() {
        why.push(format!("more than one hook for {}: each runs", repeated.join(", ")));
    }
    let c = match (changed, repeated.is_empty(), missing.is_empty()) {
        (false, true, true) => Check::ok(id, h.scope, "complete", format!("{} hooks", own.len())),
        (true, ..) => {
            why.push("the command puts spruce's own in their place".into());
            Check::warning(id, h.scope, "changed", why.join("\n")).run(again)
        }
        (_, false, _) => Check::warning(id, h.scope, "duplicate", why.join("\n")).run(again),
        _ if is_tracked(f, &h.path) || is_link(&h.path) || matches!(h.state, State::Ours { commented: true, .. }) => {
            why.push(
                if is_tracked(f, &h.path) {
                    "git tracks this file: commit it after"
                } else if is_link(&h.path) {
                    "this is a link, which --fix leaves alone"
                } else {
                    "take the comments out first: spruce does not write them back"
                }
                .into(),
            );
            let install = setup("install", a.adapter, h.scope);
            let flag = if absolute && h.scope != GLOBAL { " --absolute" } else { "" };
            Check::warning(id, h.scope, "partial", why.join("\n")).run(format!("{me} {install}{flag}"))
        }
        _ => Check::warning(id, h.scope, "partial", why.join("\n")).run(format!("{me} doctor --fix")),
    };
    Some(c.at(&h.path))
}

/// Names of events as spruce knows them: what else a file holds is not repeated.
fn one_of(a: &Adapter, events: &[&str]) -> Vec<&'static str> {
    a.events.iter().map(|(e, ..)| *e).filter(|e| events.contains(e)).collect()
}

/// Whether what the hooks run is there, and is this version.
fn command_check(f: &Facts, a: &Found, h: &Hooks, own: &[Hook]) -> Option<Check> {
    let id = format!("agent.{}.command", a.adapter.name);
    let mut programs: Vec<PathBuf> = own.iter().filter_map(|o| program_of(&o.command, &tail(a.adapter))).collect();
    programs.sort();
    programs.dedup();
    let me = me(f);
    let again = |p: &Path| reinstall(&me, a, h.scope, p.is_absolute());
    let one = |p: &PathBuf| {
        let Some(there) = found_program(f, p) else {
            let why = if p.is_absolute() {
                "the program these hooks run is not there: every one fails"
            } else {
                "these hooks run spruce from PATH, where it is not: every one fails"
            };
            let c = Check::blocker(&id, h.scope, "unavailable", why).at(p);
            return if p.is_absolute() {
                c.run(again(p))
            } else {
                let dir = f.exe.parent().unwrap_or(Path::new("/"));
                c.run(format!("export PATH={}:\"$PATH\"", arg(dir)))
            };
        };
        match compared(f, &there) {
            Compared::Same => Check::ok(&id, h.scope, "available", "the hooks run this version"),
            Compared::Other(v) => {
                let why = format!("the hooks run spruce {v}, while {} is running", env!("SPRUCE_VERSION"));
                let c = Check::warning(&id, h.scope, "other_version", why);
                if p.is_absolute() { c.run(again(p)) } else { c.run("command -v spruce") }
            }
            Compared::Unknown => {
                Check::incomplete(&id, h.scope, "unknown", "the program these hooks run does not say its version")
                    .run(format!("{} --version", arg(&there)))
            }
        }
        .at(there)
    };
    // the worst of them; with none the hooks were changed, which their own check says
    programs.iter().map(one).max_by_key(|c| (c.severity, c.status == Status::Checked))
}

fn skill_checks(f: &Facts, a: &Found) -> Vec<Check> {
    let id = format!("agent.{}.instructions", a.adapter.name);
    let me = me(f);
    // the hooks the instructions of a place come with: Claude Code's local ones have those of the project
    let hooks_of = |scope: &str| {
        let mut own = a.installed().map(|(h, _)| h.scope).filter(|s| *s == scope || scope == PROJECT && *s == LOCAL);
        own.next()
    };
    let mut all = vec![];
    for s in &a.skills {
        let install = hooks_of(s.scope).map(|scope| format!("{me} {}", setup("install", a.adapter, scope)));
        let mut c = match s.state {
            Text::Missing => continue,
            Text::Current => Check::ok(&id, s.scope, "current", "the instructions of this version"),
            Text::Old => {
                let why = "the instructions are those of an older spruce, as it installed them: the agent does not know of \
                           newer commands";
                let mut c = Check::warning(&id, s.scope, "old", why);
                let by_hand = if is_tracked(f, &s.path) {
                    Some("git tracks this file: commit it after")
                } else if is_link(&s.path) {
                    Some("this is a link, which --fix leaves alone")
                } else {
                    None
                };
                match by_hand {
                    None => c.run(format!("{me} doctor --fix")),
                    Some(why) => {
                        c.reason.push_str(&format!("\n{why}"));
                        let run = match (install, s.other) {
                            (Some(own), _) => own,
                            // uninstalling this agent would leave them for the other one, as they are
                            (None, Some(o)) => {
                                c.reason.push_str(&format!("\n{} has its hooks here and reads the same file", o.title));
                                format!("{me} {}", setup("install", o, s.scope))
                            }
                            // without hooks here they only stand in the way of those that come with the hooks
                            (None, None) => format!("{me} {}", setup("uninstall", a.adapter, s.scope)),
                        };
                        c.run(run)
                    }
                }
            }
            Text::Edited | Text::Malformed => {
                let (outcome, what) = if s.state == Text::Edited {
                    ("changed", "the instructions were changed by hand")
                } else {
                    ("malformed", "this file does not hold spruce's instructions")
                };
                let (then, mut run) = match install {
                    Some(i) => (" and installs those of this version", format!(" && {i}")),
                    None => ("", String::new()),
                };
                run.insert_str(0, &put_beside(&s.path));
                let why = format!("{what}: if they are not meant to differ, the command puts them beside{then}");
                Check::warning(&id, s.scope, outcome, why).run(run)
            }
        };
        c.path = Some(s.path.clone());
        all.push(c);
    }
    if all.is_empty() {
        let by = a.installed().next().map_or(GLOBAL, |(h, _)| h.scope);
        let scope = if by == GLOBAL { GLOBAL } else { PROJECT };
        let why = format!("{} has no instructions for working with spruce", a.adapter.title);
        let mut c = Check::warning(&id, scope, "missing", why).run(format!("{me} {}", setup("install", a.adapter, by)));
        c.path = a.skills.iter().find(|s| s.scope == scope).map(|s| s.path.clone());
        all.push(c);
    }
    all
}

fn duplicate(f: &Facts, a: &Found, places: &[&Hooks]) -> Check {
    let me = me(f);
    let twice =
        if a.adapter.identities { "steps are still in the journal once" } else { "steps get into the journal twice" };
    let at: Vec<String> = places.iter().map(|h| format!("{} ({})", shown_path(&h.path), h.scope)).collect();
    let why = format!("hooks are in {} places, and each runs; {twice}\n{}", places.len(), at.join("\n"));
    let has = |scope: &str| places.iter().any(|h| h.scope == scope);
    let mut c = Check::warning(format!("agent.{}.duplicate", a.adapter.name), places[1].scope, "duplicate", why);
    if has(LOCAL) {
        let mut run = format!("{me} {}", setup("uninstall", a.adapter, LOCAL));
        // it takes the instructions along, which the hooks of the project need
        if has(PROJECT) && !has(GLOBAL) {
            run.push_str(&format!(" && {me} {}", setup("install", a.adapter, PROJECT)));
        }
        c = c.run(run);
    }
    if has(PROJECT) && has(GLOBAL) {
        c = c.run(format!("{me} {}", setup("uninstall", a.adapter, PROJECT)));
    }
    c.at(&places[1].path)
}

// ---- the reminder ----

/// How long a reminder is enough.
const AGAIN: u64 = 24 * 60 * 60;

/// On an ordinary command: instructions an older spruce installed for this user, and nobody changed, become those of this
/// one ([`super::fix::renew`]). Of the ones that stay old (a project's, a link, a file git tracks) it says on stderr, at
/// most once a day for an installation, that they are. Whatever goes wrong is nobody's concern.
pub fn remind(cache: &Path) {
    let cwd = crate::cwd();
    let dirs = cwd.ancestors().find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok());
    let dirs = dirs.and_then(|d| spruce_vcs_core::gitfiles::worktree_dirs(d, &[]));
    let root = dirs.as_ref().map(|(r, _)| r.as_path());
    let path = |a: &Adapter, dir: Option<&Path>| a.skill_dir_in(dir).ok().map(|d| d.join("SKILL.md"));
    // the user's: of every agent `spruce agent install` knows, also those doctor does not check
    let mut old: Vec<PathBuf> = vec![];
    for a in std::iter::once(&CLAUDE).chain(ADAPTERS) {
        old.extend(path(a, None).filter(|p| !old.contains(p)));
    }
    old.retain(|p| text_of(p) == Text::Old && !super::fix::renew(p));
    // the project's: only told of
    for (a, _) in AGENTS.iter().filter(|_| root.is_some()) {
        old.extend(path(a, root).filter(|p| !old.contains(p) && text_of(p) == Text::Old));
    }
    if old.is_empty() {
        return;
    }
    let now = test_value("now").unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    });
    // only what an agent that is used here reads, of those `--fix` handles
    let found = look(root);
    let used = |a: &Found, p: &Path| {
        a.skills.iter().any(|s| s.path == p && s.state == Text::Old && (a.is_here() || a.installed_in(s.scope)))
    };
    old.retain(|p| found.iter().any(|a| used(a, p)));
    // the worktrees of a project share one reminder
    let name = |p: &Path| match &dirs {
        Some((r, common)) if p.starts_with(r) => {
            format!("{}\n{}", common.display(), p.strip_prefix(r).unwrap_or(p).display())
        }
        _ => p.canonicalize().unwrap_or(p.to_path_buf()).display().to_string(),
    };
    old.retain(|p| claim(&cache.join("reminders"), &name(p), now));
    if old.is_empty() {
        return;
    }
    let named = |a: &&Found| old.iter().any(|p| used(a, p));
    let names: Vec<&str> = found.iter().filter(named).map(|a| a.adapter.title).collect();
    crate::safe::say(&format!(
        "the instructions of {} are from an older spruce: update them with `spruce doctor --fix`",
        names.join(", ")
    ));
}

/// Whether the reminder named `what` is due, and it is ours to give: of processes that ask at once one gets it.
fn claim(dir: &Path, what: &str, now: u64) -> bool {
    use std::io::{Seek, Write};
    let ask = || -> std::io::Result<bool> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(sha1_smol::Sha1::from(what).digest().to_string());
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        // SAFETY: the descriptor of a file that is open; closing it lets the lock go
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(false);
        }
        let mut said = String::new();
        (&f).take(64).read_to_string(&mut said)?;
        if said.trim().parse::<u64>().is_ok_and(|t| now.abs_diff(t) < AGAIN) {
            return Ok(false);
        }
        f.rewind()?;
        f.set_len(0)?;
        write!(f, "{now}")?;
        Ok(true)
    };
    ask().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When this fails because the instructions changed: add the hash here to `OLD_SKILLS`, then put the new one here.
    #[test]
    fn instructions_that_change_leave_their_hash() {
        let now = sha1_smol::Sha1::from(SKILL).digest().to_string();
        assert_eq!(now, "078dd1357bce6d1fc0e1ec03372d4486671eb812", "add the old hash to OLD_SKILLS first");
        assert!(!OLD_SKILLS.contains(&now.as_str()));
        for command in ["spruce run", "spruce pr", "spruce sparse"] {
            assert!(SKILL.contains(command), "{command}");
        }
    }

    #[test]
    fn comments_are_blanked_and_nothing_else() {
        assert_eq!(without_comments(r#"{"a": "b // c", "d": "\" /* e */"}"#), None);
        let v = without_comments("{ // one\n \"a\": /* two\n */ \"http://x\" }").unwrap();
        assert_eq!(v.lines().count(), 3);
        assert_eq!(serde_json::from_str::<Value>(&v).unwrap(), json!({ "a": "http://x" }));
    }

    #[test]
    fn a_reminder_is_given_once_a_day() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("r");
        assert!(claim(&dir, "a", 1_000_000) && claim(&dir, "b", 1_000_000));
        assert!(!claim(&dir, "a", 1_000_000) && !claim(&dir, "a", 1_000_000 + AGAIN - 1));
        assert!(!claim(&dir, "a", 999_000), "a clock put back a little");
        assert!(claim(&dir, "a", 1_000_000 + AGAIN) && !claim(&dir, "a", 1_000_001 + AGAIN));
        // a marker that cannot be written: silent
        std::fs::write(tmp.path().join("file"), "").unwrap();
        assert!(!claim(&tmp.path().join("file/x"), "a", 5));
        // many at once: one of them
        let n = std::thread::scope(|s| {
            let all: Vec<_> = (0..16).map(|_| s.spawn(|| claim(&dir, "c", 7_000_000))).collect();
            all.into_iter().filter(|_| true).map(|t| t.join().unwrap()).filter(|c| *c).count()
        });
        assert_eq!(n, 1);
    }
}
