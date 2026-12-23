mod common;
use common::*;
use std::io::Write;

fn search(env: &Env, dir: &Path, args: &[&str]) -> Value {
    let mut a = vec!["search"];
    a.extend_from_slice(args);
    env.ok(dir, &a)
}

fn steps(v: &Value) -> Vec<(String, u64, String)> {
    v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (r["session"].as_str().unwrap().into(), r["step"].as_u64().unwrap(), r["type"].as_str().unwrap().into())
        })
        .collect()
}

/// The highlighted pieces of a result's snippet (offsets are in characters).
fn marked(r: &Value) -> Vec<String> {
    let chars: Vec<char> = r["snippet"].as_str().unwrap().chars().collect();
    r["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| chars[m[0].as_u64().unwrap() as usize..m[1].as_u64().unwrap() as usize].iter().collect())
        .collect()
}

#[test]
fn search_the_journal() {
    let env = Env::new();
    let a = env.root.join("app");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hi\n").unwrap();
    env.git(&a, &["init", "-q"]);
    env.ok(&a, &["init", "--create-remote", "../remote.git"]);
    let hook = |session: &str, extra: Value| {
        let mut v = json!({ "session_id": session, "cwd": a });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        env.hook(&a, v);
    };

    // session s1: a Russian prompt typed on main starts a branch with its first change
    hook(
        "s1",
        json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Переделай Авторизацию: login through OAuth" }),
    );
    std::fs::write(a.join("auth.rs"), "fn login() {}\n").unwrap();
    hook(
        "s1",
        json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
                "tool_input": { "file_path": "auth.rs", "content": "fn login() {}\n" },
                "tool_response": { "stdout": "wrote the zebra file" } }),
    );
    hook(
        "s1",
        json!({ "hook_event_name": "Stop", "last_assistant_message": "Готово: authentication now goes through the OAuth flow" }),
    );
    let b1 = env.ok(&a, &["status"])["branch"].as_str().unwrap().to_string();
    assert!(b1.starts_with("peredelay-avtorizatsiyu"), "{b1}");

    // session s2: another task on another branch
    env.ok(&a, &["switch", "--detach"]);
    hook("s2", json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Add a README section about logging" }));
    std::fs::write(a.join("README.md"), "hi\n\n## Logging\n").unwrap();
    hook(
        "s2",
        json!({ "hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": { "file_path": "README.md" } }),
    );
    hook("s2", json!({ "hook_event_name": "Stop", "last_assistant_message": "Added the logging section." }));
    let b2 = env.ok(&a, &["status"])["branch"].as_str().unwrap().to_string();
    assert_ne!(b1, b2);

    // Cyrillic, any case; the prompt typed on main belongs to the branch it started
    for q in ["авторизацию", "АВТОРИЗАЦИЮ", "Авторизацию"] {
        let v = search(&env, &a, &[q]);
        assert_eq!(v["total"], 1, "{q}: {v:#}");
        let r = &v["results"][0];
        assert_eq!(
            (r["session"].as_str(), r["type"].as_str(), r["field"].as_str()),
            (Some("s1"), Some("prompt"), Some("prompt"))
        );
        assert_eq!(r["branch"], b1.as_str());
        assert_eq!(marked(r), ["Авторизацию"]);
        assert!(r["time"].is_string() && r["step"].as_u64().is_some());
    }

    // Latin words: all must match, anywhere in the step; newest first
    let v = search(&env, &a, &["oauth"]);
    assert_eq!(steps(&v).iter().map(|s| s.2.as_str()).collect::<Vec<_>>(), ["message", "prompt"], "{v:#}");
    assert_eq!(marked(&v["results"][0]), ["OAuth"]);
    assert_eq!(search(&env, &a, &["through", "OAUTH"])["total"], 2);
    assert_eq!(search(&env, &a, &["oauth", "logging"])["total"], 0);

    // a quoted phrase must match as a whole
    let v = search(&env, &a, &["\"through OAuth\""]);
    assert_eq!(v["total"], 1, "{v:#}");
    assert_eq!(v["results"][0]["type"], "prompt");
    assert_eq!(marked(&v["results"][0]), ["through OAuth"]);
    assert_eq!(search(&env, &a, &["\"through the\"", "flow"])["results"][0]["type"], "message");

    // type filter
    assert_eq!(steps(&search(&env, &a, &["--type", "prompt", "oauth"]))[0].2, "prompt");
    assert_eq!(search(&env, &a, &["--type", "prompt", "oauth"])["total"], 1);
    assert_eq!(steps(&search(&env, &a, &["--type", "message", "oauth"]))[0].2, "message");
    let v = search(&env, &a, &["--type", "tool", "auth.rs"]);
    assert_eq!(v["total"], 1, "{v:#}");
    assert_eq!(v["results"][0]["type"], "tool");
    assert_eq!(search(&env, &a, &["--type", "tool", "oauth"])["total"], 0);

    // branch and session filters
    assert_eq!(search(&env, &a, &["--branch", &b1, "oauth"])["total"], 2);
    assert_eq!(search(&env, &a, &["--branch", &b2, "oauth"])["total"], 0);
    let v = search(&env, &a, &["--branch", &b2, "logging"]);
    assert_eq!(steps(&v).iter().map(|s| s.2.as_str()).collect::<Vec<_>>(), ["message", "prompt"], "{v:#}");
    assert_eq!(search(&env, &a, &["--session", "s2", "oauth"])["total"], 0);

    // -n limits the results, total counts all
    let v = search(&env, &a, &["-n", "1", "oauth"]);
    assert_eq!((v["total"].as_u64(), v["results"].as_array().unwrap().len()), (Some(2), 1));

    // tool outputs only with --deep
    assert_eq!(search(&env, &a, &["zebra"])["total"], 0);
    let v = search(&env, &a, &["--deep", "zebra"]);
    assert_eq!((v["total"].as_u64(), v["results"][0]["field"].as_str()), (Some(1), Some("output")), "{v:#}");

    // usage errors
    assert_eq!(env.spruce(&a, &["search", "\"\""]).0, 2);
    assert_eq!(env.spruce(&a, &["search", "--type", "nope", "x"]).0, 2);
    assert_eq!(env.spruce(&a, &["search", "--session", "nope", "x"]).0, 2);

    // the cache follows the journal: new steps are found, and it is keyed by the ref tip
    let cache = a.join(".git/spruce/search-cache/s1.json");
    assert!(cache.exists());
    hook("s1", json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Теперь добавь выход из аккаунта" }));
    assert_eq!(search(&env, &a, &["выход"])["total"], 1);
    let c: Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(c["tip"], env.git(&a, &["rev-parse", "refs/spruce/journal/s1"]));
    // a cache that does not match the ref is rebuilt, not trusted
    std::fs::write(&cache, r#"{"version":1,"tip":"0000000000000000000000000000000000000000","docs":[]}"#).unwrap();
    assert_eq!(search(&env, &a, &["авторизацию"])["total"], 1);

    // human output highlights the match
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["search", "oauth"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("2 matches") && text.contains("«OAuth»") && text.contains(&b1), "{text}");

    // ---- web viewer ----
    let mut server = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    struct Reap(std::process::Child);
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.stderr.take().unwrap()), &mut line).unwrap();
    let _reap = Reap(server);
    let addr = line.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    let get = |path: &str| -> (String, String) {
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut resp = String::new();
        std::io::Read::read_to_string(&mut s, &mut resp).unwrap();
        let (head, body) = resp.split_once("\r\n\r\n").unwrap();
        (head.lines().next().unwrap().to_string(), body.to_string())
    };
    let page = |path: &str| {
        let (status, body) = get(path);
        assert!(status.contains("200"), "{path}: {status}");
        body
    };
    // the search box is in the top bar of every page
    assert!(page("/").contains("action=\"/search\""));
    assert!(page("/journal").contains("name=\"q\""));
    // Cyrillic, percent-encoded as a browser sends it; results link to step pages with the match marked
    let body = page("/search?q=%D0%B0%D0%B2%D1%82%D0%BE%D1%80%D0%B8%D0%B7%D0%B0%D1%86%D0%B8%D1%8E");
    assert!(body.contains("<mark>Авторизацию</mark>"), "{body}");
    assert!(body.contains("href=\"/journal/s1/"), "{body}");
    assert!(body.contains(&b1));
    // form spaces arrive as '+'; quotes make a phrase
    let body = page("/search?q=through+oauth");
    assert_eq!(body.matches("class=\"row\"").count(), 2, "{body}");
    let body = page("/search?q=%22through+oauth%22");
    assert_eq!(body.matches("class=\"row\"").count(), 1, "{body}");
    assert!(body.contains("<mark>through OAuth</mark>"), "{body}");
    // type tabs and the branch filter
    let body = page("/search?q=oauth&type=message");
    assert_eq!(body.matches("class=\"row\"").count(), 1);
    assert!(body.contains("authentication now goes"));
    assert!(body.contains("href=\"/search?q=oauth&amp;type=prompt\""), "{body}");
    let body = page(&format!("/search?q=oauth&branch={b2}"));
    assert!(body.contains("No matches."), "{body}");
    // markup in the journal is escaped, the empty query shows just the form
    assert!(!page("/search?q=%3Cscript%3E").contains("<script>"));
    assert!(page("/search").contains("Search the journal"));
    // the step page a result links to exists
    let step = search(&env, &a, &["авторизацию"])["results"][0]["step"].as_u64().unwrap();
    assert!(page(&format!("/session/s1/{step}")).contains("Переделай Авторизацию"));
}
