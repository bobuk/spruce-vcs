//! The template folder of the tests: processes that run at the same time do not meet in it, and it is gone when they
//! end.

mod template;

use std::process::{Command, Stdio};
use std::sync::Arc;
use template::Template;

const FILES: usize = 300;

/// One process; `processes_do_not_share_a_template` runs many of it.
#[test]
fn one_process_makes_uses_and_removes_it() {
    static TEMPLATE: Template = Template::new();
    let make = |dir: &std::path::Path| {
        for i in 0..FILES {
            // (a file of another process here is an error)
            let mut file = std::fs::File::create_new(dir.join(i.to_string())).unwrap();
            std::io::Write::write_all(&mut file, std::process::id().to_string().as_bytes()).unwrap();
        }
    };
    let folder = TEMPLATE.get(make);
    assert!(Arc::ptr_eq(&folder, &TEMPLATE.get(|_| panic!("made twice"))));
    assert_eq!(std::fs::read_dir(&folder.path).unwrap().count(), FILES);
    for i in 0..FILES {
        let text = std::fs::read_to_string(folder.path.join(i.to_string())).unwrap();
        assert_eq!(text, std::process::id().to_string());
    }
    let path = folder.path.clone();
    drop(folder);
    assert!(!path.exists(), "left behind");
    // the next test makes it anew
    assert_eq!(std::fs::read_dir(&TEMPLATE.get(make).path).unwrap().count(), FILES);
}

#[test]
fn processes_do_not_share_a_template() {
    let tmp = tempfile::tempdir().unwrap();
    let run = |_| {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "one_process_makes_uses_and_removes_it"])
            .env("TMPDIR", tmp.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let all: Vec<_> = (0..8).map(run).collect();
    for child in all {
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}{}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "left behind");
}
