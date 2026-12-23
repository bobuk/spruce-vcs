//! The documents do what they say: the walkthrough of README.md is run from its own text, and the reference pages in
//! `docs/` are compared with the program, with what leaves a clone and with how one gets out of trouble.
//!
//! Every test has a home, a `PATH`, a git configuration and repositories of its own. The only thing made up in the
//! walkthrough is the agent (`agent`): no model is asked, no account and no network is needed.
//! `SPRUCE_QUICKSTART_EVIDENCE=<folder>` keeps what the walkthrough said and how long it took.

#[path = "quickstart/agent.rs"]
mod agent;
#[path = "quickstart/doc.rs"]
mod doc;
#[path = "common/github.rs"]
#[allow(dead_code)]
mod github;
#[path = "quickstart/privacy.rs"]
mod privacy;
#[path = "quickstart/recovery.rs"]
mod recovery;
#[path = "quickstart/reference.rs"]
mod reference;
#[path = "quickstart/walk.rs"]
mod walk;
#[path = "doctor/world.rs"]
mod world;

use agent::Does;
use doc::{Doc, says};
use walk::{FALLBACK, REQUIRED, Walk, keep_evidence};

fn readme() -> Doc {
    Doc::of("README.md")
}

/// The README with one marked block changed: `edit` gets its text.
fn changed(id: &str, edit: impl Fn(&str) -> String) -> Doc {
    let mut d = readme();
    let block = d.marked("quickstart").into_iter().find(|(i, _)| i == id).unwrap().1.text;
    let new = edit(&block);
    assert_eq!(d.text.matches(&block).count(), 1, "{id}");
    d.text = d.text.replace(&block, &new);
    d
}

fn err(r: Result<Walk, String>) -> String {
    r.err().expect("this walkthrough must fail")
}

/// The process that plays the agent (see `agent`); started by the walkthrough only.
#[test]
#[ignore = "the made-up agent of the walkthrough, which starts it itself"]
fn agent_process() {
    agent::main();
}

#[test]
fn the_walkthrough_ends_with_the_file_on_the_servers_main() {
    let walk = Walk::whole(&readme(), Does::Land);
    keep_evidence(&walk);
    let walk = walk.unwrap();
    let said = |id: &str| &walk.ran.iter().find(|r| r.0 == id).unwrap().1;
    // what the text between the blocks promises
    says(said("doctor"), "spruce doctor: 0 blocker(s)").unwrap();
    says(said("setup"), "...landing: agent (Claude").unwrap();
    says(said("verify"), "hello — merged\nHello from spruce").unwrap();
    // an agent landed it, for the person of step 1
    let v = walk.show();
    let agent = "Claude <noreply@anthropic.com>";
    assert_eq!((v["merged_by"].as_str(), v["agent_landing"]["agent"].as_str()), (Some(agent), Some(agent)), "{v:#}");
    assert!(v["agent_landing"].to_string().contains("Your Name <you@example.com>"), "{v:#}");
    assert_eq!(walk.w.ok(&walk.cwd, &["verify"])["violations"], 0);
    assert!(walk.w.root.join("empty/project-hello/hello.txt").exists(), "where the README says the agent works");
    // what it says of the journal: here it is whole, on the server there is no word of it
    let holds = |repo: &std::path::Path| {
        let out = walk.w.cmd("git", repo).args(["cat-file", "--batch-all-objects", "--batch"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains("Create hello.txt with")
    };
    assert_eq!((holds(&walk.cwd), holds(&walk.server())), (true, false));
}

#[test]
fn the_way_by_hand_lands_what_the_agent_left() {
    for does in [Does::Finish, Does::Stop] {
        let (mut walk, all) = Walk::up_to_the_task(&readme(), does).unwrap();
        // what the README says one sees then
        assert_eq!(walk.show()["status"], "open");
        assert!(walk.landed().is_err());
        let said = walk.run(&all, "verify").unwrap_err();
        says(&said, "hello — open").unwrap();
        walk.run(&all, FALLBACK).unwrap();
        says(&walk.run(&all, "verify").unwrap(), "hello — merged\nHello from spruce").unwrap();
        walk.landed().unwrap();
        assert!(walk.show()["agent_landing"].is_null(), "a person landed it");
    }
}

#[test]
fn a_walkthrough_without_one_of_its_blocks_fails() {
    for id in REQUIRED {
        let mut d = readme();
        let mark = format!("<!-- quickstart: {id} -->\n");
        assert_eq!(d.text.matches(&mark).count(), 1);
        d.text = d.text.replace(&mark, "");
        assert_eq!(err(Walk::whole(&d, Does::Land)), format!("README.md has no block `{id}`"));
        let d = changed(id, |_| String::new());
        assert_eq!(err(Walk::whole(&d, Does::Land)), format!("the block `{id}` of README.md has no commands"));
    }
    let mut d = readme();
    d.text = d.text.replace("quickstart: doctor", "quickstart: x").replace("quickstart: setup", "quickstart: doctor");
    d.text = d.text.replace("quickstart: x", "quickstart: setup");
    assert!(err(Walk::whole(&d, Does::Land)).contains("in another order"));
}

#[test]
fn a_walkthrough_with_a_command_that_fails_fails() {
    // the first command of a block, whose failure the ones after it could cover
    let d = changed("setup", |b| format!("spruce merge nothing\n{b}"));
    let e = err(Walk::whole(&d, Does::Land));
    assert!(e.starts_with("the block `setup` of README.md failed"), "{e}");
    // an agent that does not start
    let e = err(Walk::whole(&readme(), Does::Fail));
    assert!(e.starts_with("the block `task` of README.md failed") && e.contains("not logged in"), "{e}");
    // git without the identity of step 1
    let d = changed("create", |b| b.lines().filter(|l| !l.contains("git config")).map(|l| format!("{l}\n")).collect());
    let e = err(Walk::whole(&d, Does::Land));
    assert!(e.starts_with("the block `create` of README.md failed"), "nothing of the machine helps out: {e}");
}

#[test]
fn a_walkthrough_that_lands_nothing_fails() {
    for does in [Does::Finish, Does::Stop] {
        let e = err(Walk::whole(&readme(), does));
        assert!(e.starts_with("the block `verify` of README.md failed"), "{e}");
    }
    // also when the last block does not show it
    let quiet = changed("verify", |_| "spruce branch show hello\n".into());
    let e = err(Walk::whole(&quiet, Does::Finish));
    assert_eq!(e, "the task has not landed: it is \"open\"");
    // and when another file came of it
    let d = changed("task", |b| b.replace("Hello from spruce", "Hello"));
    let e = err(Walk::whole(&d, Does::Land));
    assert!(e.starts_with("the server's main has not the file"), "{e}");
}

#[test]
fn the_readme_leaves_out_no_command() {
    let d = readme();
    let part = d.section("Five minutes");
    // each block of the walkthrough is marked, up to the part about projects one has already
    let loose: Vec<_> = d
        .blocks()
        .into_iter()
        .filter(|b| {
            b.under.iter().any(|h| h == "Five minutes") && !b.under.iter().any(|h| h == "In a project you have")
        })
        .filter(|b| b.mark.is_none())
        .collect();
    assert!(loose.is_empty(), "{loose:?}");
    let ids: Vec<String> = d.marked("quickstart").into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [&["install"][..], &REQUIRED, &[FALLBACK]].concat(), "and nothing is marked that nobody runs");
    // what it takes, and what nobody can promise
    let need = d.section("What you need");
    assert!(need.contains("Git 2.38") && need.contains("agent that is installed and logged in"));
    assert!(part.contains("depends on its model") && part.contains("nobody can promise"));
}

/// A line is one command as a terminal takes it, whatever the shell: no comment (zsh), no here-document (fish), and no
/// `&&`, whose first half may fail unseen under `sh -e`.
#[test]
fn the_commands_of_the_readme_can_be_pasted_into_any_shell() {
    for (id, b) in readme().marked("quickstart") {
        for l in b.text.lines() {
            assert!(!l.trim_start().starts_with('#') && !l.contains("<<") && !l.contains("&&"), "{id}: {l}");
        }
    }
}
