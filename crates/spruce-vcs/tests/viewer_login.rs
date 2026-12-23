//! `spruce serve` and the network: what a guest sees, the one-time login through the proxy of the README, and that the
//! code and the session stay out of everything that is written down.

mod common;
use common::*;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const README: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md");
const PUBLIC: &str = "https://spruce.example.com";
const PUBLIC_HOST: &str = "spruce.example.com";
const COOKIE: &str = "__Host-spruce-session";

// ---------- the documented setup ----------

/// The section of the README about access from the network.
fn section() -> String {
    let all = std::fs::read_to_string(README).unwrap();
    let rest = all.split_once("### The viewer from the network\n").expect("the README has the section").1;
    rest.split("\n## ").next().unwrap().to_string()
}

fn code_block(lang: &str) -> String {
    let s = section();
    s.split_once(&format!("```{lang}\n")).unwrap().1.split("```").next().unwrap().to_string()
}

/// Arguments of the documented `spruce serve …`.
fn documented_args() -> Vec<String> {
    let line = code_block("sh");
    line.trim().strip_prefix("spruce serve ").expect("a serve command").split(' ').map(String::from).collect()
}

/// `proxy_pass` and the `proxy_set_header` lines of the documented nginx configuration.
fn documented_proxy() -> (String, Vec<(String, String)>) {
    let (mut pass, mut set) = (String::new(), vec![]);
    for l in code_block("nginx").lines() {
        match l.trim().trim_end_matches(';').split_whitespace().collect::<Vec<_>>()[..] {
            ["proxy_pass", to] => pass = to.to_string(),
            ["proxy_set_header", k, v] => set.push((k.to_string(), v.to_string())),
            _ => {}
        }
    }
    (pass, set)
}

/// The reverse proxy, after TLS: it does to a request what nginx does with the documented configuration.
struct Proxy {
    port: u16,
}

impl Proxy {
    fn new(backend: u16) -> Proxy {
        Proxy::with(backend, documented_proxy().1)
    }

    fn with(backend: u16, set: Vec<(String, String)>) -> Proxy {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let set = set.clone();
                std::thread::spawn(move || pass_on(s, backend, &set));
            }
        });
        Proxy { port }
    }
}

fn pass_on(mut client: TcpStream, backend: u16, set: &[(String, String)]) {
    let mut buf = vec![];
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if client.read(&mut b).unwrap_or(0) == 0 {
            return;
        }
        buf.push(b[0]);
    }
    let head = String::from_utf8(buf).unwrap();
    let mut lines = head.trim_end().split("\r\n");
    let first = lines.next().unwrap();
    let mut headers: Vec<(String, String)> =
        lines.map(|l| l.split_once(": ").unwrap()).map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let get = |hs: &[(String, String)], k: &str| {
        hs.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.clone()).unwrap_or_default()
    };
    let origin = get(&headers, "origin");
    let length: usize = get(&headers, "content-length").parse().unwrap_or(0);
    let defaults = [("Host".to_string(), format!("127.0.0.1:{backend}")), ("Connection".into(), "close".into())];
    for (k, v) in defaults.iter().chain(set) {
        let v = match v.as_str() {
            "$http_origin" => origin.clone(),
            v => {
                assert!(!v.contains('$'), "the fixture does not know {v}");
                v.to_string()
            }
        };
        headers.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
        // nginx leaves out a header it is told to set to nothing
        if !v.is_empty() {
            headers.push((k.clone(), v));
        }
    }
    let mut body = vec![0u8; length];
    client.read_exact(&mut body).unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", backend)).unwrap();
    let headers: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    s.write_all(format!("{first}\r\n{headers}\r\n").as_bytes()).unwrap();
    s.write_all(&body).unwrap();
    let mut answer = vec![];
    let _ = s.read_to_end(&mut answer);
    let _ = client.write_all(&answer);
}

// ---------- the viewer and its clients ----------

struct Srv {
    child: std::process::Child,
    port: u16,
    stdout: PathBuf,
    stderr: PathBuf,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Srv {
    fn start(env: &Env, dir: &Path, args: &[&str]) -> Srv {
        Srv::start_with(env, dir, args, |_| {})
    }

    fn start_with(env: &Env, dir: &Path, args: &[&str], more: impl Fn(&mut Command)) -> Srv {
        let n = std::fs::read_dir(&env.root).unwrap().count();
        let (stdout, stderr) = (env.root.join(format!("out-{n}")), env.root.join(format!("err-{n}")));
        let mut a = vec!["--json", "serve", "--port", "0"];
        if !args.contains(&"--fetch-interval") {
            a.extend(["--fetch-interval", "0"]);
        }
        a.extend_from_slice(args);
        let mut c = env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, &a);
        c.stdout(File::create(&stdout).unwrap()).stderr(File::create(&stderr).unwrap());
        more(&mut c);
        let mut srv = Srv { child: c.spawn().unwrap(), port: 0, stdout, stderr };
        let end = Instant::now() + Duration::from_secs(30);
        while !srv.out().ends_with('\n') {
            assert!(Instant::now() < end && srv.child.try_wait().unwrap().is_none(), "no viewer: {}", srv.err());
            std::thread::sleep(Duration::from_millis(20));
        }
        srv.port = srv.startup()["port"].as_u64().unwrap() as u16;
        srv
    }

    fn out(&self) -> String {
        std::fs::read_to_string(&self.stdout).unwrap()
    }
    fn err(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap()
    }
    fn startup(&self) -> Value {
        serde_json::from_str(&self.out()).unwrap()
    }
    /// The one-time code, which the start says exactly once.
    fn code(&self) -> String {
        let err = self.err();
        let mut found = err.split("one-time login code for ").skip(1);
        let code = found.next().unwrap_or_else(|| panic!("no code: {err}")).split(' ').nth(1).unwrap().to_string();
        assert!(found.next().is_none() && err.matches(&code).count() == 1, "{err}");
        assert!(code.len() >= 32 && code.bytes().all(|b| b.is_ascii_hexdigit()), "128 bits: {code}");
        code
    }
    /// Somebody at this machine.
    fn local(&self) -> Client {
        let host = format!("127.0.0.1:{}", self.port);
        Client { to: host.clone(), origin: format!("http://{host}"), host, extra: String::new() }
    }
}

/// Who sends requests: where to, and what a browser there puts into them.
#[derive(Clone)]
struct Client {
    to: String,
    host: String,
    origin: String,
    extra: String,
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> &str {
        self.head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": ")).unwrap_or("")
    }
}

impl Proxy {
    /// Somebody at the public address.
    fn visitor(&self) -> Client {
        Client {
            to: format!("127.0.0.1:{}", self.port),
            host: PUBLIC_HOST.into(),
            origin: PUBLIC.into(),
            extra: String::new(),
        }
    }
}

impl Client {
    fn with(&self, header: &str) -> Client {
        Client { extra: format!("{}{header}\r\n", self.extra), ..self.clone() }
    }

    fn send(&self, method: &str, path: &str, headers: &str, body: &str) -> Reply {
        let mut s = TcpStream::connect(&self.to).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let length = if body.is_empty() { String::new() } else { format!("Content-Length: {}\r\n", body.len()) };
        write!(s, "{method} {path} HTTP/1.1\r\nHost: {}\r\n{headers}{}{length}\r\n{body}", self.host, self.extra)
            .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap_or_else(|| panic!("{method} {path}: {out:?}"));
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        // whatever it is, no cache keeps it
        assert!(head.contains("\r\nCache-Control: no-store"), "{method} {path}: {head}");
        if method == "HEAD" {
            assert_eq!(body, "", "HEAD {path}");
        }
        Reply { status, head: head.to_string(), body: body.to_string() }
    }

    fn get(&self, path: &str) -> Reply {
        self.send("GET", path, "", "")
    }

    fn post(&self, path: &str, fields: &[(&str, &str)]) -> Reply {
        let enc = |s: &str| -> String {
            s.bytes()
                .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
                .collect()
        };
        let body = fields.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
        self.send("POST", path, &format!("Origin: {}\r\n", self.origin), &body)
    }

    /// Log in with `code`; this client with its session, and the session.
    fn log_in(&self, code: &str) -> (Client, String) {
        let r = self.post("/login", &[("code", code), ("next", "/history")]);
        assert_eq!((r.status, r.header("Location")), (303, "/history"), "{}", r.head);
        let set = r.header("Set-Cookie");
        let id = set.strip_prefix(&format!("{COOKIE}=")).unwrap().split(';').next().unwrap().to_string();
        assert_eq!(id.len(), 64);
        // host-only: no Domain
        assert_eq!(set, format!("{COOKIE}={id}; Path=/; Max-Age=28800; HttpOnly; Secure; SameSite=Strict"));
        (self.with(&format!("Cookie: spruce-theme=dark; {COOKIE}={id}")), id)
    }
}

fn token(page: &str) -> String {
    page.split("name=\"token\" value=\"").nth(1).expect("a form").split('"').next().unwrap().to_string()
}

/// Not a form, not a key.
fn no_actions(page: &str) -> bool {
    !page.contains("method=\"post\"") && !page.contains("name=\"token\"")
}

// ---------- the repository ----------

/// `one` is ready to merge, `two` is open; session `sess-1` has a step with a snapshot.
fn repository(env: &Env) -> PathBuf {
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    for name in ["one", "two"] {
        env.ok(&dir, &["start", "--name", name, &format!("Task {name}")]);
        std::fs::write(dir.join(format!("{name}.txt")), "x\n").unwrap();
        if name == "one" {
            let record = ["journal", "record", "--type", "tool", "--session", "sess-1", "--summary", "Private step"];
            env.ok(&dir, &record);
        }
        env.ok(&dir, &["finish", "--desc", &format!("Task {name}")]);
        env.ok(&dir, &["switch", "--detach"]);
    }
    dir
}

type Action = (&'static str, &'static [(&'static str, &'static str)]);
/// Everything a form of the viewer can do, in an order in which all of it works.
const ACTIONS: [Action; 7] = [
    ("/branch/two/review", &[("action", "comment"), ("text", "A thought")]),
    ("/branch/two/review", &[("action", "request_changes"), ("text", "Rename it")]),
    ("/branch/two/review", &[("action", "approve"), ("text", "")]),
    ("/branch/one/merge", &[]),
    ("/branch/two/close", &[("reason", "not now")]),
    ("/branch/two/reopen", &[]),
    ("/journal/sess-1/1/fork", &[("summary", "Forked here")]),
];

fn act(c: &Client, (path, fields): Action, key: &str) -> Reply {
    let mut f = vec![("token", key)];
    f.extend_from_slice(fields);
    c.post(path, &f)
}

/// Every ref and every recorded operation.
fn state(env: &Env, dir: &Path) -> String {
    env.git(dir, &["for-each-ref"]) + &env.ok(dir, &["op", "log"])["ops"].to_string()
}

/// Pages of every kind, with what the repository's own page shows there.
const PAGES: [(&str, &str); 9] = [
    ("/", "Task one"),
    ("/branches", "Task two"),
    ("/branch/one", "one.txt"),
    ("/journal", "sess-1"),
    ("/journal/sess-1/1", "Private step"),
    ("/session/sess-1", "Private step"),
    ("/search?q=private", "sess-1"),
    ("/tree/one/one.txt", "one.txt"),
    ("/ops", "Operation log"),
];

/// An address of this machine that is not loopback.
fn network_address() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // sends nothing: it only picks the interface
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

// ---------- tests ----------

#[test]
fn private_by_default_and_everything_after_a_login() {
    let env = Env::new();
    let dir = repository(&env);
    let args = documented_args();
    let srv = Srv::start(&env, &dir, &args.iter().map(String::as_str).collect::<Vec<_>>());
    let proxy = Proxy::new(srv.port);
    let (guest, me) = (proxy.visitor(), srv.local());
    let key = token(&me.get("/branch/one").body);

    // a guest: the login form in the place of every page, whether the page exists or not
    let denied = |c: &Client| {
        for (path, needle) in PAGES.into_iter().chain([("/branch/nope", "Not found"), ("/theme?set=dark", "Location")])
        {
            let r = c.get(path);
            assert_eq!(r.status, 401, "GET {path}");
            assert!(r.body.contains("action=\"/login\"") && r.body.contains("name=\"code\""), "{path}: {}", r.body);
            // the form knows where the visitor was going, and says nothing else
            let rest = r.body.replace(path, "");
            assert!(!rest.contains(needle) && !rest.contains("app"), "GET {path} tells: {}", r.body);
            assert!(!r.body.contains("name=\"token\"") && !r.head.contains("Set-Cookie"), "{path}");
            assert_eq!(c.send("HEAD", path, "", "").status, 401, "HEAD {path}");
        }
        for path in ["/login", "/style.css", "/favicon.svg", "/favicon.ico"] {
            assert_eq!(c.get(path).status, 200, "{path}");
        }
        assert_eq!(c.send("PUT", "/", "", "").status, 405);
    };
    denied(&guest);
    let before = state(&env, &dir);
    for a in ACTIONS {
        assert_eq!(act(&guest, a, &key).status, 403, "{a:?} with somebody's key");
        assert_eq!(state(&env, &dir), before, "{a:?}");
    }
    // it is turned away before the repository is looked at: without one the answer is the same
    std::fs::rename(dir.join(".git"), env.root.join("away")).unwrap();
    denied(&guest);
    assert_eq!(act(&guest, ACTIONS[3], &key).status, 403);
    assert_eq!(me.get("/branch/one").status, 500, "who may read gets as far as the repository");
    std::fs::rename(env.root.join("away"), dir.join(".git")).unwrap();

    // the code: not across sites, not wrong, not twice
    let code = srv.code();
    let no_origin = Client { origin: "https://evil.example".into(), ..guest.clone() };
    assert_eq!(no_origin.post("/login", &[("code", &code)]).status, 403);
    assert_eq!(guest.send("POST", "/login", "", &format!("code={code}")).status, 403, "no Origin, no Referer");
    let r = guest.post("/login", &[("code", "0123"), ("next", "/branch/one")]);
    assert!(r.status == 401 && r.body.contains("already used") && !r.head.contains("Set-Cookie"), "{}", r.body);
    assert!(r.body.contains("value=\"/branch/one\""), "it still knows where to go");
    let r = guest.with(&format!("Cookie: {COOKIE}={}", "0".repeat(64))).get("/");
    assert_eq!(r.status, 401, "a forged session");
    let (user, session) = guest.log_in(&code);
    assert_eq!(guest.post("/login", &[("code", &code)]).status, 401, "used");
    denied(&guest);

    // logged in: pages, forms and all actions
    for (path, needle) in PAGES {
        let r = user.get(path);
        assert!(r.status == 200 && r.body.contains(needle), "{path} lacks {needle}");
        assert!(!r.body.contains(&session) && !r.body.contains(&code) && !r.body.contains(">Log in<"), "{path}");
        assert_eq!(user.send("HEAD", path, "", "").status, 200);
    }
    assert_eq!(user.get("/login").header("Location"), "/");
    let r = user.send("GET", "/theme?set=light", &format!("Referer: {PUBLIC}/branches?x=1\r\n"), "");
    assert_eq!((r.status, r.header("Location")), (303, "/branches?x=1"), "back to the page, through the proxy too");
    let key = token(&user.get("/branch/one").body);
    let before = state(&env, &dir);
    assert_eq!(act(&user, ACTIONS[3], "0123").status, 403, "the key is still asked for");
    let evil = Client { origin: "https://evil.example".into(), ..user.clone() };
    assert_eq!(act(&evil, ACTIONS[3], &key).status, 403, "and the origin");
    let plain = Client { origin: format!("http://{PUBLIC_HOST}"), ..user.clone() };
    assert_eq!(act(&plain, ACTIONS[3], &key).status, 403, "of the very scheme");
    assert_eq!(state(&env, &dir), before);
    for a in ACTIONS {
        let r = act(&user, a, &key);
        let to = r.header("Location");
        assert!(r.status == 303 && to.starts_with("/branch/"), "{a:?}: {}", r.head);
        assert!(!r.head.contains(&session) && !r.head.contains(&code), "{}", r.head);
        let page = user.get(to).body;
        assert!(page.contains("hint flash\""), "{a:?}: {page}");
    }
    let v = env.ok(&dir, &["review", "two"]);
    let verdicts: Vec<_> = v["comments"].as_array().unwrap().iter().map(|c| c["verdict"].as_str().unwrap()).collect();
    assert_eq!(verdicts, ["comment", "request_changes", "approve"]);
    assert_eq!(env.ok(&dir, &["branch", "show", "one"])["status"], "merged");
    assert_eq!(env.ok(&dir, &["branch", "show", "two"])["status"], "open");
    assert_eq!(env.ok(&dir, &["branch", "show", "forked-here"])["forked_from"]["step"], 1);
}

#[test]
fn public_read_shows_pages_and_nothing_to_press() {
    let env = Env::new();
    let dir = repository(&env);
    let srv = Srv::start(&env, &dir, &["--public-url", PUBLIC, "--public-read"]);
    assert!(srv.err().contains("reads the code, the agents' prompts"), "the operator is told: {}", srv.err());
    let proxy = Proxy::new(srv.port);
    let (guest, me) = (proxy.visitor(), srv.local());
    let key = token(&me.get("/branch/one").body);
    for (path, needle) in PAGES {
        let r = guest.get(path);
        assert!(r.status == 200 && r.body.contains(needle), "{path} lacks {needle}");
        assert!(no_actions(&r.body) && !r.body.contains(&key), "{path}");
        assert!(r.body.contains("href=\"/login\">Log in</a>"), "{path}");
    }
    assert!(!no_actions(&me.get("/journal/sess-1/1").body), "the page has a form for who may act");
    let before = state(&env, &dir);
    for a in ACTIONS {
        let r = act(&guest, a, &key);
        assert!(r.status == 403 && r.body.contains("log in"), "{a:?}: {}", r.body);
        assert_eq!(state(&env, &dir), before, "{a:?}");
    }
    let (user, _) = guest.log_in(&srv.code());
    assert_eq!(token(&user.get("/branch/one").body), key);
    assert_eq!(act(&user, ACTIONS[3], &key).status, 303);
    assert_eq!(env.ok(&dir, &["branch", "show", "one"])["status"], "merged");
}

#[test]
fn plain_http_from_the_network_has_no_login() {
    let Some(ip) = network_address() else {
        eprintln!("not run: this machine has only loopback (the unit tests of auth.rs have simulated addresses)");
        return;
    };
    let env = Env::new();
    let dir = repository(&env);
    let network = |srv: &Srv| {
        let host = format!("{ip}:{}", srv.port);
        Client { to: host.clone(), origin: format!("http://{host}"), host, extra: String::new() }
    };
    // without a proxy nobody could use a code, so there is none
    let srv = Srv::start(&env, &dir, &["--bind", "0.0.0.0"]);
    assert!(srv.err().contains("--public-url") && !srv.err().contains("one-time"), "{}", srv.err());
    assert_eq!(srv.startup()["url"], format!("http://127.0.0.1:{}/", srv.port));
    let c = network(&srv);
    let r = c.get("/branch/one");
    assert!(r.status == 403 && r.body.contains("spruce serve --public-url https://host[:port]"), "{}", r.body);
    assert!(srv.local().get("/branch/one").body.contains("method=\"post\""), "local use as ever");
    drop(srv);

    for public_read in [false, true] {
        let mut args = vec!["--bind", "0.0.0.0", "--public-url", PUBLIC];
        if public_read {
            args.push("--public-read");
        }
        let srv = Srv::start(&env, &dir, &args);
        let (code, key) = (srv.code(), token(&srv.local().get("/branch/one").body));
        let (_, session) = Proxy::new(srv.port).visitor().log_in(&code);
        let c = network(&srv);
        // the port itself, under its address and under the name of the proxy, with a session and with spoofed headers
        let session = format!("Cookie: {COOKIE}={session}");
        let named = Client { host: PUBLIC_HOST.into(), origin: PUBLIC.into(), ..c.clone() };
        for c in [
            c.clone(),
            c.with(&session),
            c.with("X-Forwarded-For: 127.0.0.1").with("X-Forwarded-Proto: https").with(&session),
            c.with(&format!("Forwarded: for=127.0.0.1;host={PUBLIC_HOST};proto=https")).with(&session),
            named.with(&session),
        ] {
            for (path, needle) in PAGES {
                let r = c.get(path);
                assert_eq!(r.status, if public_read { 200 } else { 403 }, "{path}");
                assert!(r.body.contains(needle) == public_read && no_actions(&r.body), "{path}: {}", r.body);
                assert_eq!(c.send("HEAD", path, "", "").status, r.status, "{path}");
            }
            let r = c.get("/login");
            assert!(no_actions(&r.body) && !r.body.contains("name=\"code\"") && r.body.contains(PUBLIC), "{}", r.body);
            let before = state(&env, &dir);
            assert_eq!(act(&c, ACTIONS[3], &key).status, 403);
            assert_eq!(state(&env, &dir), before);
        }
        for host in ["localhost", "127.0.0.1", "rebound.example"] {
            let c = Client { host: format!("{host}:{}", srv.port), ..c.clone() };
            assert_eq!(c.get("/").status, 403, "{host}");
        }
    }
    // a fresh code is not taken there either, and is not used up by the attempt
    let srv = Srv::start(&env, &dir, &["--bind", &ip.to_string(), "--public-url", PUBLIC]);
    assert_eq!(srv.startup()["url"], format!("http://{ip}:{}/", srv.port));
    let r = network(&srv).post("/login", &[("code", &srv.code())]);
    assert!(r.status == 403 && !r.head.contains("Set-Cookie"), "{}", r.head);
}

#[test]
fn a_proxy_does_not_make_its_visitors_local() {
    let env = Env::new();
    let dir = repository(&env);
    let srv = Srv::start(&env, &dir, &["--public-url", PUBLIC]);
    // nginx without a `Host` line, and a client or the proxy that adds where it came from
    let default_host = Proxy::with(srv.port, vec![]);
    for h in ["X-Forwarded-For: 203.0.113.9", "Forwarded: for=203.0.113.9", "X-Real-IP: 203.0.113.9"] {
        let r = default_host.visitor().with(h).get("/branch/one");
        assert!(r.status == 403 && !r.body.contains("Task one") && r.body.contains("--public-url"), "{h}: {}", r.body);
    }
    // with the documented one the visitor cannot choose the Host
    let proxy = Proxy::new(srv.port);
    let local_host = Client { host: format!("127.0.0.1:{}", srv.port), ..proxy.visitor() };
    assert_eq!(local_host.get("/").status, 401);
    // on the machine itself, the public name is the network, and other names are nobody
    let public_host = Client { host: PUBLIC_HOST.into(), ..srv.local() };
    assert_eq!(public_host.get("/").status, 401);
    assert_eq!(Client { host: "rebound.example".into(), ..srv.local() }.get("/").status, 403);
    let twice = srv.local().with(&format!("Host: 127.0.0.1:{}", srv.port));
    assert_eq!(twice.get("/").status, 400);
}

#[test]
fn five_failures_and_the_door_is_shut_for_a_while() {
    let env = Env::new();
    let dir = repository(&env);
    let srv = Srv::start(&env, &dir, &["--public-url", PUBLIC]);
    let guest = Proxy::new(srv.port).visitor();
    for i in 0..5 {
        assert_eq!(guest.post("/login", &[("code", "0123")]).status, 401, "{i}");
    }
    let r = guest.post("/login", &[("code", &srv.code())]);
    let wait: u64 = r.header("Retry-After").parse().unwrap();
    assert!(r.status == 429 && (1..=60).contains(&wait) && !r.head.contains("Set-Cookie"), "{}", r.head);
    assert_eq!(srv.local().get("/").status, 200, "local use goes on");
}

#[test]
fn read_only_holds_after_a_login_and_fetches_nothing() {
    let env = Env::new();
    let (a, other, remote) = (env.root.join("a"), env.root.join("other"), env.root.join("remote.git"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::write(a.join("README.md"), "hello\n").unwrap();
    env.ok(&a, &["init", "--create-remote", remote.to_str().unwrap()]);
    env.ok(&a, &["start", "--name", "one", "Task one"]);
    std::fs::write(a.join("one.txt"), "x\n").unwrap();
    env.ok(&a, &["finish", "--desc", "Task one"]);
    env.git(&env.root, &["clone", "-q", remote.to_str().unwrap(), other.to_str().unwrap()]);
    env.git(&other, &["commit", "-q", "--allow-empty", "-m", "Meanwhile"]);
    env.git(&other, &["push", "-q", "origin", "HEAD:main"]);
    let new = env.git(&other, &["rev-parse", "HEAD"]);
    let seen = || env.git(&a, &["rev-parse", "refs/remotes/origin/main"]);

    let srv = Srv::start(&env, &a, &["--read-only", "--public-url", PUBLIC, "--fetch-interval", "1"]);
    assert_eq!(srv.startup()["read_only"], true);
    let (user, _) = Proxy::new(srv.port).visitor().log_in(&srv.code());
    let started = Instant::now();
    for c in [&user, &srv.local()] {
        let r = c.get("/branch/one");
        assert!(r.status == 200 && r.body.contains("Task one") && no_actions(&r.body));
        let before = env.git(&a, &["for-each-ref"]);
        for a in &ACTIONS[..6] {
            let r = act(c, *a, "0123");
            assert!(r.status == 403 && r.body.contains("read-only"), "{a:?}: {}", r.body);
        }
        assert_eq!(env.git(&a, &["for-each-ref"]), before);
    }
    std::thread::sleep(Duration::from_millis(2500).saturating_sub(started.elapsed()));
    assert_ne!(seen(), new, "nothing is fetched");
    drop(srv);
    // the same without --read-only does fetch
    let _srv = Srv::start(&env, &a, &["--fetch-interval", "1"]);
    let end = Instant::now() + Duration::from_secs(20);
    while seen() != new {
        assert!(Instant::now() < end, "the fetch in the background");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The code and the session, looked for wherever the viewer writes; what a second start and a restart do.
#[test]
fn secrets_stay_in_memory_and_end_with_the_process() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let dir = repository(&env);
    // the opener of the system, for `--open`
    let (bin, opened) = (env.root.join("bin"), env.root.join("opened"));
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["xdg-open", "open"] {
        std::fs::write(bin.join(name), format!("#!/bin/sh\necho \"$*\" >> '{}'\n", opened.display())).unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let opened_lines = |n: usize| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let s = std::fs::read_to_string(&opened).unwrap_or_default();
            if s.lines().count() >= n || Instant::now() > end {
                return s.lines().map(String::from).collect::<Vec<_>>();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    let srv = Srv::start_with(&env, &dir, &["--public-url", PUBLIC, "--open"], |c| {
        c.env("PATH", &path);
    });
    let code = srv.code();
    let guest = Proxy::new(srv.port).visitor();
    let (user, session) = guest.log_in(&code);
    assert_eq!(act(&user, ACTIONS[0], &token(&user.get("/branch/two").body)).status, 303);

    // the startup JSON: one line, the fields it always had
    let v = srv.startup();
    assert_eq!(srv.out().lines().count(), 1);
    assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), ["ok", "url", "port", "pid", "read_only"]);
    let url = format!("http://127.0.0.1:{}/", srv.port);
    assert_eq!((&v["url"], &v["pid"], &v["read_only"]), (&json!(url), &json!(srv.child.id()), &json!(false)));
    assert_eq!(opened_lines(1), [url.as_str()]);

    // a second start: the same viewer, its rules, no new code
    let again =
        ["--json", "serve", "--open", "--bind", "0.0.0.0", "--public-read", "--public-url", "https://b.example"];
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &again).env("PATH", &path).output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((&v["already_running"], &v["pid"], &v["url"]), (&json!(true), &json!(srv.child.id()), &json!(url)));
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!said.contains("one-time"), "{said}");
    assert_eq!(opened_lines(2), [url.as_str(), &url]);
    assert_eq!(guest.get("/").status, 401, "no public read");
    assert_eq!(Client { host: "b.example".into(), ..srv.local() }.get("/").status, 403);
    assert_eq!(user.get("/").status, 200, "the login goes on");
    assert_eq!(srv.code(), code, "said once");

    // everything written down: git objects (journals, records), the operation log, state files, answers of commands
    let mut written = vec![
        env.cmd("git", &dir, &["cat-file", "--batch-all-objects", "--batch"]).output().unwrap().stdout,
        env.git(&dir, &["for-each-ref"]).into_bytes(),
        state(&env, &dir).into_bytes(),
        env.ok(&dir, &["serve", "status"]).to_string().into_bytes(),
        env.cmd(env!("CARGO_BIN_EXE_spruce"), &dir, &["serve", "status"]).output().unwrap().stdout,
        env.ok(&dir, &["journal", "list", "--session", "sess-1"]).to_string().into_bytes(),
        out.stdout,
        said.into_bytes(),
        srv.out().into_bytes(),
    ];
    let mut dirs = vec![env.root.clone()];
    let mut files = 0;
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if p != srv.stderr
                && let Ok(b) = std::fs::read(&p)
            {
                files += 1;
                written.push(b);
            }
        }
    }
    assert!(files > 20 && written[0].len() > 1000);
    for (i, w) in written.iter().enumerate() {
        for (what, secret) in [("code", &code), ("session", &session)] {
            assert!(!w.windows(secret.len()).any(|x| x == secret.as_bytes()), "the {what} is in {i}");
        }
    }
    let info: Value = serde_json::from_slice(&std::fs::read(dir.join(".git/spruce/serve.json")).unwrap()).unwrap();
    assert_eq!(info.as_object().unwrap().keys().collect::<Vec<_>>(), ["pid", "port", "url", "started"]);

    // a restart ends both
    env.ok(&dir, &["serve", "stop"]);
    drop(srv);
    let srv = Srv::start(&env, &dir, &["--public-url", PUBLIC]);
    assert_ne!(srv.code(), code);
    let proxy = Proxy::new(srv.port);
    let user = Client { to: proxy.visitor().to, ..user };
    assert_eq!(user.get("/").status, 401, "the old session");
    assert_eq!(proxy.visitor().post("/login", &[("code", &code)]).status, 401, "the old code");
    proxy.visitor().log_in(&srv.code());
}

#[test]
fn public_urls_that_are_none() {
    let env = Env::new();
    let dir = env.root.join("app");
    env.ok(&env.root, &["init", "app", "--local-main"]);
    for bad in ["http://spruce.example.com", "spruce.example.com", "https://x/path", "https://u:p@x", "https://x:0", ""]
    {
        let (code, v) = env.spruce(&dir, &["serve", "--port", "0", "--public-url", bad]);
        assert_eq!((code, &v["error"]["kind"]), (2, &json!("bad_public_url")), "{bad:?}: {v}");
    }
    assert!(!dir.join(".git/spruce/serve.json").exists());
}

#[test]
fn help_and_readme() {
    let env = Env::new();
    let out = env.cmd(env!("CARGO_BIN_EXE_spruce"), &env.root, &["serve", "--help"]).output().unwrap();
    let squeeze = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let help = squeeze(&String::from_utf8_lossy(&out.stdout));
    for needle in [
        "--public-read",
        "--public-url <https://HOST[:PORT]>",
        "Default: without a login the network sees nothing",
        "Default: none, nobody logs in from the network",
        "10 minutes",
        "8 hours",
        "prompts and the output of their commands",
    ] {
        assert!(help.contains(needle), "--help lacks {needle:?}: {help}");
    }

    let s = squeeze(&section());
    for needle in [
        "**10 minutes and for one login**",
        "the login lasts **8 hours**",
        "a restart ends the login and prints a new code",
        "After 5 failed logins from one address, or 30 from all",
        "The journal has every prompt as it was typed",
        "the output of the commands they ran",
        "The port of the viewer stays closed to the network",
        "Do not start the viewer from an agent's session",
        "never in a URL",
    ] {
        assert!(s.contains(needle), "the README lacks {needle:?}");
    }
    let all = squeeze(&std::fs::read_to_string(README).unwrap());
    assert!(all.contains("[--public-read] [--public-url URL]` |"), "the command reference has both flags");
    assert!(
        all.contains("(default: none) names the HTTPS reverse proxy") && all.contains("`--public-read` (default: off)")
    );

    // the example is what the fixture of these tests runs: one public address, a backend only this machine reaches,
    // a fixed Host, the Origin of the browser
    assert_eq!(documented_args(), ["--public-url", PUBLIC], "no --bind: loopback");
    let (pass, set) = documented_proxy();
    assert_eq!(pass, "http://127.0.0.1:7420", "loopback, and the default port");
    assert!(help.contains("[default: 7420]") && help.contains("[default: 127.0.0.1]"), "{help}");
    let set: Vec<(&str, &str)> = set.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(set, [("Host", PUBLIC_HOST), ("Origin", "$http_origin")]);
    let nginx = code_block("nginx");
    assert!(nginx.contains("listen 443 ssl;") && nginx.contains(&format!("server_name {PUBLIC_HOST};")), "{nginx}");
}
