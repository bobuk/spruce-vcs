//! Marks in the viewer: `/marks`, `/mark/<name>` with every event, badges on the history and commit pages, and no
//! way to move a mark from the web.

mod common;
use common::*;

/// Land a one-file task on main.
fn land(env: &Env, dir: &Path, name: &str) -> String {
    env.ok(dir, &["start", "--name", name, name]);
    std::fs::write(dir.join(format!("{name}.txt")), name).unwrap();
    env.ok(dir, &["finish", "--desc", &format!("Task {name}")]);
    env.ok(dir, &["merge", name])["commit"].as_str().unwrap().to_string()
}

fn short(sha: &str) -> &str {
    &sha[..7]
}

#[test]
fn marks_pages_badges_and_no_actions() {
    let env = Env::new();
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let dir = env.root.join("app");

    // no marks yet: the page says how to make one
    let v = env.viewer(&dir, false);
    let (code, page) = v.get("/marks");
    assert_eq!(code, 200, "{page}");
    assert!(page.contains("No marks.") && page.contains("spruce mark create prod"), "empty state");
    drop(v);

    let one = land(&env, &dir, "one");
    let two = land(&env, &dir, "two");
    env.ok(&dir, &["mark", "create", "prod", "--at", "main~1"]);
    env.ok(&dir, &["mark", "move", "prod"]);
    env.ok(&dir, &["mark", "rollback", "prod", "main~1", "--reason", "broke login"]);
    env.ok(&dir, &["mark", "log", "prod", "deployed to <eu-1>"]);
    env.ok(&dir, &["mark", "create", "staging"]);
    env.ok(&dir, &["mark", "pause", "staging", "--reason", "freeze & hold"]);

    // not read-only on purpose: even then the mark pages carry no forms
    let v = env.viewer(&dir, false);
    let (code, page) = v.get("/marks");
    assert_eq!(code, 200, "{page}");
    assert!(page.contains("href=\"/mark/prod\"") && page.contains("href=\"/mark/staging\""), "both marks");
    assert!(page.contains(&format!("href=\"/commit/{one}\"")), "prod's target is linked");
    assert!(page.contains(&format!("href=\"/commit/{two}\"")), "staging's target is linked");
    assert!(page.contains("1 behind main") && page.contains("at main"), "behind counts");
    assert!(page.contains("paused: freeze &amp; hold"), "paused with its reason, escaped");
    assert!(page.contains("Task one") && page.contains("Task two"), "the targets' titles");
    assert!(page.contains("2 mark(s), 1 paused"));

    let (code, page) = v.get("/mark/prod");
    assert_eq!(code, 200, "{page}");
    assert!(page.contains("Events · 4"), "create, move, rollback, log");
    for (cls, kind) in [("ready", "create"), ("plain", "move"), ("warn", "rollback"), ("open", "log")] {
        assert!(page.contains(&format!("<span class=\"pill {cls}\">{kind}</span>")), "{kind}");
    }
    assert!(page.contains("broke login"), "the rollback's reason");
    assert!(page.contains("deployed to &lt;eu-1&gt;"), "the log entry, escaped");
    assert!(page.contains(short(&one)) && page.contains(short(&two)), "targets of the events");
    assert!(page.find("deployed to").unwrap() < page.find("broke login").unwrap(), "newest first");
    assert!(!page.contains("method=\"post\""), "read-only: no forms");

    let (code, page) = v.get("/mark/staging");
    assert_eq!(code, 200, "{page}");
    assert!(page.contains("hint warn") && page.contains("spruce mark resume staging"), "paused hint");
    assert!(page.contains("freeze &amp; hold") && !page.contains("freeze & hold"));
    assert!(!page.contains("method=\"post\""));

    let (code, _) = v.get("/mark/nope");
    assert_eq!(code, 404);

    // badges: on the history graph (and the overview's), on the commit page with a link to the mark
    let (_, page) = v.get("/history");
    assert!(page.contains("href=\"/marks\""), "history links to the marks page");
    assert!(page.contains("class=\"mark-badge\" title=\"mark prod points here\">prod</span>"), "prod badge");
    assert!(page.contains("class=\"mark-badge paused\""), "staging is paused");
    let (_, page) = v.get("/");
    assert!(page.contains(">prod</span>"), "the overview graph too");
    let (_, page) = v.get(&format!("/commit/{one}"));
    assert!(page.contains("href=\"/mark/prod\""), "commit page links to the mark");
    assert!(!page.contains("href=\"/mark/staging\""), "only the marks at this commit");
    let (_, page) = v.get(&format!("/commit/{two}"));
    assert!(page.contains("href=\"/mark/staging\"") && !page.contains("href=\"/mark/prod\""));

    // nothing posted to a mark address changes it
    for path in ["/mark/prod", "/mark/prod/move", "/marks"] {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", v.port)).unwrap();
        use std::io::{Read, Write};
        write!(
            s,
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: http://127.0.0.1:{p}\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n",
            p = v.port
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(!out.starts_with("HTTP/1.1 2") && !out.starts_with("HTTP/1.1 303"), "POST {path}: {out}");
    }
    assert_eq!(env.git(&dir, &["rev-parse", "refs/marks/prod"]), one, "prod did not move");
}
