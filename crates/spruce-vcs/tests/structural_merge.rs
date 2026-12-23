//! The structural merge driver end to end: two parallel tasks add different functions at the same place of a
//! file; a line merge conflicts, `spruce merge` lands both without a conflict and records it.

mod common;
use common::*;

const BASE: &str = "import os\n\n\ndef one():\n    return 1\n";

#[test]
fn two_parallel_branches_merge_without_a_conflict() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    let attrs = std::fs::read_to_string(dir.join(".gitattributes")).unwrap();
    assert!(attrs.contains("*.py merge=spruce-code") && attrs.contains("*.lua merge=spruce-code"), "{attrs}");
    env.ok(&dir, &["start", "--name", "base", "base"]);
    std::fs::write(dir.join("app.py"), BASE).unwrap();
    env.ok(&dir, &["finish", "--desc", "Base"]);
    env.ok(&dir, &["merge", "base"]);

    env.ok(&dir, &["start", "--name", "two", "two"]);
    std::fs::write(
        dir.join("app.py"),
        format!("import os\nimport sys\n{}\n\ndef two():\n    return sys.argv\n", &BASE[10..]),
    )
    .unwrap();
    env.ok(&dir, &["finish", "--desc", "Two"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "three", "three"]);
    std::fs::write(
        dir.join("app.py"),
        format!("import os\nimport json\n{}\n\ndef three():\n    return json.dumps(3)\n", &BASE[10..]),
    )
    .unwrap();
    env.ok(&dir, &["finish", "--desc", "Three"]);
    // not checked out: the automatic pull after the first merge would merge main into it already
    env.ok(&dir, &["switch", "--detach"]);
    // a plain line merge would conflict
    let plain = env
        .cmd(
            "git",
            &dir,
            &[
                "-c",
                "merge.spruce-code.driver=false",
                "merge-tree",
                "--write-tree",
                "--name-only",
                "origin/two",
                "origin/three",
            ],
        )
        .output()
        .unwrap();
    assert_eq!(plain.status.code(), Some(1), "a line merge conflicts");

    env.ok(&dir, &["merge", "two"]);
    let v = env.ok(&dir, &["merge", "three"]);
    assert_eq!(v["structural"], json!(["app.py"]), "{v:#}");
    let merged = env.git(&dir, &["show", "origin/main:app.py"]);
    assert_eq!(
        merged,
        "import os\nimport sys\nimport json\n\n\ndef one():\n    return 1\n\n\ndef two():\n    return sys.argv\n\n\ndef three():\n    return json.dumps(3)\n"
            .trim_end()
    );
    let list = env.ok(&dir, &["branch", "list", "--all"]);
    let three = list["branches"].as_array().unwrap().iter().find(|b| b["name"] == "three").unwrap().clone();
    assert_eq!(three["structural"], json!(["app.py"]));
    let (_, page) = env.viewer(&dir, true).get("/branch/three");
    assert!(page.contains("structural merge"));
    assert_eq!(env.ok(&dir, &["verify"])["violations"], 0);

    // `merge.structural = "off"`: the same situation is a conflict again
    std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
    std::fs::write(dir.join(".git/spruce/config.toml"), "[merge]\nstructural = \"off\"\n").unwrap();
    env.ok(&dir, &["start", "--name", "four", "four"]);
    std::fs::write(dir.join("app.py"), format!("{}\n\ndef four():\n    return 4\n", merged.trim_end())).unwrap();
    env.ok(&dir, &["finish", "--desc", "Four"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "five", "five"]);
    std::fs::write(dir.join("app.py"), format!("{}\n\ndef five():\n    return 5\n", merged.trim_end())).unwrap();
    env.ok(&dir, &["finish", "--desc", "Five"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["merge", "four"]);
    let (code, _) = env.spruce(&dir, &["merge", "five"]);
    assert_eq!(code, 5);
}

#[test]
fn gitattributes_cover_every_grammar() {
    let mut want: Vec<&str> =
        spruce_vcs_merge::Lang::known().iter().flat_map(|l| l.patterns().iter().copied()).collect();
    let mut have: Vec<&str> = spruce_vcs_core::lockmerge::CODE_FILES.to_vec();
    want.sort();
    // `*.h` belongs to C and to C++
    want.dedup();
    have.sort();
    assert_eq!(want, have);
}

#[test]
fn the_same_function_changed_on_both_sides_conflicts_only_there() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--create-remote", "remote.git"]);
    let dir = env.root.join("app");
    let base = "import os\n\n\ndef one():\n    return 1\n\n\ndef keep():\n    return os.sep\n";
    env.ok(&dir, &["start", "--name", "base", "base"]);
    std::fs::write(dir.join("app.py"), base).unwrap();
    env.ok(&dir, &["finish", "--desc", "Base"]);
    env.ok(&dir, &["merge", "base"]);

    env.ok(&dir, &["start", "--name", "six", "six"]);
    std::fs::write(dir.join("app.py"), base.replace("return 1", "return 10") + "\n\ndef six():\n    return 6\n")
        .unwrap();
    env.ok(&dir, &["finish", "--desc", "Six"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["start", "--name", "seven", "seven"]);
    std::fs::write(dir.join("app.py"), base.replace("return 1", "return 11") + "\n\ndef seven():\n    return 7\n")
        .unwrap();
    env.ok(&dir, &["finish", "--desc", "Seven"]);
    env.ok(&dir, &["switch", "--detach"]);
    env.ok(&dir, &["merge", "six"]);

    // seven pulls main: one() conflicts, six() and seven() are both there, outside any markers
    env.ok(&dir, &["switch", "seven"]);
    let v = env.ok(&dir, &["pull"]);
    let paths: Vec<&str> = v["conflicts"].as_array().unwrap().iter().map(|c| c["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["app.py"], "{v:#}");
    let text = std::fs::read_to_string(dir.join("app.py")).unwrap();
    let (start, end) = (text.find("<<<<<<<").unwrap(), text.find(">>>>>>>").unwrap());
    assert_eq!(text.matches("<<<<<<<").count(), 1, "{text}");
    assert!(text.find("def one").unwrap() < start && end < text.find("def keep").unwrap(), "{text}");
    for f in ["def six", "def seven"] {
        let at = text.find(f).unwrap_or_else(|| panic!("{f} missing:\n{text}"));
        assert!(at > end, "{f} is outside the markers");
    }
    // settle it, and the task goes on as usual
    let fixed: String = {
        let mut out = String::new();
        let mut skip = false;
        for l in text.split_inclusive('\n') {
            match l.trim_end() {
                l if l.starts_with("<<<<<<<") => skip = false,
                l if l.starts_with("|||||||") || l == "=======" => skip = true,
                l if l.starts_with(">>>>>>>") => skip = false,
                _ if !skip => out.push_str(l),
                _ => {}
            }
        }
        out
    };
    assert!(fixed.contains("return 11") && !fixed.contains("return 10") && !fixed.contains("<<<"), "{fixed}");
    std::fs::write(dir.join("app.py"), &fixed).unwrap();
    env.ok(&dir, &["resolve"]);
    env.ok(&dir, &["finish", "--desc", "Seven"]);
    env.ok(&dir, &["merge", "seven"]);
    let landed = env.git(&dir, &["show", "origin/main:app.py"]);
    assert!(landed.contains("def six") && landed.contains("def seven") && landed.contains("return 11"), "{landed}");
}
