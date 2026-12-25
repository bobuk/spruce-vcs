//! `spruce doctor --fix`: puts back what spruce itself installs, where nobody changed it, and nothing else.
//!
//! It goes by the checks: instructions an older spruce installed, hooks that are missing beside others of spruce's, merge
//! drivers the attributes ask for and git's config lacks. Each file is looked at once more before it is written, is
//! copied first, and comes with the command that puts the copy back. Files git tracks, links, what was changed by hand
//! and what cannot be read stay as they are, and are listed with the reason.

use super::agents::{State, Text, state_of, text_of};
use super::*;
use crate::agent::SKILL;
use crate::agents::{self as setup, Adapter};
use spruce_vcs_core::lockmerge::{self, DRIVERS, DriverConfig};

/// Why something was not done: `Skip` leaves everything as it was.
enum No {
    Skip(&'static str),
    /// What went wrong, and the copy that was made before.
    Failed(String, Option<PathBuf>),
}

type Done = std::result::Result<PathBuf, No>;

const CHANGED_SINCE: &str = "it changed while doctor was looking: run it again";

fn limit() -> Limit {
    Limit { until: Instant::now() + PROBE }
}

/// Do what can be done about `checks`, and look again at what it was about.
pub fn repair(f: &mut Facts, checks: &[Check]) -> Vec<Repair> {
    let mut done: Vec<Repair> = vec![];
    for c in checks.iter().filter(|c| c.is_problem()) {
        // instructions several agents share are one file: it is tried once, whatever came of it
        if c.outcome == "old" && done.iter().any(|r| r.outcome != "skipped" && r.path == c.path) {
            continue;
        }
        let Some((path, result)) = one(f, c) else { continue };
        let restore = |b: &PathBuf| path.as_ref().map(|p| format!("cp -p {} {}", arg(b), arg(p)));
        let (outcome, reason, backup) = match result {
            Ok(b) => ("repaired", format!("was {}: put right", c.outcome), Some(b)),
            Err(No::Skip(why)) => ("skipped", why.to_string(), None),
            Err(No::Failed(why, b)) => ("failed", why, b),
        };
        let restore = backup.as_ref().and_then(restore);
        done.push(Repair {
            check: c.id.clone(),
            scope: c.scope,
            agent: c.agent,
            path,
            outcome,
            reason,
            backup,
            restore,
        });
    }
    if done.iter().any(|r| r.outcome != "skipped") {
        f.look_at_agents();
        f.drivers = machine::drivers(&f.cwd, limit());
    }
    done
}

/// Say of each repair whether the check it was about is content now.
pub fn verify(repairs: &mut [Repair], checks: &[Check]) {
    for r in repairs.iter_mut().filter(|r| r.outcome == "repaired") {
        let now = checks.iter().find(|c| c.id == r.check && c.scope == r.scope);
        if now.is_none_or(|c| matches!(c.outcome, "old" | "partial" | "missing" | "malformed" | "timeout")) {
            r.outcome = "failed";
            r.reason = "it was written, but is still not right when looked at again".into();
        } else {
            r.reason.push_str(", and looked at again");
        }
    }
}

/// The file a problem is about and what became of it; `None`: it is of a kind `--fix` has nothing to do with.
fn one(f: &Facts, c: &Check) -> Option<(Option<PathBuf>, Done)> {
    let skip = |why| Some((c.path.clone(), Err(No::Skip(why))));
    if let Some(d) = DRIVERS.iter().find(|d| machine::driver_id(d) == c.id) {
        return match c.outcome {
            "missing" | "partial" => {
                let config = f.config_file()?;
                let done = driver(f, d, &config);
                Some((Some(config), done))
            }
            "changed" => skip("the driver was changed by hand: which one is right is yours to decide"),
            "timeout" => skip("it could not be looked at"),
            _ => skip("another program is set here: which one is right is yours to decide"),
        };
    }
    if c.id == "attributes" {
        return skip(
            "the rules are the project's: .gitattributes is only changed by the command, and committed by you",
        );
    }
    if c.id == "fsmonitor" {
        return skip("--fix stops no process: the command stops the one it names");
    }
    let agent = f.agents.iter().find(|a| Some(a.adapter.name) == c.agent)?;
    let path = c.path.clone()?;
    match (c.id.rsplit('.').next()?, c.outcome) {
        ("instructions", "old") => {
            let done = instructions(&path);
            Some((Some(path), done))
        }
        ("hooks", "partial") => {
            let done = hooks(f, agent.adapter, &path);
            Some((Some(path), done))
        }
        (_, "changed") => skip("it was changed by hand"),
        (_, "malformed") => skip("it cannot be read: correct it by hand"),
        (_, "missing") => skip("nothing of spruce's is installed here: whether it should be is yours to decide"),
        (_, "duplicate") => skip("which of the places stays is yours to decide"),
        ("command", _) => skip("which program the hooks run is yours to decide"),
        _ => None,
    }
}

impl Facts {
    /// The config file of the repository.
    fn config_file(&self) -> Option<PathBuf> {
        let dir = match &self.place {
            Place::Open(v) => &v["common_dir"],
            Place::Bare(v) => &v["git_dir"],
            _ => return None,
        };
        dir.as_str().map(|d| Path::new(d).join("config"))
    }
}

/// Whether the file may be written: it is no link, and no repository has it as one of its files.
fn free(path: &Path) -> std::result::Result<(), No> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
        return Err(No::Skip("it is a link: change the file it leads to"));
    }
    // where the folder really is: that may be in a repository with a person's settings
    let dir = path.parent().and_then(|d| d.canonicalize().ok()).ok_or(No::Skip("its folder is not there"))?;
    let mut c = git(&dir);
    c.args(["ls-files", "--error-unmatch", "--"]).arg(path.file_name().unwrap_or_default());
    match limit().run(&mut c) {
        Ran::Done { ok: true, .. } => Err(No::Skip("git tracks it: update it with the command and commit it")),
        Ran::Done { code: Some(1), .. } => Ok(()),
        Ran::Done { err, .. } if String::from_utf8_lossy(&err).contains("not a git repository") => Ok(()),
        _ => Err(No::Skip("git does not say whether it tracks it")),
    }
}

/// Copy `path`, then replace it with what `new` makes.
fn write(path: &Path, bytes: &[u8]) -> Done {
    let failed = |what: &str, b| No::Failed(format!("{what}; it is as it was"), b);
    let backup = setup::back_up(path).map_err(|_| failed("no copy of it could be made", None))?;
    match setup::replace(path, bytes) {
        Ok(()) => Ok(backup),
        Err(_) => Err(failed("it could not be written", Some(backup))),
    }
}

fn instructions(path: &Path) -> Done {
    free(path)?;
    if text_of(path) != Text::Old {
        return Err(No::Skip(CHANGED_SINCE));
    }
    write(path, SKILL.as_bytes())
}

/// Instructions of an older spruce for this user, by themselves: true when they are current now. No copy is made, as their
/// text is one spruce wrote. What `--fix` leaves alone stays here too.
pub fn renew(path: &Path) -> bool {
    free(path).is_ok() && text_of(path) == Text::Old && setup::replace(path, SKILL.as_bytes()).is_ok()
}

fn hooks(f: &Facts, a: &Adapter, path: &Path) -> Done {
    free(path)?;
    let now = agents::Hooks { scope: "", path: path.into(), state: state_of(a, path) };
    if matches!(now.state, State::Ours { commented: true, .. }) {
        return Err(No::Skip("it has comments, which would be lost"));
    }
    let command = now.command().filter(|_| !now.missing(a).is_empty()).ok_or(No::Skip(CHANGED_SINCE))?;
    let program = machine::program_of(command, &agents::tail(a));
    if program.and_then(|p| machine::found_program(f, &p)).is_none() {
        return Err(No::Skip("the program its hooks run is not there: see to that first"));
    }
    let changed = crate::agent::load_settings(path).ok().and_then(|mut settings| {
        a.add_hooks(&mut settings, command).ok()?;
        serde_json::to_string_pretty(&settings).ok()
    });
    let text = changed.ok_or(No::Skip("it cannot be read: correct it by hand"))? + "\n";
    write(path, text.as_bytes())
}

fn driver(f: &Facts, d: &DriverConfig, config: &Path) -> Done {
    free(config)?;
    let now = Facts { drivers: machine::drivers(&f.cwd, limit()), ..Facts::default() };
    if now.drivers.is_none() {
        return Err(No::Skip("git's config could not be read"));
    }
    let (command, name) = (now.driver(&d.command_key()), now.driver(&d.name_key()));
    if command.is_some() && name.is_some() {
        return Err(No::Skip(CHANGED_SINCE));
    }
    if name.is_some_and(|n| n != d.title) {
        return Err(No::Skip("the driver has a name spruce did not give it: which one is right is yours to decide"));
    }
    let dir = config.parent().unwrap_or(Path::new("/"));
    let backup = setup::back_up(config)
        .map_err(|_| No::Failed("no copy of git's config could be made; it is as it was".into(), None))?;
    let done = if command.is_none() {
        lockmerge::configure_driver(dir, d, &f.exe).is_ok()
    } else {
        // the program that is set stays
        let mut c = git(dir);
        c.arg(format!("--git-dir={}", dir.display())).args(["config", &d.name_key(), d.title]);
        limit().run(&mut c).text().is_some()
    };
    if done { Ok(backup) } else { Err(No::Failed("git could not write its config".into(), Some(backup))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_instructions_are_tried_once_also_when_that_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let dir = root.join(".agents/skills/spruce");
        let path = dir.join("SKILL.md");
        let old = include_str!("../../tests/fixtures/doctor/SKILL-0.1.0.md");
        // a folder where the new text is written first: the copy is made, the file is not replaced
        let blocked = dir.join(format!(".SKILL.md.spruce-tmp-{}", std::process::id()));
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::write(&path, old).unwrap();

        let mut f = Facts { cwd: root.clone(), agents: agents::look(Some(&root)), ..Facts::default() };
        let check = |a| Check::warning(format!("agent.{a}.instructions"), "project", "old", "").at(&path).of(a);
        let checks = ["codex", "gemini", "cursor"].map(check);
        let done = repair(&mut f, &checks);

        let told: Vec<_> = done.iter().map(|r| (r.check.as_str(), r.outcome)).collect();
        assert_eq!(told, [("agent.codex.instructions", "failed")]);
        let files = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path());
        let backups: Vec<PathBuf> = files.filter(|p| p.to_string_lossy().contains("spruce-backup")).collect();
        assert_eq!(backups, Vec::from_iter(done[0].backup.clone()), "every copy is told of");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    }
}
