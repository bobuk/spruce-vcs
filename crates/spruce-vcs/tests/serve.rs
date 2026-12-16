//! `spruce serve --port 0 --read-only --json`: the chosen port comes out as JSON, every kind of link answers 200, old
//! links keep working, and nothing can be changed through the server.

mod common;
use common::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Stdio};

/// Kill the server when the test ends, pass or fail.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, out)
}

#[test]
fn port_zero_read_only_and_stable_links() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    env.ok(&dir, &["agent", "install", "claude"]);
    let ev = |extra: Value| {
        let mut v = json!({ "session_id": "sess-9", "cwd": dir });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        env.hook(&dir, v);
    };
    ev(json!({ "hook_event_name": "UserPromptSubmit", "prompt": "Write notes" }));
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("docs/notes.txt"), "one\ntwo\n").unwrap();
    ev(json!({ "hook_event_name": "PostToolUse", "tool_name": "Write",
               "tool_input": { "file_path": "docs/notes.txt", "content": "one\ntwo\n" }, "tool_response": {} }));
    ev(json!({ "hook_event_name": "Stop" }));
    let branch = env.ok(&dir, &["status"])["branch"].as_str().unwrap().to_string();
    env.ok(&dir, &["finish", "--desc", "Notes"]);
    env.ok(&dir, &["merge", &branch]);
    env.ok(&dir, &["start", "--name", "open-one", "open one"]);

    let child = env
        .cmd(
            env!("CARGO_BIN_EXE_spruce"),
            &dir,
            &["--json", "serve", "--port", "0", "--read-only", "--fetch-interval", "0"],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut server = Server(child);
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    let port = v["port"].as_u64().unwrap() as u16;
    assert!(port > 0 && v["ok"] == true && v["read_only"] == true, "{v}");
    assert_eq!(v["url"], format!("http://127.0.0.1:{port}/"));
    assert!(v["pid"].as_u64().is_some());

    for path in [
        "/".to_string(),
        format!("/branch/{branch}"),
        "/branch/open-one".into(),
        "/journal/sess-9".into(),
        "/journal/sess-9/2".into(),
        "/why/docs/notes.txt".into(),
        "/why/docs/notes.txt?line=2".into(),
        // older links
        "/session/sess-9".into(),
        "/session/sess-9/2".into(),
        "/why?path=docs/notes.txt&line=2".into(),
    ] {
        let (code, body) = request(port, "GET", &path, "");
        assert_eq!(code, 200, "GET {path}:\n{}", &body[..body.len().min(400)]);
    }
    let (_, page) = request(port, "GET", "/why/docs/notes.txt?line=2", "");
    assert!(page.contains("Write notes"), "the line's prompt is shown");
    let (_, page) = request(port, "GET", &format!("/branch/{branch}"), "");
    assert!(page.contains("/journal/sess-9"), "pages link with the new form");
    assert!(!page.contains("method=\"post\""), "no forms in read-only mode");
    // the overview leads with what waits for a person; journal lines are typed for colour
    let (_, page) = request(port, "GET", "/", "");
    assert!(page.contains("class=\"strip\"") && page.contains("Waiting for you · 0"), "overview layout");
    let (_, page) = request(port, "GET", "/journal/sess-9", "");
    assert!(page.contains("k k-tool"), "step kinds carry a class");
    let (code, _) = request(port, "POST", "/branch/open-one/close", "reason=x");
    assert_eq!(code, 403);
    assert_eq!(env.ok(&dir, &["status"])["status"], "open", "nothing changed");
    let (code, _) = request(port, "GET", "/journal/no-such-session/1", "");
    assert_eq!(code, 404);
    let (code, page) = request(port, "GET", "/ops", "");
    assert!(code == 200 && page.contains("Operation log") && page.contains("finish"), "operations page");

    // theme: a cookie, picked from the header control, honoured by pages and the stylesheet
    let get = |path: &str, extra: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}Connection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    let page = get("/", "");
    assert!(page.contains("class=\"theme\" href=\"/theme?set=light\""), "auto by default, next is light");
    let css = get("/style.css", "");
    assert!(css.contains("@media (prefers-color-scheme: dark)") && css.contains("color-scheme: light dark;"));
    let r = get("/theme?set=dark", &format!("Referer: http://127.0.0.1:{port}/history?x=1\r\n"));
    assert!(r.starts_with("HTTP/1.1 303") && r.contains("Location: /history?x=1\r\n"), "back to the page: {r}");
    assert!(r.contains("Set-Cookie: spruce-theme=dark; Path=/;"), "{r}");
    let r = get("/theme?set=light", "Referer: http://elsewhere.example/x\r\n");
    assert!(r.contains("Location: /\r\n"), "never back to another site: {r}");
    let css = get("/style.css", "Cookie: spruce-theme=dark\r\n");
    assert!(!css.contains("prefers-color-scheme") && css.contains("@media all") && css.contains("color-scheme: dark;"));
    let css = get("/style.css", "Cookie: x=1; spruce-theme=light\r\n");
    assert!(!css.contains("prefers-color-scheme") && css.contains("@media not all"));
    assert!(get("/", "Cookie: spruce-theme=light\r\n").contains("href=\"/theme?set=dark\""));
    assert!(get("/theme?set=auto", "").contains("Set-Cookie: spruce-theme=; Path=/; Max-Age=0"));
}

/// `serve status`/`stop`/`serve` find a server whose binary path holds a space (CM's deploy folder on the Mac).
#[test]
fn lifecycle_with_space_in_binary_path() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    let bin_dir = env.root.join("with space");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let bin = bin_dir.join("spruce");
    std::fs::copy(env!("CARGO_BIN_EXE_spruce"), &bin).unwrap();
    let bin = bin.to_str().unwrap().to_string();

    let mut child = env
        .cmd(&bin, &dir, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let server = Server(child);
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    let url =
        line.split_whitespace().find(|w| w.starts_with("http://")).unwrap_or_else(|| panic!("{line:?}")).to_string();

    let v = env.ok(&dir, &["serve", "status"]);
    let running = v["running"].as_array().unwrap();
    assert_eq!(running.len(), 1, "{v}");
    assert_eq!(running[0]["pid"], pid);
    assert_eq!(running[0]["url"], url);

    let (_, again) = env.spruce(&dir, &["serve", "--port", "0", "--fetch-interval", "0"]);
    assert_eq!(again["already_running"], true, "{again}");
    assert_eq!(again["pid"], pid);

    let v = env.ok(&dir, &["serve", "stop"]);
    assert_eq!(v["stopped"], json!([pid]), "{v}");
    assert!(!dir.join(".git/spruce/serve.json").exists());
    drop(server);
}
