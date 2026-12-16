//! `spruce verify` and `spruce log`: who landed each commit on main, checked against `.spruce/people.toml`.

mod common;
use common::*;

const PEOPLE: &str = r#"
[[people]]
name = "Tester"
email = "t@example.com"

[[people]]
name = "Merge Queue"
email = "queue@example.com"
role = "external_agent"
on_behalf_of = "t@example.com"

[[people]]
name = "Rogue Robot"
email = "robot@example.com"
role = "external_agent"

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

#[test]
fn people_external_agents_and_plain_agents() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    // without people.toml landers are listed but not checked
    task(&env, &dir, "policy", ".spruce/people.toml", PEOPLE);
    let v = env.ok(&dir, &["verify"]);
    assert_eq!(v["people"], false, "{v:#}");
    env.ok(&dir, &["merge", "policy"]);

    // 1. a person lands with spruce merge: Spruce-Merged-By is them
    task(&env, &dir, "by-person", "a.txt", "a");
    env.ok(&dir, &["merge", "by-person"]);

    // 2. an external agent lands a branch it was given (S3 flow) for the person
    env.git(&dir, &["switch", "-q", "-c", "by-queue", "main"]);
    std::fs::write(dir.join("q.txt"), "q").unwrap();
    env.git(&dir, &["add", "q.txt"]);
    env.git(&dir, &["commit", "-q", "-m", "wip"]);
    env.ok(&dir, &["branch", "adopt", "by-queue", "--desc", "Task by-queue", "--external-id", "Q-1"]);
    let queue = "Merge Queue <queue@example.com>";
    let t = env.ok(&dir, &["branch", "trailers", "by-queue", "--by", queue]);
    env.git(&dir, &["switch", "-q", "--detach", "main"]);
    env.git(&dir, &["merge", "-q", "--squash", "by-queue"]);
    env.git(&dir, &["commit", "-q", "-m", &format!("Task by-queue\n\n{}", t["trailers"].as_str().unwrap())]);
    let sha = env.git(&dir, &["rev-parse", "HEAD"]);
    env.git(&dir, &["update-ref", "refs/heads/main", &sha]);
    env.ok(&dir, &["branch", "merged", "by-queue", "--commit", &sha, "--by", queue]);

    let v = env.ok(&dir, &["verify"]);
    assert_eq!((v["ok"].as_bool(), v["violations"].as_u64(), v["people"].as_bool()), (Some(true), Some(0), Some(true)));
    let p = landing(&v, "Task by-person");
    assert_eq!((p["merged_by"].as_str(), p["role"].as_str()), (Some("Tester <t@example.com>"), Some("person")));
    assert_eq!(p["merged_by_source"], "trailer");
    let q = landing(&v, "Task by-queue");
    assert_eq!((q["merged_by"].as_str(), q["role"].as_str()), (Some(queue), Some("external_agent")));
    assert_eq!(q["on_behalf_of"], "Tester <t@example.com>");
    assert_eq!(q["branch"], "by-queue");

    // log shows who landed each commit
    let log = env.ok(&dir, &["log"]);
    let commits = log["commits"].as_array().unwrap();
    assert_eq!(commits[0]["merged_by"], queue);
    assert_eq!(commits[1]["merged_by"], "Tester <t@example.com>");
    assert_eq!(commits[1]["branch"], "by-person");
    assert_eq!(env.ok(&dir, &["log", "-n", "1"])["commits"].as_array().unwrap().len(), 1);

    // 3. a plain agent lands: reported, exit 1
    task(&env, &dir, "by-agent", "b.txt", "b");
    let (code, v) = spruce_as(&env, &dir, ("Claude", "agent@example.com"), &["merge", "by-agent"]);
    assert_eq!(code, 0, "{v:#}");
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (1, Some("violations")), "{v:#}");
    let a = landing(&v, "Task by-agent");
    assert_eq!(a["role"], "agent");
    assert_eq!(a["violations"][0]["kind"], "agent_landed");
    assert_eq!(v["violations"], 1, "only the agent's landing: {v:#}");

    // an external agent that acts for nobody, a stranger, and a commit pushed around spruce
    task(&env, &dir, "by-robot", "r.txt", "r");
    spruce_as(&env, &dir, ("Rogue Robot", "robot@example.com"), &["merge", "by-robot"]);
    task(&env, &dir, "by-stranger", "s.txt", "s");
    spruce_as(&env, &dir, ("Stranger", "who@example.com"), &["merge", "by-stranger"]);
    env.git(&dir, &["switch", "-q", "--detach", "main"]);
    std::fs::write(dir.join("sneaky.txt"), "x").unwrap();
    env.git(&dir, &["add", "sneaky.txt"]);
    env.git(&dir, &["commit", "-q", "-m", "Sneaky direct commit"]);
    let sneaky = env.git(&dir, &["rev-parse", "HEAD"]);
    env.git(&dir, &["update-ref", "refs/heads/main", &sneaky]);
    let (_, v) = env.spruce(&dir, &["verify"]);
    let kinds = |t: &str| -> Vec<String> {
        landing(&v, t)["violations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["kind"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(kinds("Task by-robot"), ["no_sponsor"]);
    assert_eq!(kinds("Task by-stranger"), ["unknown_lander"]);
    assert_eq!(kinds("Sneaky direct commit"), ["no_trailers"]);
    assert_eq!(landing(&v, "Sneaky direct commit")["merged_by_source"], "committer");
    assert_eq!(v["violations"], 4);
}

/// A commit on main made with plain git, committed as `who` (name, email). Returns its id.
fn plain_commit(env: &Env, dir: &Path, who: (&str, &str), file: &str, title: &str) -> String {
    env.git(dir, &["switch", "-q", "--detach", "main"]);
    std::fs::write(dir.join(file), title).unwrap();
    env.git(dir, &["add", file]);
    let (name, email) = (format!("user.name={}", who.0), format!("user.email={}", who.1));
    env.git(dir, &["-c", &name, "-c", &email, "commit", "-q", "-m", title]);
    let sha = env.git(dir, &["rev-parse", "HEAD"]);
    env.git(dir, &["update-ref", "refs/heads/main", &sha]);
    env.git(dir, &["switch", "-q", "main"]);
    sha
}

fn kinds(v: &Value, title: &str, accepted: bool) -> Vec<String> {
    landing(v, title)["violations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["accepted"] == accepted)
        .map(|x| x["kind"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn accepted_exceptions_in_verify_toml() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    task(&env, &dir, "policy", ".spruce/people.toml", PEOPLE);
    env.ok(&dir, &["merge", "policy"]);
    let policy = env.git(&dir, &["rev-parse", "main"]);
    // landed around spruce: by a listed person (no_trailers), by a stranger (no_trailers, unknown_lander)
    let by_tester = plain_commit(&env, &dir, ("Tester", "t@example.com"), "p.txt", "Plain by tester");
    let by_stranger = plain_commit(&env, &dir, ("Stranger", "who@example.com"), "s.txt", "Plain by stranger");
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["violations"].as_u64()), (1, Some(3)), "{v:#}");

    let stale = "0123456789abcdef0123456789abcdef01234567";
    let toml = format!(
        r#"
[[accept]]
commit = "{by_tester}"
reason = "landed before spruce trailers"

[[accept]]
commit = "{by_stranger}"
reason = "a stranger's fix, trailers missing"
kinds = ["no_trailers", "agent_landed"]

[[accept]]
commit = "{stale}"
reason = "rewritten away"

[[accept]]
commit = "{policy}"
reason = "nothing wrong with it"
"#
    );
    task(&env, &dir, "accept", ".spruce/verify.toml", &toml);
    // a branch's copy is a proposal: nothing is accepted yet
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["violations"].as_u64(), v["accepted"].as_u64()), (1, Some(3), Some(0)), "{v:#}");
    env.ok(&dir, &["merge", "accept"]);

    // the kinds-limited entry leaves the stranger's unknown_lander counted
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (1, Some("violations")), "{v:#}");
    assert_eq!((v["violations"].as_u64(), v["accepted"].as_u64()), (Some(1), Some(2)), "{v:#}");
    let t = landing(&v, "Plain by tester");
    assert_eq!(t["accepted"], "landed before spruce trailers");
    assert_eq!(kinds(&v, "Plain by tester", true), ["no_trailers"]);
    let s = landing(&v, "Plain by stranger");
    assert_eq!(s["accepted"], "a stranger's fix, trailers missing");
    assert_eq!(kinds(&v, "Plain by stranger", true), ["no_trailers"]);
    assert_eq!(kinds(&v, "Plain by stranger", false), ["unknown_lander"]);
    assert_eq!(landing(&v, "Task policy")["accepted"], Value::Null);
    assert_eq!(landing(&v, "Task accept")["accepted"], Value::Null);
    // stale entries are warnings
    let warnings: Vec<(String, String)> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["kind"].as_str().unwrap().to_string(), w["commit"].as_str().unwrap().to_string()))
        .collect();
    let w = |k: &str, c: &str| (k.to_string(), c.to_string());
    assert_eq!(
        warnings,
        [w("accept_unused_kind", &by_stranger), w("accept_not_checked", stale), w("accept_nothing", &policy)],
        "{v:#}"
    );

    // accept every kind of the stranger's commit: clean, exit 0, accepted ones still reported
    env.ok(&dir, &["start", "--name", "accept-all", "accept-all"]);
    std::fs::write(dir.join(".spruce/verify.toml"), toml.replace(", \"agent_landed\"]", ", \"unknown_lander\"]"))
        .unwrap();
    env.ok(&dir, &["finish", "--desc", "Task accept-all"]);
    env.ok(&dir, &["merge", "accept-all"]);
    let v = env.ok(&dir, &["verify"]);
    assert_eq!((v["ok"].as_bool(), v["violations"].as_u64(), v["accepted"].as_u64()), (Some(true), Some(0), Some(3)));
    assert_eq!(kinds(&v, "Plain by stranger", true), ["no_trailers", "unknown_lander"]);
    assert_eq!(v["warnings"].as_array().unwrap().len(), 2, "{v:#}");
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["verify"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let short = &by_tester[..10];
    assert!(text.contains(&format!("ok~ {short}")), "{text}");
    assert!(text.contains("   ~ no_trailers: "), "{text}");
    assert!(text.contains("   ~ accepted in .spruce/verify.toml: landed before spruce trailers"), "{text}");
    assert!(text.contains(&format!("warning: .spruce/verify.toml: {} has no violations", &policy[..10])), "{text}");
    assert!(text.contains("no violations (3 accepted, 2 warning(s))"), "{text}");

    // a broken file is an error, not a silent pass
    env.ok(&dir, &["start", "--name", "broken", "broken"]);
    std::fs::write(dir.join(".spruce/verify.toml"), "[[accept]]\ncommit = \"abc1234\"\nreason = \"short\"\n").unwrap();
    env.ok(&dir, &["finish", "--desc", "Task broken"]);
    env.ok(&dir, &["merge", "broken"]);
    let (code, v) = env.spruce(&dir, &["verify"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (2, Some("bad_verify_toml")), "{v:#}");
}
