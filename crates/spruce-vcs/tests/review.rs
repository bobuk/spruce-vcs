mod common;
use common::*;
use std::io::{Read, Write};

/// An agent clone `a` with a finished branch `add-feature`, and a reviewer clone `b`.
fn setup(env: &Env) -> (PathBuf, PathBuf) {
    let a = env.root.join("a");
    let b = env.root.join("b");
    let remote = env.root.join("remote.git");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hello\n").unwrap();
    env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    env.ok(&a, &["start", "Add feature"]);
    std::fs::write(a.join("feature.txt"), "v1\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Add feature"]);
    env.ok(&env.root, &["clone", remote.to_str().unwrap(), b.to_str().unwrap()]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    (a, b)
}

fn ready(env: &Env, dir: &Path, name: &str) -> bool {
    let v = env.ok(dir, &["branch", "list", "--all"]);
    v["branches"].as_array().unwrap().iter().find(|b| b["name"] == name).unwrap()["ready"] == true
}

#[test]
fn review_flow_from_the_cli() {
    let env = Env::new();
    let (a, b) = setup(&env);
    assert!(ready(&env, &b, "add-feature"));

    // nothing yet
    let v = env.ok(&b, &["review", "add-feature"]);
    assert_eq!(v["comments"], json!([]));
    assert_eq!(v["changes_requested"], false);

    // a request needs words
    let (code, v) = env.spruce(&b, &["review", "add-feature", "--request-changes"]);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["error"]["kind"], "empty_comment");

    // comment, then request changes: the branch stops being ready
    env.ok(&b, &["review", "add-feature", "--comment", "Looks reasonable"]);
    assert!(ready(&env, &b, "add-feature"), "a plain comment keeps ready");
    let v = env.ok(&b, &["review", "add-feature", "--request-changes", "--comment", "Rename v1 to v2"]);
    assert_eq!(v["changes_requested"], true);
    assert!(!ready(&env, &b, "add-feature"));
    let v = env.ok(&b, &["review", "add-feature"]);
    assert_eq!(v["changes_requested"], true);
    let comments = v["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0]["verdict"], "comment");
    assert_eq!(comments[1]["verdict"], "request_changes");
    assert_eq!(comments[1]["author"], "Tester");
    assert_eq!(v["open"][0]["text"], "Rename v1 to v2");

    // the agent sees it in status, with a recommendation, and `spruce review` defaults to the current branch
    let v = env.ok(&a, &["status"]);
    assert_eq!(v["ready"], false);
    assert_eq!(v["changes_requested"][0]["text"], "Rename v1 to v2", "{v}");
    let next: Vec<String> =
        v["recommended_next_commands"].as_array().unwrap().iter().map(|c| c.as_str().unwrap().into()).collect();
    assert!(next[0].starts_with("spruce review"), "{next:?}");
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &a, &["status"]).output().unwrap();
    let human = String::from_utf8_lossy(&out.stdout);
    assert!(human.contains("changes requested") && human.contains("Rename v1 to v2"), "{human}");
    assert_eq!(env.ok(&a, &["review"])["changes_requested"], true);

    // comments survive other metadata changes; events show the review
    env.ok(&a, &["desc", "Add feature, v2"]);
    let v = env.ok(&b, &["review", "add-feature"]);
    assert_eq!(v["comments"].as_array().unwrap().len(), 2);
    assert_eq!(v["changes_requested"], true, "a description change is not a push");
    let v = env.ok(&b, &["branch", "show", "add-feature"]);
    let events: Vec<&str> = v["events"].as_array().unwrap().iter().map(|e| e["event"].as_str().unwrap()).collect();
    assert!(events.contains(&"request changes") && events.contains(&"comment"), "{events:?}");

    // the next push ends the request
    std::fs::write(a.join("feature.txt"), "v2\n").unwrap();
    env.ok(&a, &["finish"]);
    let v = env.ok(&a, &["status"]);
    assert_eq!(v["changes_requested"], json!([]));
    assert_eq!(v["ready"], true);
    assert_eq!(env.ok(&b, &["review", "add-feature"])["changes_requested"], false);

    // `spruce ready` at the same head does not: the request stands, whoever says the branch is ready
    env.ok(&b, &["review", "add-feature", "--request-changes", "--comment", "One more thing"]);
    assert_eq!(env.ok(&a, &["status"])["changes_requested"][0]["text"], "One more thing");
    let v = env.ok(&a, &["ready"]);
    assert_eq!(v["recommended_next_commands"][0], "spruce review add-feature", "{v:#}");
    let v = env.ok(&a, &["status"]);
    assert_eq!((&v["ready"], &v["changes_requested"][0]["text"]), (&json!(true), &json!("One more thing")), "{v:#}");
    let next = v["recommended_next_commands"].to_string();
    assert!(!next.contains("spruce merge"), "{next}");
    assert_eq!(env.ok(&b, &["review", "add-feature"])["changes_requested"], true);

    // an approval does
    env.ok(&b, &["review", "add-feature", "--request-changes", "--comment", "Again"]);
    let v = env.ok(&b, &["review", "add-feature", "--approve"]);
    assert_eq!(v["verdict"], "approve");
    assert_eq!(env.ok(&b, &["review", "add-feature"])["changes_requested"], false);

    // merge works once it is ready again, and keeps the review readable afterwards
    assert_eq!(env.spruce(&b, &["merge", "add-feature"]).0, 9, "the last request took ready back");
    env.ok(&a, &["ready"]);
    env.ok(&b, &["merge", "add-feature"]);
    let v = env.ok(&b, &["review", "add-feature"]);
    assert_eq!(v["status"], "merged");
    assert_eq!(v["comments"].as_array().unwrap().len(), 5);
    let (code, _) = env.spruce(&b, &["review", "add-feature", "--request-changes", "--comment", "late"]);
    assert_eq!(code, 2, "no change requests on a merged branch");
}

struct Server {
    child: std::process::Child,
    addr: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(env: &Env, dir: &Path) -> Server {
    let mut child = env
        .cmd(env!("CARGO_BIN_EXE_spruce"), dir, &["serve", "--port", "0", "--fetch-interval", "0"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stderr.take().unwrap()), &mut line).unwrap();
    let addr = line.split("http://").nth(1).unwrap().split('/').next().unwrap().to_string();
    Server { child, addr }
}

/// (status line, headers, body)
fn request(addr: &str, raw: &str) -> (String, String, String) {
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    let (head, body) = resp.split_once("\r\n\r\n").unwrap();
    let status = head.lines().next().unwrap().to_string();
    (status, head.to_string(), body.to_string())
}

fn get(srv: &Server, path: &str) -> (String, String) {
    let (status, _, body) = request(&srv.addr, &format!("GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n", srv.addr));
    (status, body)
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn post(srv: &Server, path: &str, host: &str, origin: Option<&str>, fields: &[(&str, &str)]) -> (String, String) {
    let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
    post_with(srv, path, host, &origin, fields)
}

/// `extra`: header lines, each with its line end.
fn post_with(srv: &Server, path: &str, host: &str, extra: &str, fields: &[(&str, &str)]) -> (String, String) {
    let body: String = fields.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
    let (status, head, _) = request(
        &srv.addr,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Type: application/x-www-form-urlencoded\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );
    let location = head.lines().find_map(|l| l.strip_prefix("Location: ")).map(String::from).unwrap_or_default();
    (status, location)
}

fn token_of(page: &str) -> String {
    page.split("name=\"token\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string()
}

#[test]
fn review_actions_from_the_viewer() {
    let env = Env::new();
    let (a, b) = setup(&env);
    // an agent step on the branch
    env.ok(&a, &["journal", "record", "--type", "tool", "--session", "sess-r", "--summary", "Edit feature.txt"]);
    // a second branch to close/reopen, a third that conflicts
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Doomed"]);
    std::fs::write(a.join("doomed.txt"), "x\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Doomed"]);
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Clash"]);
    std::fs::write(a.join("README.md"), "clash\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Clash"]);
    env.ok(&a, &["switch", "--detach"]);
    env.ok(&a, &["start", "Readme too"]);
    std::fs::write(a.join("README.md"), "other\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Readme too"]);
    env.ok(&a, &["merge", "readme-too"]);

    let srv = serve(&env, &a);
    let me = format!("http://{}", srv.addr);

    // the review page has the forms, the token and the sections
    let (status, page) = get(&srv, "/branch/add-feature");
    assert!(status.contains("200"), "{status}");
    for needle in ["Review · 0", "Actions", "Agent steps", "action=\"/branch/add-feature/merge\"", "Request changes"] {
        assert!(page.contains(needle), "branch page lacks {needle:?}");
    }
    assert!(page.contains("Agent steps · 1") && page.contains("href=\"/journal/sess-r/1\""), "{page}");
    assert!(page.contains("Edit feature.txt"));
    let token = token_of(&page);
    assert_eq!(token.len(), 32);

    // refused: no token, a wrong token, a foreign Origin, a foreign Host
    let path = "/branch/add-feature/review";
    let fields = [("action", "request_changes"), ("text", "Please rename")];
    let (s, _) = post(&srv, path, &srv.addr, Some(&me), &fields);
    assert!(s.contains("403"), "{s}");
    let bad = [("token", "0123"), ("action", "request_changes"), ("text", "x")];
    assert!(post(&srv, path, &srv.addr, Some(&me), &bad).0.contains("403"));
    let good = [("token", token.as_str()), ("action", "request_changes"), ("text", "Please rename & retry")];
    assert!(post(&srv, path, &srv.addr, Some("http://evil.example"), &good).0.contains("403"));
    assert!(post(&srv, path, "evil.example", None, &good).0.contains("403"));
    assert!(post(&srv, path, "evil.example", Some("http://evil.example"), &good).0.contains("403"));
    // neither Origin nor Referer; a Referer of another site, of another port, and one that Origin contradicts
    assert!(post(&srv, path, &srv.addr, None, &good).0.contains("403"));
    for referer in
        ["http://evil.example/branch/add-feature".to_string(), format!("{me}1/x"), format!("https://{}/", srv.addr)]
    {
        let extra = format!("Referer: {referer}\r\n");
        assert!(post_with(&srv, path, &srv.addr, &extra, &good).0.contains("403"), "{referer}");
        let extra = format!("Origin: http://evil.example\r\nReferer: {me}{path}\r\n");
        assert!(post_with(&srv, path, &srv.addr, &extra, &good).0.contains("403"), "Referer only stands in for Origin");
    }
    assert_eq!(env.ok(&b, &["review", "add-feature"])["comments"], json!([]), "nothing was written");
    // GET-only routes stay 404 for POST
    assert!(post(&srv, "/branch/add-feature/explode", &srv.addr, Some(&me), &good).0.contains("404"));

    // accepted: request changes → 303 back to the page, which shows the comment and the pill
    let (s, loc) = post(&srv, path, &srv.addr, Some(&me), &good);
    assert!(s.contains("303"), "{s}");
    assert!(loc.starts_with("/branch/add-feature?flash="), "{loc}");
    let (_, page) = get(&srv, &loc);
    assert!(page.contains("Please rename &amp; retry"));
    assert!(page.contains("Changes requested; the branch is no longer ready."));
    assert!(page.contains("changes requested"));
    let v = env.ok(&b, &["review", "add-feature"]);
    assert_eq!(v["changes_requested"], true);
    assert!(!ready(&env, &b, "add-feature"));
    let (_, overview) = get(&srv, "/");
    assert!(overview.contains("pill warn\">changes requested"), "overview shows the pill");
    let (_, list) = get(&srv, "/branches");
    assert!(list.contains("pill warn\">changes requested"), "branch list shows the pill");

    // a plain comment without Origin: the Referer of the page says where it comes from
    let c = [("token", token.as_str()), ("action", "comment"), ("text", "Nice+tidy")];
    let referer = format!("Referer: {me}/branch/add-feature\r\n");
    assert!(post_with(&srv, path, &srv.addr, &referer, &c).0.contains("303"));
    assert_eq!(env.ok(&b, &["review", "add-feature"])["comments"][1]["text"], "Nice+tidy");

    // merge: a conflict is reported back on the page
    let t = [("token", token.as_str())];
    let (s, loc) = post(&srv, "/branch/clash/merge", &srv.addr, Some(&me), &t);
    assert!(s.contains("303"), "{s}");
    let (_, page) = get(&srv, &loc);
    assert!(page.contains("hint flash warn") && page.contains("conflicts with main"), "{page}");
    assert!(page.contains("<code>README.md</code>"));

    // merge: refused while changes are requested, and the page says what is missing
    let (_, loc) = post(&srv, "/branch/add-feature/merge", &srv.addr, Some(&me), &t);
    let (_, page) = get(&srv, &loc);
    assert!(page.contains("hint flash warn") && page.contains("requested changes on add-feature"), "{page}");
    assert_eq!(env.ok(&b, &["review", "add-feature"])["status"], "open");

    // merge: success, after an approval and ready again
    let yes = [("token", token.as_str()), ("action", "approve"), ("text", "")];
    post(&srv, path, &srv.addr, Some(&me), &yes);
    env.ok(&b, &["switch", "add-feature"]);
    env.ok(&b, &["ready"]);
    let (_, loc) = post(&srv, "/branch/add-feature/merge", &srv.addr, Some(&me), &t);
    let (_, page) = get(&srv, &loc);
    assert!(page.contains("merged add-feature into main"), "{page}");
    assert_eq!(env.ok(&b, &["review", "add-feature"])["status"], "merged");

    // close with a reason, then reopen
    let (_, loc) =
        post(&srv, "/branch/doomed/close", &srv.addr, Some(&me), &[("token", &token), ("reason", "not needed")]);
    let (_, page) = get(&srv, &loc);
    assert!(page.contains("Closed: not needed") && page.contains("/branch/doomed/reopen"), "{page}");
    let v = env.ok(&b, &["branch", "show", "doomed"]);
    assert_eq!(v["status"], "closed");
    assert_eq!(v["closed_reason"], "not needed");
    post(&srv, "/branch/doomed/reopen", &srv.addr, Some(&me), &t);
    assert_eq!(env.ok(&b, &["branch", "show", "doomed"])["status"], "open");
}
