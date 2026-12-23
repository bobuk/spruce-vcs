#![allow(dead_code)]
//! The viewer as somebody on the network has it: the reverse proxy of docs/teamwork.md, clients with an origin and a session.
//! For tests that `mod common` too: `#[path = "common/net.rs"] mod net;`.

use crate::common::*;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub const TEAMWORK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/teamwork.md");
pub const PUBLIC: &str = "https://spruce.example.com";
pub const PUBLIC_HOST: &str = "spruce.example.com";
pub const COOKIE: &str = "__Host-spruce-session";

// ---------- the documented setup ----------

/// The section of docs/teamwork.md about access from the network.
pub fn section() -> String {
    let all = std::fs::read_to_string(TEAMWORK).unwrap();
    let rest = all.split_once("### The viewer from the network\n").expect("the page has the section").1;
    rest.split("\n## ").next().unwrap().to_string()
}

pub fn code_block(lang: &str) -> String {
    let s = section();
    s.split_once(&format!("```{lang}\n")).unwrap().1.split("```").next().unwrap().to_string()
}

/// Arguments of the documented `spruce serve …`.
pub fn documented_args() -> Vec<String> {
    let line = code_block("sh");
    line.trim().strip_prefix("spruce serve ").expect("a serve command").split(' ').map(String::from).collect()
}

/// `proxy_pass` and the `proxy_set_header` lines of the documented nginx configuration.
pub fn documented_proxy() -> (String, Vec<(String, String)>) {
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
pub struct Proxy {
    pub port: u16,
}

impl Proxy {
    pub fn new(backend: u16) -> Proxy {
        Proxy::with(backend, documented_proxy().1)
    }

    pub fn with(backend: u16, set: Vec<(String, String)>) -> Proxy {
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

pub fn pass_on(mut client: TcpStream, backend: u16, set: &[(String, String)]) {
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

pub struct Srv {
    pub child: std::process::Child,
    pub port: u16,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Srv {
    pub fn start(env: &Env, dir: &Path, args: &[&str]) -> Srv {
        Srv::start_with(env, dir, args, |_| {})
    }

    pub fn start_with(env: &Env, dir: &Path, args: &[&str], more: impl Fn(&mut Command)) -> Srv {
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

    pub fn out(&self) -> String {
        std::fs::read_to_string(&self.stdout).unwrap()
    }
    pub fn err(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap()
    }
    pub fn startup(&self) -> Value {
        serde_json::from_str(&self.out()).unwrap()
    }
    /// The one-time code, which the start says exactly once.
    pub fn code(&self) -> String {
        let err = self.err();
        let mut found = err.split("one-time login code for ").skip(1);
        let code = found.next().unwrap_or_else(|| panic!("no code: {err}")).split(' ').nth(1).unwrap().to_string();
        assert!(found.next().is_none() && err.matches(&code).count() == 1, "{err}");
        assert!(code.len() >= 32 && code.bytes().all(|b| b.is_ascii_hexdigit()), "128 bits: {code}");
        code
    }
    /// Somebody at this machine.
    pub fn local(&self) -> Client {
        let host = format!("127.0.0.1:{}", self.port);
        Client { to: host.clone(), origin: format!("http://{host}"), host, extra: String::new() }
    }
}

/// Who sends requests: where to, and what a browser there puts into them.
#[derive(Clone)]
pub struct Client {
    pub to: String,
    pub host: String,
    pub origin: String,
    pub extra: String,
}

pub struct Reply {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Reply {
    pub fn header(&self, name: &str) -> &str {
        self.head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": ")).unwrap_or("")
    }
}

impl Proxy {
    /// Somebody at the public address.
    pub fn visitor(&self) -> Client {
        Client {
            to: format!("127.0.0.1:{}", self.port),
            host: PUBLIC_HOST.into(),
            origin: PUBLIC.into(),
            extra: String::new(),
        }
    }
}

impl Client {
    pub fn with(&self, header: &str) -> Client {
        Client { extra: format!("{}{header}\r\n", self.extra), ..self.clone() }
    }

    pub fn send(&self, method: &str, path: &str, headers: &str, body: &str) -> Reply {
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

    pub fn get(&self, path: &str) -> Reply {
        self.send("GET", path, "", "")
    }

    pub fn post(&self, path: &str, fields: &[(&str, &str)]) -> Reply {
        let enc = |s: &str| -> String {
            s.bytes()
                .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
                .collect()
        };
        let body = fields.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
        self.send("POST", path, &format!("Origin: {}\r\n", self.origin), &body)
    }

    /// Log in with `code`; this client with its session, and the session.
    pub fn log_in(&self, code: &str) -> (Client, String) {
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

pub fn token(page: &str) -> String {
    page.split("name=\"token\" value=\"").nth(1).expect("a form").split('"').next().unwrap().to_string()
}

/// Not a form, not a key.
pub fn no_actions(page: &str) -> bool {
    !page.contains("method=\"post\"") && !page.contains("name=\"token\"")
}

/// An address of this machine that is not loopback.
pub fn network_address() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // sends nothing: it only picks the interface
    s.connect("192.0.2.1:9").ok()?;
    Some(s.local_addr().ok()?.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}
