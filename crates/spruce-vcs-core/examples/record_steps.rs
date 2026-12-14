//! A program without agent hooks records its own steps in the journal, with snapshots of the files, and reads
//! them back. Works in a throwaway repository under the system temp directory.
//!
//! `cargo run -p spruce-vcs-core --example record_steps`

use serde_json::json;
use spruce_vcs_core::config::DEFAULT_CONFIG;
use spruce_vcs_core::ops::{branch, setup};
use spruce_vcs_core::{Identity, Main, Options, Repo, Step};

fn main() -> Result<(), spruce_vcs_core::Error> {
    let dir = std::env::temp_dir().join(format!("spruce-example-{}", std::process::id()));
    let opts = Options {
        identity: Some(Identity {
            name: "Example Runner".into(),
            email: "runner@example.com".into(),
            signing_key: None,
        }),
        main: Some(Main::Local("main".into())),
        ..Options::default()
    };
    // a repository whose main is a local branch (no remote), and a task branch to work on
    setup::init(dir.clone(), None, None, DEFAULT_CONFIG, opts.clone())?;
    let repo = Repo::open(&dir, opts)?;
    branch::start(&repo, vec!["Write the greeting".into()], Some("greeting".into()), false, None)?;

    for (n, text) in ["hello", "hello, world", "hello, world!"].iter().enumerate() {
        std::fs::write(dir.join("greeting.txt"), text).map_err(spruce_vcs_core::Error::from)?;
        let e = repo.journal_record(Step {
            session: "run-42".into(),
            kind: "tool".into(),
            summary: format!("write greeting v{}", n + 1),
            agent: Some("example".into()),
            data: json!({ "turn": n + 1 }),
            worktree: Some(dir.clone()), // snapshot the files with the step
            ..Step::default()
        })?;
        println!("recorded #{} on {:?}, snapshot {}", e.seq, e.branch, e.snapshot.as_deref().unwrap_or("-"));
    }

    let steps = repo.journal("run-42")?;
    assert_eq!(steps.len(), 3);
    for e in &steps {
        println!("#{} {:<5} {:<22} changed={}", e.seq, e.kind, e.summary, e.changed);
    }
    let d = repo.journal_diff("run-42", 3)?;
    let added: Vec<&str> = d.diff.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).collect();
    println!("step 3 diff adds {added:?}");

    std::fs::remove_dir_all(&dir).map_err(spruce_vcs_core::Error::from)?;
    Ok(())
}
