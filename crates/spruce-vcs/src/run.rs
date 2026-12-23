//! `spruce agent run`: a task branch in a new worktree, then the configured agent launched there.

use serde::Deserialize;
use serde_json::json;
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::ops::branch;
use spruce_vcs_core::{Out, Repo};
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// `[agent]` in `.spruce/config.toml`.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AgentConfig {
    pub command: Vec<String>,
    pub headless: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            command: vec!["claude".into()],
            headless: ["claude", "-p", "--permission-mode", "auto"].map(String::from).to_vec(),
        }
    }
}

/// The `[agent]` section written by `spruce init`.
pub const CONFIG_SECTION: &str = r#"[agent]
command = ["claude"]        # what `spruce agent run` launches in the new worktree; the task is appended
headless = ["claude", "-p", "--permission-mode", "auto"]  # what `spruce agent run --detach` launches
"#;

pub struct RunOpts {
    pub name: Option<String>,
    pub no_launch: bool,
    pub detach: bool,
    pub prompt_file: Option<PathBuf>,
    pub extra: Vec<String>,
    /// What the new worktree checks out.
    pub checkout: spruce_vcs_core::sparse::Checkout,
}

pub fn agent_run(repo: &Repo, summary: Vec<String>, o: RunOpts) -> Result<Out> {
    let task = summary.join(" ");
    if task.trim().is_empty() {
        return Err(Error::new(USAGE, "no_task", "describe the task").next("spruce agent run \"<task>\""));
    }
    // the summary names the branch; a prompt file carries a longer brief for the agent
    let prompt = match &o.prompt_file {
        Some(f) => crate::read_text(f)?,
        None => task.clone(),
    };
    let mut started =
        branch::start_with(repo, &task, o.name, branch::Place::Worktree(None), branch::Origin::Main, o.checkout)?;
    let dir = PathBuf::from(started.data["dir"].as_str().unwrap_or_default());
    // the agent asks again (`spruce status`) before it lands anything
    let landing = repo.landing_mode(None)?;
    started.human.push_str(&match landing.is_agent() {
        true => format!("\n{}; after the project's checks the agent lands the task itself", landing.line()),
        false => format!("\n{}; the agent stops at `spruce finish`", landing.line()),
    });
    started.data["landing"] = json!(landing);
    if o.no_launch {
        return Ok(started);
    }
    let ac: AgentConfig = repo.config.section("agent")?;
    let mut cmd = if o.detach { ac.headless } else { ac.command };
    if cmd.is_empty() {
        return Err(Error::new(USAGE, "no_agent", "agent.command / agent.headless is empty in .spruce/config.toml"));
    }
    cmd.extend(o.extra);
    cmd.push(prompt);
    if o.detach {
        let gd = repo.git.at(&dir).run(&["rev-parse", "--absolute-git-dir"])?;
        let sd = PathBuf::from(gd.trim()).join("spruce");
        std::fs::create_dir_all(&sd)?;
        let log_path = sd.join("agent.log");
        let log = std::fs::File::create(&log_path)?;
        use std::os::unix::process::CommandExt;
        let mut c = Command::new(&cmd[0]);
        crate::safe::pass_on(repo, &mut c);
        let child = c
            .args(&cmd[1..])
            .current_dir(&dir)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .map_err(|e| Error::new(USAGE, "launch", format!("cannot launch {}: {e}", cmd[0])))?;
        std::fs::write(sd.join("agent.pid"), child.id().to_string())?;
        let mut data = started.data.clone();
        data["pid"] = json!(child.id());
        data["log"] = json!(log_path);
        return Ok(Out::new(
            format!(
                "{}\nagent {} running in the background (pid {}), log: {}",
                started.human,
                cmd[0],
                child.id(),
                log_path.display()
            ),
            data,
        )
        .next("spruce worktree")
        .next(format!("tail -f {}", log_path.display())));
    }
    crate::safe::say(&started.human);
    crate::safe::say(&format!("launching {} in {}", cmd[0], dir.display()));
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(&cmd[0]);
    crate::safe::pass_on(repo, &mut c);
    let err = c.args(&cmd[1..]).current_dir(&dir).exec();
    Err(Error::new(USAGE, "launch", format!("cannot launch {}: {err}", cmd[0])).next(format!("cd {}", dir.display())))
}
