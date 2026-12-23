//! The made-up agent: the one thing of the walkthrough that is not real. `claude` in `PATH` starts the test program again
//! as this process, with the prompt `spruce agent run` gave it. It has no model. It understands the one kind of prompt the
//! README has, and does the rest as an agent would: it runs the hooks of the project's settings, reads the steps of the
//! installed instructions and runs them with the real spruce.

use crate::world::{Path, PathBuf, Value, World, json, read};
use std::io::Write;
use std::process::{Command, Stdio};

pub const NAME: &str = "agent_process";

/// What it does with the task.
#[derive(Clone, Copy, PartialEq)]
pub enum Does {
    /// Everything.
    Land,
    /// Everything up to `spruce finish`.
    Finish,
    /// The change, and stops before it committed anything itself.
    Stop,
    /// It fails to start.
    Fail,
}

/// Put it into `PATH` as `claude`.
pub fn install(w: &mut World, does: Does) {
    let does = match does {
        Does::Land => "land",
        Does::Finish => "finish",
        Does::Stop => "stop",
        Does::Fail => return drop(w.fake("claude", "echo 'claude: not logged in' >&2; exit 1")),
    };
    let me = std::env::current_exe().unwrap();
    let run = format!("exec '{}' --ignored --exact {NAME} --nocapture --test-threads 1", me.display());
    w.fake("claude", &format!("for p; do :; done\nQUICKSTART_PROMPT=$p QUICKSTART_DOES={does} {run}"));
}

/// The process. Without a prompt somebody only ran all ignored tests.
pub fn main() {
    let Ok(prompt) = std::env::var("QUICKSTART_PROMPT") else { return };
    let does = std::env::var("QUICKSTART_DOES").unwrap();
    let a = Agent { dir: std::env::current_dir().unwrap() };
    a.hook("SessionStart", json!({ "source": "startup" }));
    a.hook("UserPromptSubmit", json!({ "prompt": prompt }));
    let (file, line, check) = understand(&prompt);
    let content = format!("{line}\n");
    std::fs::write(a.dir.join(&file), &content).unwrap();
    let written = json!({ "tool_name": "Write", "tool_input": { "file_path": a.dir.join(&file), "content": content },
                          "tool_response": { "type": "create" } });
    a.hook("PostToolUse", written);
    let said = match does.as_str() {
        "stop" => "I wrote the file; somebody has to look at it.".into(),
        d => a.finish(&check, d == "land"),
    };
    println!("{said}");
    a.hook("Stop", json!({ "last_assistant_message": said }));
}

/// The file, its one line and the check of a prompt like that of the README.
fn understand(prompt: &str) -> (String, String, String) {
    let part = |from: &str, to: &str| {
        let after = prompt.split_once(from).unwrap_or_else(|| panic!("no {from:?} in {prompt:?}")).1;
        after.split_once(to).map_or(after, |(p, _)| p).to_string()
    };
    (part("Create ", " with the one line "), part("the one line \"", "\""), part("The only check: ", "\n"))
}

struct Agent {
    dir: PathBuf,
}

impl Agent {
    /// Run the commands `.claude/settings.json` has for an event, as Claude Code does.
    fn hook(&self, event: &str, mut data: Value) {
        let settings: Value = serde_json::from_str(&read(&self.dir.join(".claude/settings.json"))).unwrap();
        let entries = settings["hooks"][event].as_array().unwrap_or_else(|| panic!("no hook for {event}"));
        data["hook_event_name"] = json!(event);
        data["session_id"] = json!("quickstart-session");
        data["cwd"] = json!(self.dir);
        for h in entries.iter().flat_map(|e| e["hooks"].as_array().unwrap()) {
            let mut c = Command::new("sh");
            c.args(["-c", h["command"].as_str().unwrap()]).current_dir(&self.dir).stdin(Stdio::piped());
            let mut child = c.stdout(Stdio::null()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(data.to_string().as_bytes()).unwrap();
            assert!(child.wait().unwrap().success(), "the hook of {event} failed");
        }
    }

    fn sh(&self, command: &str) -> Value {
        assert!(!command.contains(['<', '>']), "a step with a gap: {command}");
        let out = Command::new("sh").args(["-c", command]).current_dir(&self.dir).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{command}: {said}{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_str(&said).unwrap_or(Value::Null)
    }

    /// The steps of the instructions, in their order; what it says at the end.
    fn finish(&self, check: &str, land: bool) -> String {
        let desc = std::env::temp_dir().join("description.md");
        let (mut task, mut head, mut email) = (String::new(), String::new(), String::new());
        for step in steps(&self.dir) {
            let step = step.replace("<task>", &task).replace("<head>", &head).replace("<email>", &email);
            let step = step.replace("<file>", desc.to_str().unwrap());
            match step.as_str() {
                "<description>" => {
                    std::fs::write(&desc, "Say hello\n\nThe file the walkthrough asks for.\n").unwrap();
                    continue;
                }
                "<checks>" => {
                    let ok = Command::new("sh").args(["-c", check]).current_dir(&self.dir).status().unwrap();
                    assert!(ok.success(), "the check failed: {check}");
                    continue;
                }
                s if s.contains(" merge ") && !land => return "Finished. A person lands it.".into(),
                _ => {}
            }
            let v = self.sh(&step);
            if step.ends_with(" status") {
                task = v["branch"].as_str().unwrap().into();
                head = v["head"].as_str().unwrap().into();
                assert_eq!(v["landing"]["mode"], "agent", "{:#}", v["landing"]);
                let mut all = v["landing"]["agents"].as_array().unwrap().iter();
                let mine =
                    |a: &&Value| a["eligible"] == true && a["email"].as_str().unwrap().ends_with("@anthropic.com");
                email = all.find(mine).expect("an address of its vendor")["email"].as_str().unwrap().into();
            } else if step.contains(" pull") {
                assert_eq!(v["conflicts"], json!([]));
            } else if step.contains(" branch show ") {
                assert_eq!(v["status"], "merged");
            }
        }
        format!("{task} has landed.")
    }
}

/// The steps of "Finishing a task" in the instructions `spruce agent install claude` wrote.
fn steps(dir: &Path) -> Vec<String> {
    let skill = read(&dir.join(".claude/skills/spruce/SKILL.md"));
    let part = skill.split("\n## Finishing a task\n").nth(1).expect("the section");
    let block = part.split("```sh\n").nth(1).unwrap().split("```").next().unwrap();
    block.lines().map(|l| l.split("  #").next().unwrap().trim().to_string()).collect()
}
