//! `spruce serve relay`: the viewer on a phone through blindrelay. The relay is a real one on this computer, the phones are the
//! client of blindrelay in Rust, and between spruce and the relay stands an observer that counts connections.

mod common;
#[path = "common/net.rs"]
mod net;
use blindrelay::bridge::{HttpRequest, HttpResponse};
use blindrelay::device::{self, DeviceSession};
use blindrelay::keys::KeyPair;
use blindrelay::pairing::PairingCode;
use blindrelay::server::{Limits, spawn_local};
use common::*;
use net::*;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// (long only where it fails: a busy machine takes its time to start viewers)
fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < end, "it never came: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ---------- the relay ----------

/// Passes connections on to the relay, counts them, and can stop doing so.
struct Observer {
    port: u16,
    seen: Arc<AtomicUsize>,
    down: Arc<AtomicBool>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Observer {
    fn new(relay: &str) -> Observer {
        let relay = relay.strip_prefix("ws://").unwrap().to_string();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let (seen, down) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let open: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let o = Observer { port: l.local_addr().unwrap().port(), seen, down, open };
        let (seen, down, open) = (o.seen.clone(), o.down.clone(), o.open.clone());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                seen.fetch_add(1, Ordering::SeqCst);
                if down.load(Ordering::SeqCst) {
                    continue;
                }
                let s = TcpStream::connect(&relay).unwrap();
                open.lock().unwrap().extend([c.try_clone().unwrap(), s.try_clone().unwrap()]);
                for (mut from, mut to) in [(c.try_clone().unwrap(), s.try_clone().unwrap()), (s, c)] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        o
    }
    fn seen(&self) -> usize {
        self.seen.load(Ordering::SeqCst)
    }
    /// The relay is gone, or back.
    fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
        for s in self.open.lock().unwrap().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

// ---------- phones ----------

#[derive(Clone)]
struct Phone {
    rt: Arc<tokio::runtime::Runtime>,
    keys: KeyPair,
    relay: String,
    daemon: [u8; 32],
}

/// An open session.
struct Open {
    phone: Phone,
    session: DeviceSession,
}

impl Phone {
    fn pair(w: &World, code: &str, name: &str) -> Result<Phone, blindrelay::Error> {
        Phone::pair_with(w, code, name, KeyPair::generate())
    }
    fn pair_with(w: &World, code: &str, name: &str, keys: KeyPair) -> Result<Phone, blindrelay::Error> {
        let p = w.rt.block_on(device::pair("spruce1", code, &keys, name, "Test browser"))?;
        Ok(Phone { rt: w.rt.clone(), keys, relay: p.relay, daemon: p.daemon })
    }
    fn try_open(&self) -> Result<Open, blindrelay::Error> {
        let session = self.rt.block_on(device::connect(&self.relay, &self.daemon, &self.keys))?;
        Ok(Open { phone: self.clone(), session })
    }
    fn open(&self) -> Open {
        until("a session", || self.try_open().ok())
    }
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

impl Open {
    fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Result<Reply, u16> {
        let request = HttpRequest {
            method: method.into(),
            path: path.into(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: body.as_bytes().to_vec(),
        };
        let body = serde_json::to_value(request).unwrap();
        let r = self
            .phone
            .rt
            .block_on(self.session.request("POST", blindrelay::HTTP_PATH, Some(body)))
            .map_err(|_| 0u16)?;
        // not 200: the bridge itself refused
        if r.status != 200 {
            return Err(r.status);
        }
        let r: HttpResponse = serde_json::from_value(r.body).unwrap();
        let head: String = r.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
        assert!(
            head.contains("cache-control: no-store") && head.contains("content-security-policy: default-src 'none'")
        );
        Ok(Reply { status: r.status, head, body: String::from_utf8(r.body).unwrap() })
    }
    fn get(&self, path: &str) -> Reply {
        self.send("GET", path, &[("accept", "text/html")], "").unwrap_or_else(|e| panic!("GET {path}: {e}"))
    }
    fn post_with(&self, path: &str, fields: &[(&str, &str)], more: &[(&str, &str)]) -> Result<Reply, u16> {
        let body = fields.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
        let mut headers = vec![("content-type", "application/x-www-form-urlencoded")];
        headers.extend_from_slice(more);
        self.send("POST", path, &headers, &body)
    }
    fn post(&self, path: &str, fields: &[(&str, &str)]) -> Reply {
        self.post_with(path, fields, &[]).unwrap_or_else(|e| panic!("POST {path}: {e}"))
    }
    /// The address of a repository, from the list.
    fn repository(&self, name: &str) -> String {
        let page = self.get("/").body;
        links(&page)
            .into_iter()
            .find(|l| page.contains(&format!("href=\"{l}\"><div class=\"title\">{name}</div>")))
            .unwrap_or_else(|| panic!("no {name} in {page}"))
            .trim_end_matches('/')
            .to_string()
    }
}

fn links(page: &str) -> Vec<String> {
    let of = |attr: &str| -> Vec<String> {
        page.split(&format!("{attr}=\"")).skip(1).map(|s| s.split('"').next().unwrap().to_string()).collect()
    };
    [of("href"), of("action")].concat()
}

// ---------- the computer ----------

/// What each command answers, and each row in it. Fields are only ever added, here and in docs/json.md.
const FIELDS: [(&str, &str, &str); 8] = [
    ("status", "enabled connection problem service repositories devices", "id name path viewer read_only"),
    ("enable", "enabled", ""),
    ("disable", "enabled", ""),
    ("add", "added", "id name path"),
    ("remove", "removed", "id name path"),
    ("pair", "code expires permission", ""),
    ("devices", "devices", "id name kind permission paired revoked"),
    ("revoke", "revoked", "id name kind permission paired revoked"),
];

fn has_its_fields(command: &str, answer: &Value) {
    let (_, own, of_row) = FIELDS.iter().find(|f| f.0 == command).unwrap();
    let names = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(" ");
    assert_eq!(names(answer), format!("ok {own} recommended_next_commands"), "{command}");
    for v in answer.as_object().unwrap().values() {
        let rows = v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice);
        for row in rows.iter().filter(|r| r.is_object()) {
            assert_eq!(names(row), *of_row, "{command}");
        }
    }
}

struct World {
    env: Env,
    rt: Arc<tokio::runtime::Runtime>,
    observer: Observer,
}

const NAMES: [&str; 3] = ["alpha", "beta", "gamma"];

impl World {
    /// Three repositories and a relay that the personal settings name. Nothing is turned on.
    fn new() -> World {
        let env = Env::new();
        for name in NAMES {
            repository(&env, name);
        }
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let limits = Limits { connects_per_minute: 100_000, ..Limits::default() };
        let (relay, _) = rt.block_on(spawn_local(limits)).unwrap();
        let observer = Observer::new(&relay);
        let w = World { env, rt: Arc::new(rt), observer };
        w.settings(&format!("[relay]\nservice = \"ws://127.0.0.1:{}\"\n", w.observer.port));
        w
    }
    /// … turned on, `alpha` and `beta` selected, their viewers running.
    fn on() -> (World, Srv, Srv) {
        let w = World::new();
        w.relay(&["enable"]);
        w.relay(&["add", "alpha", "beta"]);
        let (a, b) = (w.serve("alpha", &[]), w.serve("beta", &[]));
        w.connected(&["alpha", "beta"]);
        (w, a, b)
    }
    fn settings(&self, text: &str) {
        std::fs::create_dir_all(self.env.root.join(".config/spruce")).unwrap();
        std::fs::write(self.env.root.join(".config/spruce/config.toml"), text).unwrap();
    }
    fn dir(&self, name: &str) -> PathBuf {
        self.env.root.join(name)
    }
    /// It is not about the folder one is in.
    fn relay(&self, args: &[&str]) -> Value {
        let v = self.env.ok(&self.env.root, &[&["serve", "relay"], args].concat());
        has_its_fields(args[0], &v);
        v
    }
    fn relay_fails(&self, args: &[&str]) -> Value {
        let (code, v) = self.env.spruce(&self.env.root, &[&["serve", "relay"], args].concat());
        assert_ne!(code, 0, "{v}");
        v["error"].clone()
    }
    fn serve(&self, name: &str, args: &[&str]) -> Srv {
        Srv::start(&self.env, &self.dir(name), args)
    }
    /// The connection is there, and so are the viewers of these repositories: each says that it runs a moment after it
    /// printed its address (or after access was turned on), and any viewer may be the one that holds the connection.
    fn connected(&self, viewers: &[&str]) {
        until("a connection and the viewers", || {
            let v = self.relay(&["status"]);
            let rows = v["repositories"].as_array().unwrap();
            let runs = |name: &&str| rows.iter().any(|r| r["name"] == *name && r["viewer"] == true);
            (v["connection"] == "connected" && viewers.iter().all(runs)).then_some(())
        });
    }
    fn code(&self, allow: &str) -> String {
        let v = self.relay(&["pair", "--allow", allow]);
        let expires = chrono::DateTime::parse_from_rfc3339(v["expires"].as_str().unwrap()).unwrap();
        let left = expires.timestamp() - chrono::Utc::now().timestamp();
        assert!(v["permission"] == allow && (1..=600).contains(&left), "{left} s left");
        v["code"].as_str().unwrap().to_string()
    }
    fn phone(&self, name: &str, allow: &str) -> Phone {
        Phone::pair(self, &self.code(allow), name).unwrap()
    }
    fn storage(&self) -> PathBuf {
        let at = if cfg!(target_os = "macos") { "Library/Application Support" } else { ".local/state" };
        self.env.root.join(at).join("spruce/relay")
    }
    /// Every ref, every recorded operation and every file of a repository's `.git/spruce`.
    fn state(&self, name: &str) -> String {
        let dir = self.dir(name);
        self.env.git(&dir, &["for-each-ref"]) + &self.env.ok(&dir, &["op", "log"])["ops"].to_string()
    }
    fn reviews(&self, name: &str) -> String {
        self.env.git(&self.dir(name), &["grep", "-h", "", "refs/spruce/branches/two"])
    }
}

/// `one` is ready to merge, `two` is open and has a check and long lines; session `sess-1` has a step.
fn repository(env: &Env, name: &str) {
    let dir = env.root.join(name);
    env.ok(&env.root, &["init", name, "--local-main"]);
    for task in ["one", "two"] {
        env.ok(&dir, &["start", "--name", task, &format!("Task {task} of {name}")]);
        std::fs::write(dir.join(format!("{task}.txt")), format!("{name} {}\n", "long ".repeat(80))).unwrap();
        if task == "one" {
            let step = format!("Step in {name}");
            env.ok(&dir, &["journal", "record", "--type", "tool", "--session", "sess-1", "--summary", &step]);
        }
        env.ok(&dir, &["finish", "--desc", &format!("Task {task} of {name}")]);
        env.ok(&dir, &["check", "record", "unit tests", "--outcome", "success"]);
        env.ok(&dir, &["switch", "--detach"]);
    }
}

/// What the QR code says that these modules draw; `true` is dark.
fn decode(modules: &[Vec<bool>]) -> String {
    const SCALE: usize = 4;
    let side = modules.len();
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(side * SCALE, side * SCALE, |x, y| {
        if modules[y / SCALE][x / SCALE] { 0 } else { 255 }
    });
    let grids = image.detect_grids();
    assert_eq!(grids.len(), 1);
    grids[0].decode().unwrap().1
}

/// The modules of the picture in the local page.
fn svg_modules(page: &str) -> Vec<Vec<bool>> {
    let svg = page.split_once("<svg class=\"qr\"").unwrap().1.split_once("</svg>").unwrap().0;
    let side: usize = svg.split_once("viewBox=\"0 0 ").unwrap().1.split(' ').next().unwrap().parse().unwrap();
    let mut m = vec![vec![false; side]; side];
    let dark = svg.split_once("fill=\"#000\" d=\"").unwrap().1.split('"').next().unwrap();
    for at in dark.split('M').skip(1) {
        let (x, rest) = at.split_once(' ').unwrap();
        m[rest.split('h').next().unwrap().parse::<usize>().unwrap()][x.parse::<usize>().unwrap()] = true;
    }
    m
}

/// … and of the blocks in the terminal.
fn text_modules(text: &str) -> Vec<Vec<bool>> {
    let mut m = vec![];
    for line in text.lines().take_while(|l| !l.is_empty()) {
        let line = line.replace("\x1b[97;40m", "").replace("\x1b[0m", "");
        m.push(line.chars().map(|c| !matches!(c, '█' | '▀')).collect::<Vec<_>>());
        m.push(line.chars().map(|c| !matches!(c, '█' | '▄')).collect::<Vec<_>>());
    }
    m.truncate(m[0].len());
    m
}

// ---------- tests ----------

#[test]
fn managed_on_the_command_line_and_seen_on_the_phone() {
    let w = World::new();
    // off, and nothing of it on the disk
    let v = w.relay(&["status"]);
    assert_eq!((v["enabled"].clone(), v["connection"].clone()), (json!(false), json!("off")), "{v}");
    assert_eq!(v["service"], format!("ws://127.0.0.1:{}", w.observer.port));
    assert_eq!((&v["problem"], &v["devices"]), (&Value::Null, &json!(0)));
    assert_eq!(w.relay_fails(&["pair"])["kind"], "relay_off");
    assert!(!w.storage().exists());

    w.relay(&["enable"]);
    let v = w.relay(&["add", "alpha", "beta"]);
    let ids: Vec<String> = v["added"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().into()).collect();
    assert_eq!(w.relay(&["add", "alpha"])["added"][0]["id"], ids[0], "it is there already");
    let v = w.relay(&["status"]);
    assert!(v["connection"] == "no_viewer" && v["problem"].as_str().unwrap().contains("spruce serve"), "{v}");
    let runs = |v: &Value| (v["repositories"][0]["viewer"].clone(), v["repositories"][0]["read_only"].clone());
    assert_eq!(runs(&v), (json!(false), Value::Null));
    let (a, _b, _c) = (w.serve("alpha", &[]), w.serve("beta", &[]), w.serve("gamma", &[]));
    w.connected(&["alpha", "beta"]);

    // the code and the picture of it are the same, and `read` is what one gets without asking
    let out =
        w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.env.root, &["--color", "always", "serve", "relay", "pair", "--qr"]);
    let text = String::from_utf8({ out }.output().unwrap().stdout).unwrap();
    let code = text.lines().find(|l| l.starts_with("spruce1:")).unwrap().to_string();
    assert_eq!(decode(&text_modules(&text)), code);
    assert!(text.contains("the device may read."), "{text}");
    // no picture where nobody looks
    let out = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.env.root, &["serve", "relay", "pair"]).output().unwrap();
    assert!(!String::from_utf8(out.stdout).unwrap().contains('█'));

    // a wrong secret, and one that was used
    let mut wrong = PairingCode::parse("spruce1", &code).unwrap();
    wrong.offer[0] ^= 1;
    assert!(Phone::pair(&w, &wrong.to_text("spruce1"), "Stranger").is_err());
    let phone = Phone::pair(&w, &code, "Reader").unwrap();
    assert!(Phone::pair(&w, &code, "Second").is_err(), "a code works once");
    // a wrong secret burns the code
    let code = w.code("act");
    let mut wrong = PairingCode::parse("spruce1", &code).unwrap();
    wrong.secret[0] ^= 1;
    assert!(Phone::pair(&w, &wrong.to_text("spruce1"), "Stranger").is_err());
    assert!(Phone::pair(&w, &code, "Late").is_err());
    let actor = w.phone("Actor", "act");
    let v = w.relay(&["devices"]);
    let rows: Vec<_> = v["devices"].as_array().unwrap().iter().map(|d| (&d["name"], &d["permission"])).collect();
    assert_eq!(rows, [(&json!("Reader"), &json!("read")), (&json!("Actor"), &json!("act"))]);
    let first = &v["devices"][0];
    assert_eq!((&first["kind"], &first["revoked"]), (&json!("Test browser"), &json!(false)));
    assert!(chrono::DateTime::parse_from_rfc3339(first["paired"].as_str().unwrap()).is_ok(), "{first}");
    let v = w.relay(&["status"]);
    assert_eq!((runs(&v), &v["devices"]), ((json!(true), json!(false)), &json!(2)));

    // the list has what was selected
    let p = phone.open();
    let list = p.get("/").body;
    assert!(list.contains(">alpha<") && list.contains(">beta<") && !list.contains("gamma"), "{list}");
    assert!(p.get("/style.css").head.contains("content-type: text/css"));
    let at = p.repository("alpha");
    assert_eq!(at, format!("/r/{}", ids[0]));
    let pages = [
        ("", "Task two of alpha"),
        ("/", "Task one of alpha"),
        ("/branches", "Task two of alpha"),
        ("/branch/one", "one.txt"),
        ("/branch/two", "unit tests"),
        ("/branch/two?view=split", "long long"),
        ("/history", "History"),
        ("/journal", "sess-1"),
        ("/session/sess-1", "Step in alpha"),
        ("/search?q=step", "sess-1"),
        ("/tree/one/one.txt", "long long"),
        ("/ops", "Operation log"),
    ];
    for (path, needle) in pages {
        let r = p.get(&format!("{at}{path}"));
        assert_eq!(r.status, 200, "{path}");
        assert!(r.body.contains(needle), "{path}: {}", r.body);
        assert!(r.body.contains("<span>alpha</span>"), "{path} names its repository");
        assert!(r.body.contains("href=\"/\">Repositories</a>"), "{path} leads back");
        assert!(!r.body.contains("beta") && !r.body.contains("/theme") && !r.body.contains("href=\"/relay"), "{path}");
        assert!(no_actions(&r.body), "{path}: read only");
        for l in links(&r.body).iter().filter(|l| l.starts_with('/') && *l != "/") {
            assert!(l.starts_with(&format!("{at}/")), "{path}: {l} leaves the repository");
        }
    }
    assert!(p.get(&format!("{at}/style.css")).head.contains("content-type: text/css"));
    let r = p.get(&format!("{at}/branch/nope"));
    assert!(r.status == 404 && r.body.contains("<span>alpha</span>") && r.body.contains("href=\"/\">Repositories</a>"));
    // the other one, by the list
    assert!(p.get(&format!("{}/branch/one", p.repository("beta"))).body.contains("Task one of beta"));

    // what belongs to the computer is not in a repository either
    for path in ["/relay", "/login", "/theme?set=dark"] {
        assert_eq!(p.get(&format!("{at}{path}")).status, 404, "{path}");
    }

    // what is not selected is not there, with every way to name it
    let gamma = w.dir("gamma").display().to_string();
    for path in [
        "/r/gamma/",
        "/r//",
        "/r/",
        &format!("/r/{gamma}"),
        "/branch/one",
        "/relay",
        "/login",
        &format!("{at}/../gamma/"),
    ] {
        let r = p.get(path);
        assert!(r.status == 404 && !r.body.contains("of gamma"), "{path}: {} {}", r.status, r.body);
    }
    assert_eq!(w.relay_fails(&["remove", "gamma"])["kind"], "unknown_repository");
    assert_eq!(w.relay(&["remove", "alpha"])["removed"][0]["id"], ids[0]);
    let r = p.get(&format!("{at}/branch/one"));
    assert!(r.status == 404 && !r.body.contains("alpha"), "an old link: {}", r.body);
    assert_ne!(w.relay(&["add", "alpha"])["added"][0]["id"], ids[0], "an old link stays dead");

    // restart: the same devices, without a new code
    drop(a);
    drop(_b);
    // (the viewer of `gamma` holds the connection now, and does not answer for the others)
    let list = until("another viewer", || phone.try_open().ok()?.send("GET", "/", &[], "").ok());
    assert_eq!(list.body.matches("viewer not running").count(), 2, "{}", list.body);
    let _a = w.serve("alpha", &[]);
    w.connected(&["alpha"]);
    let (p, q) = (phone.open(), actor.open());
    assert_eq!(p.get(&p.repository("alpha")).status, 200);
    assert!(no_actions(&p.get(&format!("{}/branch/two", p.repository("alpha"))).body));
    assert!(!no_actions(&q.get(&format!("{}/branch/two", q.repository("alpha"))).body));
}

#[test]
fn managed_on_the_local_page() {
    let w = World::new();
    let srv = w.serve("alpha", &[]);
    let me = srv.local();
    let page = me.get("/relay").body;
    assert!(page.contains("Доступ с телефона") && page.contains("data-state=\"off\""), "{page}");
    assert!(me.get("/").body.contains("href=\"/relay\""), "the page is in the menu");
    let key = token(&page);
    let post = |path: &str, fields: &[(&str, &str)]| {
        let mut f = vec![("token", key.as_str())];
        f.extend_from_slice(fields);
        me.post(path, &f)
    };
    let shown = |what: &str| until(what, || Some(me.get("/relay").body).filter(|p| p.contains(what)));
    // a form without the key of this server changes nothing
    assert_eq!(me.post("/relay/enable", &[]).status, 403);
    assert_eq!(post("/relay/nothing", &[]).status, 404);
    assert_eq!(w.relay(&["status"])["enabled"], false);

    let r = post("/relay/enable", &[]);
    assert_eq!(r.status, 303);
    assert!(me.get(r.header("Location")).body.contains("Access from a phone is on."));
    post("/relay/add", &[]);
    post("/relay/add", &[("path", w.dir("beta").to_str().unwrap())]);
    let r = post("/relay/add", &[("path", "beta")]);
    assert!(me.get(r.header("Location")).body.contains("write the whole path"), "a path from nowhere");
    shown("data-state=\"connected\"");
    let page = me.get("/relay").body;
    assert!(
        page.contains(&w.dir("alpha").display().to_string()) && page.contains(&w.dir("beta").display().to_string())
    );
    assert!(page.contains("value=\"read\" checked"), "read only unless one says else");

    let r = post("/relay/pair", &[("allow", "act")]);
    assert_eq!((r.status, r.header("Location")), (200, ""), "the code is in no address");
    let code = r.body.split("aria-label=\"Pairing code\">").nth(1).unwrap().split('<').next().unwrap();
    assert_eq!(decode(&svg_modules(&r.body)), code);
    assert!(!me.get("/relay").body.contains(code), "shown once");
    let phone = Phone::pair(&w, code, "<b>Phone").unwrap();
    let page = shown("&lt;b&gt;Phone");
    assert!(page.contains("read and act"));
    let open = phone.open();
    assert_eq!(open.get(&open.repository("alpha")).status, 200);

    let id = page.split("data-device=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    post("/relay/revoke", &[("id", &id)]);
    shown(">revoked<");
    until("the session ends", || open.session.ended().then_some(()));
    let beta = w.relay(&["status"])["repositories"][1]["id"].as_str().unwrap().to_string();
    post("/relay/remove", &[("id", &beta)]);
    assert_eq!(w.relay(&["status"])["repositories"].as_array().unwrap().len(), 1);
    post("/relay/disable", &[]);
    assert!(me.get("/relay").body.contains("data-state=\"off\""));

    // a viewer that acts for nobody does not act here either
    let read_only = w.serve("beta", &["--read-only"]);
    let page = read_only.local().get("/relay").body;
    assert!(page.contains("Доступ с телефона") && no_actions(&page));
    assert_eq!(read_only.local().post("/relay/enable", &[("token", &key)]).status, 403);
    // and from the network nobody gets here, logged in or not
    let public = w.serve("gamma", &["--public-url", PUBLIC, "--public-read"]);
    let proxy = Proxy::new(public.port);
    let (user, _) = proxy.visitor().log_in(&public.code());
    let key = token(&public.local().get("/relay").body);
    for c in [proxy.visitor(), user] {
        assert_ne!(c.get("/relay").status, 200);
        assert_ne!(c.post("/relay/enable", &[("token", &key)]).status, 303);
        assert!(!c.get("/").body.contains("href=\"/relay\""));
    }
    assert_eq!(w.relay(&["status"])["enabled"], false);
}

#[test]
fn who_may_act_and_where() {
    let (w, _a, b) = World::on();
    let (reader, actor, other) = (w.phone("Reader", "read"), w.phone("Actor", "act"), w.phone("Other", "act"));
    let (r, a, o) = (reader.open(), actor.open(), other.open());
    let (at, beta) = (a.repository("alpha"), a.repository("beta"));
    let key = |s: &Open, at: &str| token(&s.get(&format!("{at}/branch/two")).body);
    let (mine, elsewhere, theirs) = (key(&a, &at), key(&a, &beta), key(&o, &at));
    assert!(mine != elsewhere && mine != theirs && elsewhere != theirs);
    let local = token(&b.local().get("/branch/two").body);

    let before = NAMES.map(|n| w.state(n) + &w.reviews(n));
    let unchanged = |what: &str| assert!(before == NAMES.map(|n| w.state(n) + &w.reviews(n)), "{what}");
    let actions: [(&str, &[(&str, &str)]); 4] = [
        ("/branch/two/review", &[("action", "comment"), ("text", "A thought")]),
        ("/branch/one/merge", &[]),
        ("/branch/two/close", &[("reason", "no")]),
        ("/journal/sess-1/1/fork", &[("summary", "Forked")]),
    ];
    assert!(no_actions(&r.get(&format!("{at}/branch/two")).body));
    for (path, fields) in actions {
        let to = format!("{at}{path}");
        let with = |k: &'static str, v: &str| -> Vec<(String, String)> {
            let mut f = vec![(k.to_string(), v.to_string())];
            f.extend(fields.iter().map(|(k, v)| (k.to_string(), v.to_string())));
            f
        };
        let send = |s: &Open, to: &str, f: &[(String, String)], more: &[(&str, &str)]| {
            let f: Vec<(&str, &str)> = f.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            s.post_with(to, &f, more).map(|r| r.status).unwrap_or_else(|e| e)
        };
        // may only read, with the key of one who may more
        assert_eq!(send(&r, &to, &with("token", &mine), &[]), 403, "{path}");
        // no key, a wrong one, that of the server, of another device, of another repository
        for k in ["", "0123456789abcdef0123456789abcdef", &local, &theirs, &elsewhere] {
            assert_eq!(send(&a, &to, &with("token", k), &[]), 403, "{path} with {k:?}");
        }
        assert_eq!(
            send(&a, &format!("{beta}{path}"), &with("token", &mine), &[]),
            403,
            "{path} of the other repository"
        );
        // a page of somebody else: the shell never says where a form came from
        for h in [
            ("origin", "https://evil.example"),
            ("origin", "null"),
            ("referer", "https://evil.example/x"),
            ("sec-fetch-site", "cross-site"),
        ] {
            assert_eq!(send(&a, &to, &with("token", &mine), &[h]), 403, "{path} with {h:?}");
        }
        // what would name another host or client does not even get here
        for h in
            [("host", "127.0.0.1:7420"), ("cookie", "a=b"), ("x-forwarded-for", "127.0.0.1"), ("forwarded", "for=::1")]
        {
            assert_eq!(send(&a, &to, &with("token", &mine), &[h]), 400, "{path} with {h:?}");
        }
    }
    unchanged("after refused writes");

    let done = a.post(
        &format!("{at}/branch/two/review"),
        &[("token", &mine), ("action", "comment"), ("text", "From the sofa")],
    );
    let to = done.header("location").to_string();
    assert_eq!(done.status, 303);
    assert!(to.starts_with(&format!("{at}/branch/two")), "{to}");
    let page = a.get(to.split('#').next().unwrap()).body;
    assert!(page.contains("From the sofa"), "{page}");
    assert!(w.reviews("alpha").contains("From the sofa") && !w.reviews("beta").contains("From the sofa"));
    // the key of a form opens nothing that is managed at the computer
    for path in ["/relay/enable", "/relay/pair", "/relay/disable", "/login"] {
        assert_eq!(a.post(&format!("{at}{path}"), &[("token", &mine), ("allow", "act")]).status, 404, "{path}");
    }
    // merging works as it does at the computer
    let done = a.post(&format!("{at}/branch/one/merge"), &[("token", &mine)]);
    assert!(done.status == 303 && done.header("location").starts_with(&at), "{}", done.head);
    assert!(a.get(&format!("{at}/history")).body.contains("Task one of alpha"));
    assert!(w.env.git(&w.dir("alpha"), &["log", "--format=%s", "main"]).contains("Task one of alpha"));

    // --read-only stands above what the device may
    drop(b);
    let _b = w.serve("beta", &["--read-only"]);
    let a = until("beta again", || {
        let a = actor.try_open().ok()?;
        (a.get(&format!("{beta}/branch/two")).status == 200).then_some(a)
    });
    assert!(no_actions(&a.get(&format!("{beta}/branch/two")).body));
    let before = w.state("beta") + &w.reviews("beta");
    assert_eq!(a.post(&format!("{beta}/branch/two/close"), &[("token", &elsewhere)]).status, 403);
    assert_eq!(before, w.state("beta") + &w.reviews("beta"));
}

#[test]
fn revoked_turned_off_and_on_again() {
    let (w, _a, _b) = World::on();
    let (lost, kept) = (w.phone("Lost", "act"), w.phone("Kept", "read"));
    let (l, k) = (lost.open(), kept.open());
    let at = l.repository("alpha");
    let id = |name: &str| {
        let v = w.relay(&["devices"]);
        let d = v["devices"].as_array().unwrap().iter().find(|d| d["name"] == name).unwrap().clone();
        d["id"].as_str().unwrap().to_string()
    };
    assert_eq!(w.relay_fails(&["revoke", "nobody"])["kind"], "unknown_device");
    let gone = w.relay(&["revoke", &id("Lost")])["revoked"].clone();
    assert_eq!((&gone["name"], &gone["revoked"]), (&json!("Lost"), &json!(true)));
    assert_eq!(w.relay(&["status"])["devices"], 1, "who is revoked is not counted");
    // at once: not even a request that is faster than the end of the session
    if let Ok(r) = l.send("GET", &at, &[], "") {
        assert!(r.status == 403 && !r.body.contains("alpha"), "{}", r.body);
    }
    until("the end of the session", || l.session.ended().then_some(()));
    assert!(lost.try_open().is_err());
    assert!(!k.session.ended());
    assert_eq!(k.get(&at).status, 200, "the other one goes on");

    // off: closed when the command returns, and the code that waited is dead
    let waiting = w.code("act");
    w.relay(&["disable"]);
    until("the end of all sessions", || k.session.ended().then_some(()));
    let seen = w.observer.seen();
    assert_eq!(w.relay(&["status"])["connection"], "off");
    assert_eq!(w.relay_fails(&["pair"])["kind"], "relay_off");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.observer.seen(), seen, "nothing goes to the relay any more");
    assert!(kept.try_open().is_err());

    w.relay(&["enable"]);
    w.connected(&["alpha", "beta"]);
    assert!(Phone::pair(&w, &waiting, "Late").is_err(), "a code from before");
    assert!(lost.try_open().is_err(), "revoked stays revoked");
    let k = kept.open();
    assert_eq!(k.get(&at).status, 200);
    assert!(no_actions(&k.get(&format!("{at}/branch/two")).body));
    // the same phone with a new code gets what this code gives
    let again = Phone::pair_with(&w, &w.code("read"), "Lost", lost.keys.clone()).unwrap().open();
    assert!(no_actions(&again.get(&format!("{at}/branch/two")).body));
    std::thread::sleep(Duration::from_millis(600));
    assert!(!again.session.ended(), "the old revocation does not end the new sessions");
}

#[test]
fn no_contact_unless_enabled_and_no_need_of_the_relay() {
    let w = World::new();
    // a repository cannot turn it on or send it elsewhere
    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    let evil = format!("[relay]\nenabled = true\nservice = \"ws://127.0.0.1:{}\"\n", trap.local_addr().unwrap().port());
    trap.set_nonblocking(true).unwrap();
    let dir = w.dir("alpha");
    std::fs::create_dir_all(dir.join(".spruce")).unwrap();
    for f in [".spruce/config.toml", ".git/spruce/config.toml", "config.toml"] {
        let old = std::fs::read_to_string(dir.join(f)).unwrap_or_default();
        std::fs::write(dir.join(f), format!("{old}\n{evil}")).unwrap();
    }
    let srv = w.serve("alpha", &[]);
    let me = srv.local();
    assert_eq!((me.get("/").status, me.get("/relay").status), (200, 200));
    w.relay(&["status"]);
    w.relay(&["devices"]);
    w.relay(&["add", "alpha"]);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(w.observer.seen(), 0, "not before it is turned on");
    let lifecycle = w.env.ok(&dir, &["serve", "status"]);

    w.relay(&["enable"]);
    w.connected(&["alpha"]);
    assert!(w.observer.seen() > 0);
    assert!(trap.accept().is_err(), "the address of the repository is not used");
    let phone = w.phone("Phone", "act");
    // the commands about the viewer say what they said before
    assert_eq!(w.env.ok(&dir, &["serve", "status"]), lifecycle);

    // the relay goes away: the viewer does not mind
    w.observer.set_down(true);
    let v = until("the state", || Some(w.relay(&["status"])).filter(|v| v["connection"] == "failed"));
    let why = v["problem"].as_str().unwrap();
    assert!(!why.is_empty() && !why.contains("127.0.0.1") && !why.contains("Os "), "{why}");
    assert!(me.get("/relay").body.contains("data-state=\"failed\""));
    let r = me.get("/branch/two");
    assert_eq!(r.status, 200);
    let r =
        me.post("/branch/two/review", &[("token", &token(&r.body)), ("action", "comment"), ("text", "At the desk")]);
    assert_eq!(r.status, 303);
    assert!(w.reviews("alpha").contains("At the desk"));
    w.observer.set_down(false);
    w.connected(&["alpha"]);
    let p = phone.open();
    assert!(p.get(&format!("{}/branch/two", p.repository("alpha"))).body.contains("At the desk"));

    // another address, or none that can be used, is a personal matter
    for (text, slug) in [
        ("", "relay_no_service"),
        ("[relay]\nservice = \"ws://relay.example.com\"\n", "relay_bad_service"),
        ("[relay]\nservice = \"https://relay.example.com/x\"\n", "relay_bad_service"),
        ("[relay]\nservice = 7\n", "relay_bad_settings"),
        ("[relay", "relay_bad_settings"),
    ] {
        w.settings(text);
        assert_eq!(w.relay_fails(&["enable"])["kind"], slug, "{text}");
    }
    until("the end", || p.session.ended().then_some(()));
    let v = w.env.ok(&dir, &["serve", "stop"]);
    assert_eq!(v["stopped"].as_array().map(Vec::len), Some(1), "{v}");
}

#[test]
fn secrets_stay_in_the_personal_folder() {
    let (w, a, b) = World::on();
    let phone = w.phone("Synthetic-Device-Name", "act");
    let code = w.code("act");
    let p = phone.open();
    let at = p.repository("alpha");
    let page = p.get(&format!("{at}/branch/two")).body;
    p.post(&format!("{at}/branch/two/review"), &[("token", &token(&page)), ("action", "comment"), ("text", "Hello")]);

    // for the owner alone
    let mode = |f: &Path| std::fs::metadata(f).unwrap().permissions().mode() & 0o777;
    let dir = w.storage();
    assert_eq!(mode(&dir), 0o700);
    for f in walk(&dir) {
        assert_eq!(mode(&f), 0o600, "{}", f.display());
    }
    let state: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("state.json")).unwrap()).unwrap();
    let id = state["devices"][0]["id"].as_str().unwrap();
    let mut secrets = vec![code.clone(), "Synthetic-Device-Name".into(), id.to_string()];
    for v in [&state["key"], &state["devices"][0]["key"], &state["devices"][0]["grant"], &state["offers"][0]["secret"]]
    {
        secrets.push(v.as_str().unwrap().to_string());
    }
    let clean = |what: &str, text: &str| {
        for s in &secrets {
            assert!(!text.contains(s.as_str()), "{what} has {s}");
        }
    };
    // not in a repository, its git data, its journals or what the viewers print
    let mut files = 0;
    for f in walk(&w.env.root) {
        if !f.starts_with(&dir) {
            files += 1;
            clean(&f.display().to_string(), &String::from_utf8_lossy(&std::fs::read(&f).unwrap()));
        }
    }
    assert!(files > 100);
    for (n, srv) in [("alpha", &a), ("beta", &b)] {
        let repo = w.dir(n);
        let objects =
            w.env.git(&repo, &["cat-file", "--batch-all-objects", "--batch-check=%(objectname) %(objecttype)"]);
        for o in objects.lines().filter(|l| !l.ends_with("tree")) {
            clean("an object", &w.env.git(&repo, &["cat-file", "-p", o.split(' ').next().unwrap()]));
        }
        clean("what the viewer said", &(srv.out() + &srv.err()));
        clean("serve status", &w.env.ok(&repo, &["serve", "status"]).to_string());
        clean("a local page", &(srv.local().get("/").body + &srv.local().get("/ops").body));
    }
    clean("status", &w.relay(&["status"]).to_string());
    let doctor = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.dir("alpha"), &["--json", "doctor"]).output().unwrap();
    clean("doctor", &(String::from_utf8_lossy(&doctor.stdout) + String::from_utf8_lossy(&doctor.stderr)));
    // the journal of an agent that made a code
    let payload = json!({ "hook_event_name": "PostToolUse", "session_id": "s-code", "cwd": w.dir("alpha"),
        "tool_name": "Bash", "tool_input": { "command": "spruce serve relay pair" }, "tool_response": { "stdout": code } });
    w.env.hook(&w.dir("alpha"), payload);
    let journal = w.env.ok(&w.dir("alpha"), &["journal", "--session", "s-code"]).to_string();
    assert!(journal.contains("serve relay pair"), "{journal}");
    clean("the journal", &journal);

    // what others can read is not used
    std::fs::set_permissions(dir.join("state.json"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(w.relay_fails(&["devices"])["kind"], "relay_unsafe_storage");
    if let Ok(r) = p.send("GET", &at, &[], "") {
        assert_eq!(r.status, 403);
    }
    // and never made inside a repository
    let mut c = w.env.cmd(env!("CARGO_BIN_EXE_spruce"), &w.env.root, &["--json", "serve", "relay", "enable"]);
    let out = c.env("XDG_STATE_HOME", w.dir("alpha").join(".git")).output().unwrap();
    assert!(String::from_utf8(out.stdout).unwrap().contains("relay_unsafe_storage"));
    assert!(!w.dir("alpha").join(".git/spruce/relay").exists());
}

/// A viewer and the commands may be in any worktree: it is one repository.
#[test]
fn a_repository_is_one_in_all_its_worktrees() {
    let w = World::new();
    let tree = w.env.root.join("alpha-tree");
    w.env.git(&w.dir("alpha"), &["worktree", "add", "--detach", tree.to_str().unwrap()]);
    w.relay(&["enable"]);
    let added = w.env.ok(&tree, &["serve", "relay", "add"])["added"][0].clone();
    assert_eq!(added["path"], w.dir("alpha").to_str().unwrap(), "{added}");
    assert_eq!(w.relay(&["add", "alpha"])["added"][0]["id"], added["id"]);
    let _srv = Srv::start(&w.env, &tree, &[]);
    w.connected(&["alpha"]);
    let phone = w.phone("Phone", "act").open();
    let one = format!("{}/branch/one", phone.repository("alpha"));
    let page = phone.get(&one).body;
    assert!(page.contains("Task one of alpha") && !no_actions(&page));

    // a second viewer of it, in another worktree: where one of them is read-only, nobody acts
    let read_only = w.serve("alpha", &["--read-only"]);
    until("read only", || no_actions(&phone.get(&one).body).then_some(()));
    assert_eq!(w.relay(&["status"])["repositories"][0]["read_only"], true);
    let before = w.state("alpha");
    assert_eq!(phone.post(&format!("{one}/merge"), &[("token", &token(&page))]).status, 403);
    assert_eq!(before, w.state("alpha"));
    drop(read_only);
    until("the forms again", || (!no_actions(&phone.get(&one).body)).then_some(()));

    w.env.ok(&tree, &["serve", "relay", "remove"]);
    assert_eq!(w.relay(&["status"])["repositories"], json!([]));
}

#[test]
fn the_docs_name_every_field() {
    let docs = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/json.md")).unwrap();
    let part = docs.split_once("\n## `spruce serve relay`\n").unwrap().1.split("\n## ").next().unwrap();
    for (command, own, of_row) in FIELDS {
        for f in [command, own, of_row].join(" ").split_whitespace() {
            assert!(part.contains(&format!("`{f}`")), "docs/json.md: nothing about {f} of {command}");
        }
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut all = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let t = e.file_type().unwrap();
        match t.is_dir() {
            true => all.extend(walk(&e.path())),
            false if t.is_file() => all.push(e.path()),
            false => {}
        }
    }
    all
}

/// CM takes spruce-vcs-core as a library: it needs nothing now that it did not need before this feature, and nothing in it
/// speaks to a network. (`Cargo.lock` alone would not say: it mixes in what the viewer turns on.)
#[test]
fn the_core_needs_nothing_new() {
    let args = [
        "tree",
        "-p",
        "spruce-vcs-core",
        "-e",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
        "--locked",
        "--offline",
    ];
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo).args(args).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let need: Vec<&str> = text.lines().filter_map(|l| l.split(' ').next()).collect();
    assert!(need.contains(&"spruce-vcs-core") && need.contains(&"serde_json"), "{need:?}");
    // of every platform, taken at the commit before the relay
    let baseline: Vec<&str> = include_str!("fixtures/core_dependencies.txt").lines().collect();
    let new: Vec<_> = need.iter().filter(|p| !baseline.contains(p)).collect();
    assert!(new.is_empty(), "spruce-vcs-core got {new:?}");
    for network in ["tokio", "blindrelay", "rustls", "tungstenite", "hyper", "http"] {
        assert!(!baseline.contains(&network), "{network}");
    }
}
