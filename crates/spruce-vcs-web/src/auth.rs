//! Who may do what in the viewer. One decision per request (`Gate::admit`), made from the socket and the headers before
//! the repository is opened; pages and POST handling both ask it (`current`).
//!
//! - **Local**: a direct loopback connection whose Host is a local name. Reads and acts, no login.
//! - **Proxy**: a loopback connection whose Host is the authority of `--public-url`: the HTTPS reverse proxy of this
//!   machine. A guest until it logs in with the one-time code.
//! - **Direct**: plain HTTP from the network. Always a guest: it is neither asked for a code nor believed a session.
//!
//! Headers about forwarding only ever take rights away. The code and the session live in this process's memory alone.

use spruce_vcs_core::error::{Error, GENERAL, Result, USAGE};
use std::cell::Cell;
use std::collections::VecDeque;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// How long the one-time code of a start can be used.
pub const CODE_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// How long a login lasts, however much it is used.
pub const SESSION_LIFETIME: Duration = Duration::from_secs(8 * 60 * 60);
/// Failed logins are counted over this long.
const WINDOW: Duration = Duration::from_secs(60);
const FAILURES_PER_ADDRESS: usize = 5;
const FAILURES_IN_ALL: usize = 30;
/// `__Host-`: browsers take it only with Secure and Path=/ and without Domain.
pub const SESSION_COOKIE: &str = "__Host-spruce-session";

/// `n` bytes of the system's random source as hex. No weaker source stands in for it: what cannot be random is an error.
pub fn random_hex(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| Error::new(GENERAL, "no_random", format!("cannot read /dev/urandom: {e}")))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Equal, in a time that does not tell where they differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A moment, by both clocks: the monotonic one stands still while the computer sleeps, the wall clock can be set back.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    mono: Instant,
    wall: SystemTime,
}

impl Now {
    pub fn read() -> Now {
        Now { mono: Instant::now(), wall: SystemTime::now() }
    }
    /// How long ago `earlier` was; of the two clocks the one that says more.
    fn since(self, earlier: Now) -> Duration {
        let wall = self.wall.duration_since(earlier.wall).unwrap_or_default();
        self.mono.saturating_duration_since(earlier.mono).max(wall)
    }
}

// ---------- names of servers ----------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Host {
    Ip(IpAddr),
    /// In lower case.
    Name(String),
}

/// `host[:port]`, compared by value.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Authority {
    host: Host,
    port: u16,
}

impl Authority {
    /// Strict: no user, no spaces, no empty port, no numbers that only some programs read as an address (`127.1`).
    fn parse(s: &str, default_port: u16) -> Option<Authority> {
        let (host, port) = match s.strip_prefix('[') {
            Some(rest) => {
                let (ip, port) = rest.split_once(']')?;
                (Host::Ip(IpAddr::V6(ip.parse::<Ipv6Addr>().ok()?)), port)
            }
            None => {
                let (h, port) = s.split_at(s.find(':').unwrap_or(s.len()));
                let host = match h.parse::<Ipv4Addr>() {
                    Ok(ip) => Host::Ip(IpAddr::V4(ip)),
                    Err(_) if is_name(h) => Host::Name(h.to_ascii_lowercase()),
                    Err(_) => return None,
                };
                (host, port)
            }
        };
        let port = match port.strip_prefix(':') {
            None if port.is_empty() => default_port,
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok().filter(|p| *p != 0)?,
            _ => return None,
        };
        Some(Authority { host, port })
    }
}

fn is_name(s: &str) -> bool {
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    let last = s.rsplit('.').next().unwrap_or("");
    s.len() <= 253
        && s.split('.').all(label)
        && !last.bytes().all(|b| b.is_ascii_digit())
        && !last.to_ascii_lowercase().starts_with("0x")
}

/// `scheme://host[:port]`, as `Origin` has it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Origin {
    https: bool,
    at: Authority,
}

impl Origin {
    fn parse(s: &str) -> Option<Origin> {
        let (scheme, at) = s.split_once("://")?;
        let https = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return None,
        };
        Some(Origin { https, at: Authority::parse(at, if https { 443 } else { 80 })? })
    }
    /// Of a `Referer`, with the path it names.
    fn of_url(url: &str) -> Option<(Origin, &str)> {
        let start = url.find("://")? + 3;
        let slash = start + url[start..].find('/')?;
        Some((Origin::parse(&url[..slash])?, &url[slash..]))
    }
}

/// `--public-url`: where the HTTPS reverse proxy answers.
#[derive(Clone, Debug)]
pub struct PublicUrl {
    text: String,
    origin: Origin,
}

impl PublicUrl {
    pub fn parse(s: &str) -> Result<PublicUrl> {
        let bad = |why: &str| {
            Err(Error::new(USAGE, "bad_public_url", format!("--public-url {s:?}: {why}; write https://host[:port]")))
        };
        let Some((scheme, rest)) = s.split_once("://") else { return bad("no https://") };
        if !scheme.eq_ignore_ascii_case("https") {
            return bad("only https is accepted: the login code and the session must not travel in the clear");
        }
        if rest.contains('@') {
            return bad("no user or password belongs in it");
        }
        if rest.contains(['/', '?', '#', '\\']) {
            return bad("the viewer lives at the root of its host, without a path");
        }
        let Some(origin) = Origin::parse(s) else { return bad("not a host with an optional port") };
        if matches!(origin.at.host, Host::Ip(ip) if ip.to_canonical().is_unspecified()) {
            return bad("not an address a browser can open");
        }
        Ok(PublicUrl { text: s.to_ascii_lowercase(), origin })
    }
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

// ---------- requests ----------

/// A request that is turned away before anything is looked up.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub message: &'static str,
}

fn refuse<T>(status: u16, message: &'static str) -> std::result::Result<T, Refusal> {
    Err(Refusal { status, message })
}

/// Request line and headers.
#[derive(Debug)]
pub struct Head {
    pub method: String,
    pub target: String,
    /// Names in lower case.
    headers: Vec<(String, String)>,
    pub content_length: usize,
}

impl Head {
    /// Refuses what two programs could read differently: the proxy in front must have seen the same request.
    pub fn parse(raw: &[u8]) -> std::result::Result<Head, Refusal> {
        let Ok(raw) = std::str::from_utf8(raw) else { return refuse(400, "bad request: headers are not UTF-8") };
        let mut lines = raw.strip_suffix("\r\n\r\n").unwrap_or(raw).split("\r\n");
        let line: Vec<&str> = lines.next().unwrap_or("").split(' ').collect();
        let [method, target, "HTTP/1.1" | "HTTP/1.0"] = line[..] else {
            return refuse(400, "bad request: malformed request line");
        };
        // `GET http://other/ HTTP/1.1` would name a second host
        if !target.starts_with('/') || target.contains(char::is_control) {
            return refuse(400, "bad request: the target must be a path");
        }
        let mut headers = vec![];
        for l in lines {
            let Some((k, v)) = l.split_once(':') else { return refuse(400, "bad request: malformed header") };
            let v = v.trim_matches([' ', '\t']);
            if k.is_empty()
                || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
                || v.contains(|c: char| c.is_control() && c != '\t')
            {
                return refuse(400, "bad request: malformed header");
            }
            headers.push((k.to_ascii_lowercase(), v.to_string()));
        }
        for one in ["host", "origin", "referer", "cookie", "content-length"] {
            if headers.iter().filter(|(k, _)| k == one).count() > 1 {
                return refuse(400, "bad request: a header that may come once came twice");
            }
        }
        let mut head = Head { method: method.to_string(), target: target.to_string(), headers, content_length: 0 };
        if head.get("transfer-encoding").is_some() {
            return refuse(400, "bad request: send the body with Content-Length");
        }
        if let Some(n) = head.get("content-length") {
            match n.parse() {
                Ok(len) if n.bytes().all(|b| b.is_ascii_digit()) => head.content_length = len,
                _ => return refuse(400, "bad request: malformed Content-Length"),
            }
        }
        Ok(head)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Only a proxy adds these: the client is not who holds the connection.
    fn forwarded(&self) -> bool {
        self.headers
            .iter()
            .any(|(k, _)| k == "forwarded" || k == "via" || k == "x-real-ip" || k.starts_with("x-forwarded-"))
    }

    /// The session cookie; two different ones are none.
    fn session(&self) -> Option<&str> {
        let mut found = self
            .get("cookie")?
            .split(';')
            .filter_map(|kv| kv.trim().split_once('='))
            .filter(|(k, _)| *k == SESSION_COOKIE)
            .map(|(_, v)| v);
        let one = found.next()?;
        found.next().is_none().then_some(one)
    }
}

/// The two ends of the connection a request came through.
#[derive(Clone, Copy, Debug)]
pub struct Conn {
    pub peer: SocketAddr,
    pub local: SocketAddr,
}

impl Conn {
    /// An IPv4 client of an IPv6 wildcard socket is `::ffff:a.b.c.d`.
    fn peer_ip(&self) -> IpAddr {
        self.peer.ip().to_canonical()
    }
    fn local_ip(&self) -> IpAddr {
        self.local.ip().to_canonical()
    }
    fn loopback(&self) -> bool {
        self.peer_ip().is_loopback() && self.local_ip().is_loopback()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Local,
    Proxy,
    Direct,
}

/// What a request may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Access {
    pub via: Via,
    pub logged_in: bool,
    pub read: bool,
    /// Comment, request changes, approve, merge, close, reopen, fork: forms are shown, POSTs are heard.
    pub act: bool,
}

impl Access {
    const NONE: Access = Access { via: Via::Direct, logged_in: false, read: false, act: false };

    /// A visitor from the network who has not logged in.
    pub fn guest(self) -> bool {
        self.via != Via::Local && !self.logged_in
    }
}

thread_local! {
    static CURRENT: Cell<Access> = const { Cell::new(Access::NONE) };
}

/// Each request runs on a thread of its own; until this is called there it may do nothing.
pub fn set_current(a: Access) {
    CURRENT.with(|c| c.set(a));
}

/// The decision about the request this thread answers.
pub fn current() -> Access {
    CURRENT.with(|c| c.get())
}

/// A request that was let in, with the origin its own pages have.
#[derive(Debug)]
pub struct Admitted {
    pub access: Access,
    origin: Origin,
}

impl Admitted {
    /// The path of the page the request came from, when that is a page of this server.
    pub fn back<'a>(&self, head: &'a Head) -> Option<&'a str> {
        let (from, path) = Origin::of_url(head.get("referer")?)?;
        (from == self.origin).then(|| local_path(path)).flatten()
    }
}

/// `p`, if a redirect or a link to it stays on this server.
pub fn local_path(p: &str) -> Option<&str> {
    let stays = p.starts_with('/') && !p[1..].starts_with(['/', '\\']) && !p.contains(char::is_control);
    stays.then_some(p)
}

// ---------- the gate ----------

pub struct Config {
    /// `--public-read`: guests may read.
    pub public_read: bool,
    /// `--read-only`: nobody acts.
    pub read_only: bool,
    pub public_url: Option<PublicUrl>,
}

/// Why a code was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum LoginError {
    /// Wrong, too old or used: which one is not said.
    Refused,
    /// Too many failures; try again after so many seconds.
    Later(u64),
}

/// The code of this start, the session it was exchanged for, and the failures of the last minute.
struct Login {
    code: Option<(String, Now)>,
    session: Option<(String, Now)>,
    /// Never longer than `FAILURES_IN_ALL`: past that no attempt is looked at.
    failures: VecDeque<(IpAddr, Now)>,
}

pub struct Gate {
    cfg: Config,
    login: Mutex<Login>,
}

impl Gate {
    /// The gate and, when somebody can log in at all (there is a proxy to do it through), the one-time code to print.
    pub fn new(cfg: Config, now: Now) -> Result<(Gate, Option<String>)> {
        let code = cfg.public_url.as_ref().map(|_| random_hex(16)).transpose()?;
        let login = Login { code: code.clone().map(|c| (c, now)), session: None, failures: VecDeque::new() };
        Ok((Gate { cfg, login: Mutex::new(login) }, code))
    }

    pub fn public_url(&self) -> Option<&PublicUrl> {
        self.cfg.public_url.as_ref()
    }

    /// The decision about a request. Every POST, the login too, must come from a page of this very server.
    pub fn admit(&self, conn: &Conn, head: &Head, now: Now) -> std::result::Result<Admitted, Refusal> {
        let Some(host) = head.get("host") else { return refuse(400, "bad request: no Host header") };
        let Some(host) = Authority::parse(host, 80) else { return refuse(400, "bad request: malformed Host header") };
        let (via, origin) = self.arrival(conn, head, host)?;
        let logged_in = via == Via::Proxy && head.session().is_some_and(|s| self.session_valid(s, now));
        let trusted = via == Via::Local || logged_in;
        let access =
            Access { via, logged_in, read: trusted || self.cfg.public_read, act: trusted && !self.cfg.read_only };
        if head.method == "POST" && !from_own_page(head, &origin) {
            return refuse(403, "forbidden: cross-origin request");
        }
        Ok(Admitted { access, origin })
    }

    /// Which way the request came, and the origin a page has that is reached this way.
    fn arrival(&self, conn: &Conn, head: &Head, host: Authority) -> std::result::Result<(Via, Origin), Refusal> {
        // the proxy's `Host` has the port of an https address
        if let Some(p) = &self.cfg.public_url
            && head.get("host").and_then(|h| Authority::parse(h, 443)).as_ref() == Some(&p.origin.at)
        {
            // from another machine it came over plain HTTP, whatever it calls itself
            return Ok(match conn.loopback() {
                true => (Via::Proxy, p.origin.clone()),
                false => (Via::Direct, Origin { https: false, at: host }),
            });
        }
        let ip = match &host.host {
            Host::Ip(ip) => Some(ip.to_canonical()),
            Host::Name(_) => None,
        };
        let here = host.port == conn.local.port() && ip == Some(conn.local_ip());
        if conn.loopback() {
            let local = [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)];
            let named = match &host.host {
                Host::Name(n) => n == "localhost",
                Host::Ip(_) => ip.is_some_and(|ip| local.contains(&ip)),
            };
            if !here && !(named && host.port == conn.local.port()) {
                return refuse(403, "forbidden: this server does not go by that Host");
            }
            if head.forwarded() {
                return refuse(
                    403,
                    "forbidden: this came through a proxy under a local Host. Start the viewer with --public-url, and \
                     let the proxy send the Host of that URL",
                );
            }
            return Ok((Via::Local, Origin { https: false, at: host }));
        }
        if !here {
            return refuse(403, "forbidden: this server does not go by that Host");
        }
        Ok((Via::Direct, Origin { https: false, at: host }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Login> {
        self.login.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn session_valid(&self, id: &str, now: Now) -> bool {
        self.lock().session.as_ref().is_some_and(|(s, at)| same(s, id) && now.since(*at) < SESSION_LIFETIME)
    }

    /// Exchange the code for a session; `peer` is who holds the connection. Under one lock: of two that bring the
    /// right code at the same time, one gets the session.
    pub fn redeem(&self, conn: &Conn, code: &str, now: Now) -> std::result::Result<String, LoginError> {
        let peer = conn.peer_ip();
        let mut l = self.lock();
        while l.failures.front().is_some_and(|(_, at)| now.since(*at) >= WINDOW) {
            l.failures.pop_front();
        }
        // when the oldest failure that counts leaves the window, there is room for one more
        let wait = |at: Now| LoginError::Later((WINDOW - now.since(at)).as_secs().max(1));
        if l.failures.len() >= FAILURES_IN_ALL {
            return Err(wait(l.failures[0].1));
        }
        let mine: Vec<Now> = l.failures.iter().filter(|(ip, _)| *ip == peer).map(|(_, at)| *at).collect();
        if mine.len() >= FAILURES_PER_ADDRESS {
            return Err(wait(mine[0]));
        }
        if l.code.as_ref().is_some_and(|(_, at)| now.since(*at) >= CODE_LIFETIME) {
            l.code = None;
        }
        if !l.code.as_ref().is_some_and(|(c, _)| same(c, code)) {
            l.failures.push_back((peer, now));
            return Err(LoginError::Refused);
        }
        // no random session, no login: the code stays good
        let Ok(id) = random_hex(32) else { return Err(LoginError::Later(1)) };
        l.code = None;
        l.session = Some((id.clone(), now));
        Ok(id)
    }
}

/// `Origin` names this server exactly; without one, `Referer` does. A `Referer` that says otherwise is not overlooked.
fn from_own_page(head: &Head, own: &Origin) -> bool {
    let referer = head.get("referer").map(|r| Origin::of_url(r).is_some_and(|(o, _)| o == *own));
    match head.get("origin") {
        Some(o) => Origin::parse(o).as_ref() == Some(own) && referer != Some(false),
        None => referer == Some(true),
    }
}

/// The `Set-Cookie` value of a session.
pub fn session_cookie(id: &str) -> String {
    format!("{SESSION_COOKIE}={id}; Path=/; Max-Age={}; HttpOnly; Secure; SameSite=Strict", SESSION_LIFETIME.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAN: &str = "192.168.1.5:7420";
    const PEER: &str = "192.168.1.77:50000";
    const PUBLIC: &str = "https://spruce.example.com";

    fn conn(peer: &str, local: &str) -> Conn {
        Conn { peer: peer.parse().unwrap(), local: local.parse().unwrap() }
    }
    fn loopback() -> Conn {
        conn("127.0.0.1:50000", "127.0.0.1:7420")
    }

    fn head(method: &str, headers: &[(&str, &str)]) -> Head {
        try_head(method, headers).unwrap()
    }
    fn try_head(method: &str, headers: &[(&str, &str)]) -> std::result::Result<Head, Refusal> {
        let h: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        Head::parse(format!("{method} /x HTTP/1.1\r\n{h}\r\n").as_bytes())
    }

    fn after(t: Now, secs: u64) -> Now {
        Now { mono: t.mono + Duration::from_secs(secs), wall: t.wall + Duration::from_secs(secs) }
    }

    /// A gate behind `PUBLIC`, its code and the time it started.
    fn proxied(public_read: bool, read_only: bool) -> (Gate, String, Now) {
        let t = Now::read();
        let cfg = Config { public_read, read_only, public_url: Some(PublicUrl::parse(PUBLIC).unwrap()) };
        let (g, code) = Gate::new(cfg, t).unwrap();
        (g, code.unwrap(), t)
    }
    fn plain(public_read: bool) -> Gate {
        let (g, code) = Gate::new(Config { public_read, read_only: false, public_url: None }, Now::read()).unwrap();
        assert!(code.is_none(), "nothing could take a code");
        g
    }

    fn via(g: &Gate, c: &Conn, host: &str) -> std::result::Result<Via, u16> {
        g.admit(c, &head("GET", &[("Host", host)]), Now::read()).map(|a| a.access.via).map_err(|r| r.status)
    }

    #[test]
    fn public_urls() {
        for ok in ["https://spruce.example.com", "https://a.b:8443", "HTTPS://Host", "https://[2001:db8::1]:444"] {
            assert!(PublicUrl::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "spruce.example.com",
            "http://spruce.example.com",
            "ftp://x",
            "https://",
            "https://x/",
            "https://x/path",
            "https://x?q",
            "https://x#f",
            "https://u:p@x",
            "https://x:",
            "https://x:0",
            "https://x:+1",
            "https://x:65536",
            "https://x y",
            "https://-x",
            "https://x..y",
            "https://127.1",
            "https://0x7f.0x1",
            "https://0.0.0.0",
            "https://[::]",
            "https://::1",
            "https://[::1",
            "https://ёлка.рф",
            "https://x\r\ny",
            " https://x",
        ] {
            let e = PublicUrl::parse(bad).err().unwrap_or_else(|| panic!("{bad:?} was accepted"));
            assert_eq!(e.code(), USAGE, "{bad}");
        }
    }

    #[test]
    fn requests_that_can_be_read_two_ways_are_refused() {
        let host = ("Host", "127.0.0.1:7420");
        assert!(try_head("GET", &[host]).is_ok());
        for twice in ["Host", "Origin", "Referer", "Cookie", "Content-Length"] {
            let h = [host, (twice, "1"), (twice, "1")];
            assert_eq!(try_head("POST", &h).unwrap_err().status, 400, "{twice}");
        }
        for bad in [("Host ", "x"), ("Transfer-Encoding", "chunked"), ("Content-Length", "+1"), ("X", "a\rb")] {
            assert_eq!(try_head("POST", &[bad]).unwrap_err().status, 400, "{bad:?}");
        }
        for line in ["GET http://evil/ HTTP/1.1", "GET /", "GET  / HTTP/1.1", "GET x HTTP/1.1", ""] {
            assert!(Head::parse(format!("{line}\r\nHost: a\r\n\r\n").as_bytes()).is_err(), "{line:?}");
        }
        assert!(Head::parse(b"GET / HTTP/1.1\r\nHost: a\r\n b\r\n\r\n").is_err(), "a folded header");
        assert_eq!(plain(false).admit(&loopback(), &head("GET", &[]), Now::read()).unwrap_err().status, 400);
        for bad in ["", "a b", "a,b", "u@127.0.0.1:7420", "127.0.0.1:", "127.0.0.1:x", "[::1", "::1"] {
            assert_eq!(via(&plain(false), &loopback(), bad), Err(400), "{bad:?}");
        }
    }

    /// Host against the socket the request really came through, for each kind of bind.
    #[test]
    fn hosts() {
        let g = plain(false);
        let v6 = conn("[::1]:50000", "[::1]:7420");
        // an IPv4 client of a `::` wildcard
        let mapped = conn("[::ffff:127.0.0.1]:50000", "[::ffff:127.0.0.1]:7420");
        for c in [loopback(), v6, mapped] {
            for ok in ["127.0.0.1:7420", "localhost:7420", "LOCALHOST:7420", "[::1]:7420"] {
                assert_eq!(via(&g, &c, ok), Ok(Via::Local), "{ok} {c:?}");
            }
            for bad in ["localhost", "localhost:7421", "x", "evil.example:7420", "192.168.1.5:7420", "0.0.0.0:7420"] {
                assert_eq!(via(&g, &c, bad), Err(403), "{bad} {c:?}");
            }
        }
        assert_eq!(via(&g, &conn("127.0.0.1:5", "127.0.0.2:7420"), "127.0.0.2:7420"), Ok(Via::Local));
        assert_eq!(via(&g, &loopback(), "127.0.0.2:7420"), Err(403), "another loopback address");
        assert_eq!(via(&g, &conn("127.0.0.1:5", "127.0.0.1:80"), "localhost"), Ok(Via::Local), "http's own port");

        // concrete addresses, and what a wildcard bind accepts on them: `local_addr` is the address that was dialled
        let lan6 = conn("[2001:db8::7]:50000", "[2001:db8::1]:7420");
        let mapped = conn("[::ffff:192.168.1.77]:50000", "[::ffff:192.168.1.5]:7420");
        for (c, host) in [(conn(PEER, LAN), LAN), (mapped, LAN), (lan6, "[2001:db8::1]:7420")] {
            assert_eq!(via(&g, &c, host), Ok(Via::Direct), "{c:?}");
            for bad in ["localhost:7420", "127.0.0.1:7420", "[::1]:7420", "192.168.1.6:7420", "rebound.example:7420"] {
                assert_eq!(via(&g, &c, bad), Err(403), "{bad} {c:?}");
            }
        }
        // this machine through its network address is the network
        assert_eq!(via(&g, &conn(LAN, LAN), LAN), Ok(Via::Direct));
        // one end on loopback is not enough
        assert_eq!(via(&g, &conn("127.0.0.1:5", LAN), LAN), Ok(Via::Direct));
        assert_eq!(via(&g, &conn(PEER, "127.0.0.1:7420"), "127.0.0.1:7420"), Ok(Via::Direct));
    }

    #[test]
    fn rights() {
        let get = |g: &Gate, c: &Conn, h: &str| g.admit(c, &head("GET", &[("Host", h)]), Now::read()).unwrap().access;
        let a = get(&plain(false), &loopback(), "localhost:7420");
        assert!(a.read && a.act && !a.guest());
        for public_read in [false, true] {
            let a = get(&plain(public_read), &conn(PEER, LAN), LAN);
            assert!(a.read == public_read && !a.act && a.guest());
            let (g, code, t) = proxied(public_read, false);
            let a = get(&g, &loopback(), "spruce.example.com");
            assert!(a.via == Via::Proxy && a.read == public_read && !a.act && a.guest(), "network, over loopback too");
            let id = g.redeem(&loopback(), &code, t).unwrap();
            let c = format!("a=b; {SESSION_COOKIE}={id}");
            let a = g.admit(&loopback(), &head("GET", &[("Host", "spruce.example.com"), ("Cookie", &c)]), t).unwrap();
            assert!(a.access.read && a.access.act && a.access.logged_in);
        }
        let (g, code, t) = proxied(false, true);
        let a = get(&g, &loopback(), "127.0.0.1:7420");
        assert!(a.read && !a.act, "--read-only holds for local use");
        let c = format!("{SESSION_COOKIE}={}", g.redeem(&loopback(), &code, t).unwrap());
        let a = g.admit(&loopback(), &head("GET", &[("Host", "spruce.example.com"), ("Cookie", &c)]), t).unwrap();
        assert!(a.access.read && !a.access.act, "and after a login");
        assert_eq!(current(), Access::NONE, "a thread nobody decided for may do nothing");
    }

    #[test]
    fn plain_http_from_the_network_is_never_logged_in() {
        let (g, code, t) = proxied(false, false);
        let c = format!("{SESSION_COOKIE}={}", g.redeem(&loopback(), &code, t).unwrap());
        // also under the name of the proxy: `http://spruce.example.com:7420` reaches the port itself
        for host in [LAN, "spruce.example.com", "spruce.example.com:443"] {
            let a = g.admit(&conn(PEER, LAN), &head("GET", &[("Host", host), ("Cookie", &c)]), t).unwrap().access;
            assert!(a.via == Via::Direct && !a.logged_in && !a.read && !a.act, "{host}");
        }
        assert_eq!(via(&g, &loopback(), "spruce.example.com:80"), Err(403), "another port is another server");
        assert_eq!(via(&g, &loopback(), "spruce.example.com:7420"), Err(403));
    }

    #[test]
    fn forwarding_headers_only_take_rights_away() {
        let (g, _, t) = proxied(false, false);
        for (k, v) in [
            ("Forwarded", "for=127.0.0.1;host=localhost:7420;proto=https"),
            ("X-Forwarded-For", "127.0.0.1"),
            ("X-Forwarded-Host", "localhost:7420"),
            ("X-Forwarded-Proto", "https"),
            ("X-Real-IP", "127.0.0.1"),
        ] {
            let a = g.admit(&conn(PEER, LAN), &head("GET", &[("Host", LAN), (k, v)]), t).unwrap().access;
            assert!(a.via == Via::Direct && !a.read, "{k}");
            let a = g.admit(&loopback(), &head("GET", &[("Host", "spruce.example.com"), (k, v)]), t).unwrap().access;
            assert!(a.via == Via::Proxy && !a.read, "{k}");
            // a proxy that sends its own idea of Host does not make its visitors local
            let r = g.admit(&loopback(), &head("GET", &[("Host", "127.0.0.1:7420"), (k, v)]), t);
            assert_eq!(r.unwrap_err().status, 403, "{k}");
        }
    }

    #[test]
    fn origins_of_posts() {
        let (g, _, _) = proxied(false, false);
        let post = |c: &Conn, host: &str, extra: &[(&str, &str)]| {
            let mut h = vec![("Host", host)];
            h.extend_from_slice(extra);
            g.admit(c, &head("POST", &h), Now::read()).is_ok()
        };
        let lan6 = conn("[2001:db8::7]:50000", "[2001:db8::1]:7420");
        let mapped = conn("[::ffff:192.168.1.77]:50000", "[::ffff:192.168.1.5]:7420");
        // connection, Host, its origin, the same server with another scheme, the same name on another port
        for (c, host, own, scheme, port) in [
            (loopback(), "127.0.0.1:7420", "http://127.0.0.1:7420", "https://127.0.0.1:7420", "http://127.0.0.1"),
            (loopback(), "localhost:7420", "http://localhost:7420", "https://localhost:7420", "http://localhost:1"),
            (loopback(), "[::1]:7420", "http://[::1]:7420", "https://[::1]:7420", "http://[::1]"),
            (loopback(), "spruce.example.com", PUBLIC, "http://spruce.example.com", "https://spruce.example.com:444"),
            (conn(PEER, LAN), LAN, "http://192.168.1.5:7420", "https://192.168.1.5:7420", "http://192.168.1.5"),
            (mapped, LAN, "http://192.168.1.5:7420", "https://192.168.1.5:7420", "http://192.168.1.5"),
            (
                lan6,
                "[2001:db8::1]:7420",
                "http://[2001:db8::1]:7420",
                "https://[2001:db8::1]:7420",
                "http://[2001:db8::1]",
            ),
        ] {
            let page = format!("{own}/branch/x?a=b");
            assert!(post(&c, host, &[("Origin", own)]), "{own}");
            assert!(post(&c, host, &[("Referer", &page)]), "{page}");
            assert!(post(&c, host, &[("Origin", own), ("Referer", &page)]), "{own}");
            assert!(!post(&c, host, &[]), "{host}: neither");
            let longer = format!("{own}.evil.example");
            let user = format!("{}evil@{}", &own[..own.find("//").unwrap() + 2], &own[own.find("//").unwrap() + 2..]);
            for bad in [scheme, port, "http://evil.example", "null", "", &longer, &user, &format!("{own}, {own}")] {
                assert!(!post(&c, host, &[("Origin", bad)]), "{host}: Origin {bad}");
                assert!(!post(&c, host, &[("Origin", bad), ("Referer", &page)]), "{host}: Referer saves Origin {bad}");
                let r = format!("{bad}/x");
                assert!(!post(&c, host, &[("Referer", &r)]), "{host}: Referer {r}");
                assert!(!post(&c, host, &[("Origin", own), ("Referer", &r)]), "{host}: conflicting Referer {r}");
            }
            assert!(!post(&c, host, &[("Referer", own)]), "{own}: a Referer without a path");
        }
        // two names of one server are two origins
        assert!(!post(&loopback(), "localhost:7420", &[("Origin", "http://127.0.0.1:7420")]));
        assert!(post(&loopback(), "spruce.example.com:443", &[("Origin", PUBLIC)]), "https's own port, said or not");
        assert!(post(&loopback(), "SPRUCE.example.com", &[("Origin", "https://spruce.example.com:443")]));
    }

    #[test]
    fn a_code_works_once_and_ten_minutes() {
        let (g, code, t) = proxied(false, false);
        assert_eq!(code.len(), 32, "128 bits");
        assert_eq!(g.redeem(&loopback(), "", t), Err(LoginError::Refused));
        assert_eq!(g.redeem(&loopback(), &"0".repeat(32), t), Err(LoginError::Refused));
        let id = g.redeem(&loopback(), &code, after(t, 599)).unwrap();
        assert!(id.len() == 64 && id != code);
        assert_eq!(g.redeem(&loopback(), &code, after(t, 599)), Err(LoginError::Refused), "used");

        let (g, code, t) = proxied(false, false);
        assert_eq!(g.redeem(&loopback(), &code, after(t, 600)), Err(LoginError::Refused), "expired");
        assert_eq!(g.redeem(&loopback(), &code, t), Err(LoginError::Refused), "and gone for good");
        let (_, other, _) = proxied(false, false);
        assert_ne!(code, other);
    }

    #[test]
    fn one_of_many_at_once_gets_the_session() {
        let (g, code, t) = proxied(false, false);
        let start = std::sync::Barrier::new(16);
        let won: usize = std::thread::scope(|s| {
            let all: Vec<_> = (0..16)
                .map(|i| {
                    let (g, code, start) = (&g, &code, &start);
                    s.spawn(move || {
                        let c = conn(&format!("10.0.0.{i}:1"), LAN);
                        start.wait();
                        g.redeem(&c, code, t).is_ok()
                    })
                })
                .collect();
            all.into_iter().map(|h| usize::from(h.join().unwrap())).sum()
        });
        assert_eq!(won, 1);
    }

    #[test]
    fn failures_are_limited_per_address_and_in_all() {
        let (g, code, t) = proxied(false, false);
        let from = |n: usize| conn(&format!("10.0.{}.{}:1", n / 250, n % 250), LAN);
        for i in 0..5 {
            assert_eq!(g.redeem(&from(1), "no", after(t, i)), Err(LoginError::Refused));
        }
        assert_eq!(g.redeem(&from(1), &code, after(t, 5)), Err(LoginError::Later(55)), "the right code waits too");
        assert_eq!(g.redeem(&from(1), "no", after(t, 59)), Err(LoginError::Later(1)));
        // an attempt that was not looked at does not make the wait longer
        assert_eq!(g.redeem(&from(1), "no", after(t, 60)), Err(LoginError::Refused));
        assert_eq!(g.redeem(&from(1), "no", after(t, 60)), Err(LoginError::Later(1)));
        // the same client through an IPv4-mapped address is the same client
        assert!(matches!(g.redeem(&conn("[::ffff:10.0.0.1]:1", LAN), "no", after(t, 60)), Err(LoginError::Later(_))));
        assert!(g.redeem(&from(2), &code, after(t, 60)).is_ok(), "others are not held up");

        let (g, code, t) = proxied(false, false);
        for n in 0..30 {
            assert_eq!(g.redeem(&from(n), "no", t), Err(LoginError::Refused), "{n}");
        }
        for n in 30..5000 {
            assert_eq!(g.redeem(&from(n), "no", after(t, 1)), Err(LoginError::Later(59)), "{n}");
        }
        assert_eq!(g.lock().failures.len(), 30, "what is kept does not grow with the attempts");
        assert_eq!(g.redeem(&from(9000), &code, after(t, 59)), Err(LoginError::Later(1)));
        assert!(g.redeem(&from(9000), &code, after(t, 60)).is_ok(), "the minute is over");
        assert!(g.lock().failures.is_empty());
    }

    #[test]
    fn sessions_are_known_by_id_and_end_after_eight_hours() {
        let (g, code, t) = proxied(false, false);
        let ask = |g: &Gate, cookie: &str, now: Now| {
            let h = head("GET", &[("Host", "spruce.example.com"), ("Cookie", cookie)]);
            g.admit(&loopback(), &h, now).unwrap().access.logged_in
        };
        let forged = format!("{SESSION_COOKIE}={}", "0".repeat(64));
        assert!(!ask(&g, &forged, t), "before any login");
        let id = g.redeem(&loopback(), &code, t).unwrap();
        let good = format!("{SESSION_COOKIE}={id}");
        assert!(ask(&g, &good, t));
        for bad in [
            forged.clone(),
            format!("{SESSION_COOKIE}="),
            format!("{SESSION_COOKIE}={code}"),
            format!("{SESSION_COOKIE}={}", &id[..63]),
            format!("spruce-session={id}"),
            format!("{good}; {forged}"),
            format!("{forged}; {good}"),
        ] {
            assert!(!ask(&g, &bad, t), "{bad}");
        }
        // using it does not make it last longer
        assert!(ask(&g, &good, after(t, 8 * 3600 - 1)));
        assert!(!ask(&g, &good, after(t, 8 * 3600)));
        // a computer that slept: only the wall clock went on; a clock set back: only the monotonic one did
        let day = Duration::from_secs(86_400);
        assert!(!ask(&g, &good, Now { mono: t.mono, wall: t.wall + day }));
        assert!(!ask(&g, &good, Now { mono: t.mono + day, wall: t.wall - day }));
        // another start knows neither
        let (again, _, t) = proxied(false, false);
        assert!(!ask(&again, &good, t));
        assert_eq!(again.redeem(&loopback(), &code, t), Err(LoginError::Refused));

        let c = session_cookie("ID");
        assert_eq!(c, "__Host-spruce-session=ID; Path=/; Max-Age=28800; HttpOnly; Secure; SameSite=Strict");
    }

    #[test]
    fn the_way_back_stays_here() {
        let (g, _, t) = proxied(true, false);
        let back = |host: &str, referer: &str| {
            let h = head("GET", &[("Host", host), ("Referer", referer)]);
            g.admit(&loopback(), &h, t).unwrap().back(&h).map(String::from)
        };
        assert_eq!(back("127.0.0.1:7420", "http://127.0.0.1:7420/history?x=1").as_deref(), Some("/history?x=1"));
        assert_eq!(back("spruce.example.com", "https://spruce.example.com/a").as_deref(), Some("/a"));
        for r in ["http://spruce.example.com/a", "https://evil.example/a", "https://spruce.example.com//evil/a", "x"] {
            assert_eq!(back("spruce.example.com", r), None, "{r}");
        }
        assert!(local_path("/\\evil").is_none() && local_path("//evil").is_none() && local_path("evil").is_none());
    }
}
