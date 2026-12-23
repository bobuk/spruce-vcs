//! A repository with no spruce files in its tree: `people.toml` and `verify.toml` come from the common git dir
//! (`<git dir>/spruce/`) when main has none, main's files win when present, and the merge drivers work from
//! `<git dir>/info/attributes`.

mod common;
use common::*;

const PEOPLE: &str = r#"
[[people]]
name = "Tester"
email = "t@example.com"

[[people]]
name = "Claude"
email = "agent@example.com"
role = "agent"
"#;

/// Run spruce as someone else (git's user.name / user.email through GIT_CONFIG_*).
fn spruce_as(env: &Env, dir: &Path, who: (&str, &str), args: &[&str]) -> (i32, Value) {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    let out = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a)
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "user.name")
        .env("GIT_CONFIG_VALUE_0", who.0)
        .env("GIT_CONFIG_KEY_1", "user.email")
        .env("GIT_CONFIG_VALUE_1", who.1)
        .output()
        .unwrap();
    (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
}

fn task(env: &Env, dir: &Path, name: &str, file: &str, text: &str) {
    env.ok(dir, &["start", "--name", name, name]);
    let p = dir.join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
    env.ok(dir, &["finish", "--desc", &format!("Task {name}")]);
}

fn landing<'a>(v: &'a Value, title: &str) -> &'a Value {
    v["landings"].as_array().unwrap().iter().find(|l| l["title"] == title).unwrap_or_else(|| panic!("{title}: {v:#}"))
}

fn same_file(v: &Value, want: &Path) {
    let got = Path::new(v.as_str().unwrap_or_else(|| panic!("not a path: {v}"))).canonicalize().unwrap();
    assert_eq!(got, want.canonicalize().unwrap());
}

fn verify_text(env: &Env, dir: &Path) -> String {
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &["verify"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

#[test]
fn people_and_verify_from_the_git_dir_and_the_repository_file_wins() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let local = dir.join(".git/spruce");
    std::fs::create_dir_all(&local).unwrap();
    let (people_local, verify_local) = (local.join("people.toml"), local.join("verify.toml"));
    std::fs::write(&people_local, PEOPLE).unwrap();

    task(&env, &dir, "by-person", "a.txt", "a");
    env.ok(&dir, &["merge", "by-person"]);
    task(&env, &dir, "by-agent", "b.txt", "b");
    let (code, v) = spruce_as(&env, &dir, ("Claude", "agent@example.com"), &["merge", "by-agent"]);
    assert_eq!(code, 0, "{v:#}");
    let by_agent = env.git(&dir, &["rev-parse", "main"]);

    // the local people.toml is the policy: roles and the agent's landing as with main's file
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (1, Some("violations")), "{v:#}");
    assert_eq!((v["people"].as_bool(), v["violations"].as_u64()), (Some(true), Some(1)), "{v:#}");
    same_file(&v["people_file"], &people_local);
    assert_eq!(v["verify_file"], Value::Null);
    assert_eq!(landing(&v, "Task by-person")["role"], "person");
    let a = landing(&v, "Task by-agent");
    assert_eq!((a["role"].as_str(), a["violations"][0]["kind"].as_str()), (Some("agent"), Some("agent_landed")));
    // a stranger: the message names the local file
    task(&env, &dir, "by-stranger", "s.txt", "s");
    spruce_as(&env, &dir, ("Stranger", "who@example.com"), &["merge", "by-stranger"]);
    let by_stranger = env.git(&dir, &["rev-parse", "main"]);
    let (_, v) = env.spruce(&dir, &["verify"]);
    let s = &landing(&v, "Task by-stranger")["violations"][0];
    assert_eq!(s["kind"], "unknown_lander");
    assert!(
        s["message"].as_str().unwrap().ends_with("people.toml")
            && s["message"].as_str().unwrap().contains(".git/spruce")
    );

    // the local verify.toml accepts them
    let accept = format!(
        "[[accept]]\ncommit = \"{by_agent}\"\nreason = \"tried by hand\"\n\n\
         [[accept]]\ncommit = \"{by_stranger}\"\nreason = \"a guest\"\n"
    );
    std::fs::write(&verify_local, &accept).unwrap();
    let v = env.ok(&dir, &["verify"]);
    assert_eq!((v["violations"].as_u64(), v["accepted"].as_u64()), (Some(0), Some(2)), "{v:#}");
    same_file(&v["verify_file"], &verify_local);
    let text = verify_text(&env, &dir);
    assert!(
        text.contains(&format!("   ~ accepted in {}: tried by hand", v["verify_file"].as_str().unwrap())),
        "{text}"
    );

    // a linked worktree reads the same files (the common git dir)
    let wt = env.root.join("wt");
    env.git(&dir, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap(), "main"]);
    let w = env.ok(&wt, &["verify"]);
    same_file(&w["people_file"], &people_local);
    assert_eq!(w["accepted"], 2);

    // `spruce log` is the same with local files: who landed each commit
    let log = env.ok(&dir, &["log"]);
    assert_eq!(log["commits"][0]["merged_by"], "Stranger <who@example.com>");

    // a broken local file is an error that names it
    std::fs::write(&people_local, "[[people]]\nrole = \"boss\"\n").unwrap();
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_people")), "{v:#}");
    assert!(v["error"]["message"].as_str().unwrap().contains(".git/spruce/people.toml"), "{v:#}");
    std::fs::write(&people_local, PEOPLE).unwrap();

    // main's people.toml wins from the landing after it on; those before it are judged by the local file, as they were
    task(&env, &dir, "policy", ".spruce/people.toml", "[[people]]\nname = \"Tester\"\nemail = \"t@example.com\"\n");
    env.ok(&dir, &["merge", "policy"]);
    let v = env.ok(&dir, &["verify"]);
    assert_eq!(v["people_file"], ".spruce/people.toml");
    let a = landing(&v, "Task by-agent");
    assert_eq!((a["role"].as_str(), a["violations"][0]["kind"].as_str()), (Some("agent"), Some("agent_landed")));
    assert_eq!((&a["judged_by"], &landing(&v, "Task policy")["judged_by"]), (&"local".into(), &"local".into()));
    task(&env, &dir, "by-agent-again", "b.txt", "c");
    spruce_as(&env, &dir, ("Claude", "agent@example.com"), &["merge", "by-agent-again"]);
    let (_, w) = env.spruce(&dir, &["verify"]);
    let again = landing(&w, "Task by-agent-again");
    assert_eq!((&again["role"], &again["violations"][0]["kind"]), (&Value::Null, &"unknown_lander".into()));
    assert_eq!(v["accepted"], 2, "the local verify.toml accepts every kind: {v:#}");

    // main's verify.toml wins too: it accepts only the agent's commit
    task(
        &env,
        &dir,
        "accepts",
        ".spruce/verify.toml",
        &format!("[[accept]]\ncommit = \"{by_agent}\"\nreason = \"r\"\n"),
    );
    env.ok(&dir, &["merge", "accepts"]);
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["verify_file"].as_str()), (1, Some(".spruce/verify.toml")), "{v:#}");
    assert_eq!((v["violations"].as_u64(), v["accepted"].as_u64()), (Some(2), Some(1)), "{v:#}");
    let text = verify_text(&env, &dir);
    assert!(text.contains("   ~ accepted in .spruce/verify.toml: r"), "{text}");
}

/// The lines `spruce init` would put in `.gitattributes`.
fn attribute_lines(env: &Env) -> String {
    let tmp = env.root.join("attrs");
    std::fs::create_dir_all(&tmp).unwrap();
    spruce_vcs_core::lockmerge::write_attributes(&tmp).unwrap();
    std::fs::read_to_string(tmp.join(".gitattributes")).unwrap()
}

#[test]
fn merge_drivers_from_info_attributes_with_no_spruce_files_in_the_tree() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    // spruce's files leave the tree: the config goes to the git dir, the attributes to info/attributes
    std::fs::create_dir_all(dir.join(".git/spruce")).unwrap();
    std::fs::copy(dir.join(".spruce/config.toml"), dir.join(".git/spruce/config.toml")).unwrap();
    std::fs::create_dir_all(dir.join(".git/info")).unwrap();
    std::fs::write(dir.join(".git/info/attributes"), attribute_lines(&env)).unwrap();
    env.ok(&dir, &["start", "--name", "no-files", "no-files"]);
    std::fs::remove_file(dir.join(".gitattributes")).unwrap();
    std::fs::remove_dir_all(dir.join(".spruce")).unwrap();
    env.ok(&dir, &["finish", "--desc", "No spruce files"]);
    env.ok(&dir, &["merge", "no-files"]);
    let tree = env.git(&dir, &["ls-tree", "--name-only", "main"]);
    assert!(!tree.contains(".gitattributes") && !tree.contains(".spruce"), "{tree}");

    // a base with a code file and a lock file
    let base = "import os\n\n\ndef one():\n    return 1\n";
    let line = |m: &str| format!("example.com/{m} v1.0.0 h1:{m}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n");
    env.ok(&dir, &["start", "--name", "base", "base"]);
    std::fs::write(dir.join("app.py"), base).unwrap();
    std::fs::write(dir.join("go.sum"), line("base")).unwrap();
    env.ok(&dir, &["finish", "--desc", "Base"]);
    env.ok(&dir, &["merge", "base"]);
    // two tasks add a function at the same place and a line at the end of the lock: both conflict as lines
    for (name, import) in [("two", "sys"), ("three", "json")] {
        env.ok(&dir, &["start", "--name", name, name]);
        let code = format!("import os\nimport {import}\n{}\n\ndef {name}():\n    return {import}\n", &base[10..]);
        std::fs::write(dir.join("app.py"), code).unwrap();
        std::fs::write(dir.join("go.sum"), line("base") + &line(name)).unwrap();
        env.ok(&dir, &["finish", "--desc", name]);
        env.ok(&dir, &["switch", "--detach"]);
    }
    let plain = env
        .cmd(
            "git",
            &dir,
            &[
                "-c",
                "merge.spruce-code.driver=false",
                "-c",
                "merge.spruce-lock.driver=false",
                "merge-tree",
                "--write-tree",
                "--name-only",
                "two",
                "three",
            ],
        )
        .output()
        .unwrap();
    assert_eq!(plain.status.code(), Some(1), "a line merge conflicts");

    env.ok(&dir, &["merge", "two"]);
    let v = env.ok(&dir, &["merge", "three"]);
    assert_eq!(v["structural"], json!(["app.py"]), "{v:#}");
    let merged = env.git(&dir, &["show", "main:app.py"]);
    assert!(merged.contains("def two()") && merged.contains("def three()") && !merged.contains("<<<<<<<"), "{merged}");
    let sum = env.git(&dir, &["show", "main:go.sum"]);
    assert_eq!(sum.trim(), (line("base") + &line("three") + &line("two")).trim(), "{sum}");
    let tree = env.git(&dir, &["ls-tree", "--name-only", "main"]);
    assert!(!tree.contains(".gitattributes") && !tree.contains(".spruce"), "{tree}");
}
