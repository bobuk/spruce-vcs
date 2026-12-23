//! The walkthrough of the README, run: its blocks in their order, as the README has them, in an empty directory.
//! Nothing here knows the commands.

use crate::agent::{self, Does};
use crate::doc::{Block, Doc};
use crate::world::{Path, PathBuf, Value, World, json, put};
use std::time::{Duration, Instant};

/// The blocks of "Five minutes" a reader runs when all goes well, and the one for when the agent did not land.
pub const REQUIRED: [&str; 6] = ["create", "people", "doctor", "setup", "task", "verify"];
pub const FALLBACK: &str = "fallback";

pub struct Walk {
    pub w: World,
    /// Where the reader's terminal is.
    pub cwd: PathBuf,
    /// Block, output, time.
    pub ran: Vec<(String, String, Duration)>,
}

/// The marked blocks of a README. Refused when a required one is missing, empty, twice or out of order.
pub fn blocks(readme: &Doc) -> Result<Vec<(String, Block)>, String> {
    let all = readme.marked("quickstart");
    let ids: Vec<&str> = all.iter().map(|(id, _)| id.as_str()).filter(|id| REQUIRED.contains(id)).collect();
    for id in REQUIRED {
        match ids.iter().filter(|i| **i == id).count() {
            1 => {}
            0 => return Err(format!("README.md has no block `{id}`")),
            n => return Err(format!("README.md has {n} blocks `{id}`")),
        }
    }
    if ids != REQUIRED {
        return Err(format!("the blocks of README.md are in another order: {ids:?}"));
    }
    if let Some((id, _)) = all.iter().find(|(_, b)| b.lang != "sh" || b.text.trim().is_empty()) {
        return Err(format!("the block `{id}` of README.md has no commands"));
    }
    Ok(all)
}

impl Walk {
    /// An empty directory, a home whose git configuration says nothing but that git makes up nobody to commit as (it does
    /// on a machine whose name has a dot, such as a Mac), and the made-up agent.
    pub fn begin(does: Does) -> Walk {
        let mut w = World::empty();
        put(&w.root.join("gitconfig"), "[user]\n\tuseConfigOnly = true\n");
        agent::install(&mut w, does);
        let cwd = w.root.join("empty");
        std::fs::create_dir(&cwd).unwrap();
        Walk { w, cwd, ran: vec![] }
    }

    /// Run the block with this id as a terminal would, but stop at the first command that fails.
    pub fn run(&mut self, all: &[(String, Block)], id: &str) -> Result<String, String> {
        let block = &all.iter().find(|(i, _)| i == id).ok_or_else(|| format!("README.md has no block `{id}`"))?.1;
        let place = self.w.root.join("cwd");
        let script = format!("set -e\n{}\npwd -P >'{}'\n", block.text, place.display());
        let began = Instant::now();
        let out = self.w.cmd("sh", &self.cwd).args(["-c", &script]).output().unwrap();
        let took = began.elapsed();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        self.ran.push((id.into(), said.clone(), took));
        if !out.status.success() {
            return Err(format!("the block `{id}` of README.md failed ({}):\n{said}", out.status));
        }
        self.cwd = crate::world::read(&place).trim().into();
        Ok(said)
    }

    /// The walkthrough up to and including the task of the agent.
    pub fn up_to_the_task(readme: &Doc, does: Does) -> Result<(Walk, Vec<(String, Block)>), String> {
        let all = blocks(readme)?;
        let mut walk = Walk::begin(does);
        for id in REQUIRED.iter().filter(|id| **id != "verify") {
            walk.run(&all, id)?;
        }
        Ok((walk, all))
    }

    /// The whole of it, and whether it ends as the README says.
    pub fn whole(readme: &Doc, does: Does) -> Result<Walk, String> {
        let (mut walk, all) = Walk::up_to_the_task(readme, does)?;
        walk.run(&all, "verify")?;
        walk.landed()?;
        Ok(walk)
    }

    pub fn server(&self) -> PathBuf {
        self.w.root.join("empty/server.git")
    }

    pub fn show(&self) -> Value {
        self.w.ok(&self.cwd, &["branch", "show", "hello"])
    }

    /// The file is on the server's main, byte for byte, and the task is recorded as merged with that commit.
    pub fn landed(&self) -> Result<(), String> {
        let v = self.show();
        if v["status"] != "merged" {
            return Err(format!("the task has not landed: it is {}", v["status"]));
        }
        let out = self.w.cmd("git", &self.server()).args(["show", "main:hello.txt"]).output().unwrap();
        if out.stdout != b"Hello from spruce\n" {
            return Err(format!("the server's main has not the file: {out:?}"));
        }
        let main = self.w.git(&self.server(), &["rev-parse", "main"]);
        if v["merged_as"] != json!(main) {
            return Err(format!("main is {main}, the task landed as {}", v["merged_as"]));
        }
        Ok(())
    }

    /// What was run, how long it took and where.
    pub fn evidence(&self) -> Value {
        let say = |program: &str, args: &[&str]| {
            let out = self.w.cmd(program, &self.w.root).args(args).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let secs = |d: &Duration| (d.as_secs_f64() * 1000.0).round() / 1000.0;
        let all: Duration = self.ran.iter().map(|r| r.2).sum();
        let block = |(id, said, took): &(String, String, Duration)| json!({ "block": id, "seconds": secs(took), "output": said });
        json!({
            "result": "passed",
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "git": say("git", &["--version"]),
            "spruce": say("spruce", &["--version"]),
            "commands_from": "README.md",
            "agent": "made up: no model was asked",
            "fixture_seconds": secs(&all),
            "live_model_seconds": "not measured: it depends on the model and its provider",
            "blocks": self.ran.iter().map(block).collect::<Vec<_>>(),
        })
    }
}

/// Keep how the walkthrough went, when somebody asks for it (the CI does).
pub fn keep_evidence(walk: &Result<Walk, String>) {
    let Some(dir) = std::env::var_os("SPRUCE_QUICKSTART_EVIDENCE") else { return };
    let evidence = match walk {
        Ok(w) => w.evidence(),
        Err(e) => json!({ "result": "failed", "os": std::env::consts::OS, "arch": std::env::consts::ARCH, "error": e }),
    };
    std::fs::create_dir_all(&dir).unwrap();
    let text = serde_json::to_string_pretty(&evidence).unwrap();
    std::fs::write(Path::new(&dir).join("walkthrough.json"), text + "\n").unwrap();
}
