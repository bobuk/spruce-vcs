//! `spruce serve`: an HTML viewer of the repository, served from git on every request. The only writes are
//! the review actions on the branch page (POST forms, see `review.rs`). Who may read and act: `auth.rs`. The same pages on a
//! paired phone, with no port open to the network: `relay.rs`.

mod auth;
mod checks;
mod control;
mod diff;
mod graph;
mod highlight;
mod html;
mod marks;
mod overlap;
mod pages;
pub mod relay;
mod review;
mod search;
mod threads;
mod usage;

use spruce_vcs_core::error::{Error, GENERAL, Result};
use spruce_vcs_core::safe;
use spruce_vcs_core::usage::Pricing;
use spruce_vcs_core::{Options, Out, Repo};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub use control::{status, stop};

/// The model prices of a repository.
pub type PricingOf = fn(&Repo) -> Pricing;

/// How every request opens the repository, and the model prices for the usage pages.
struct Ctx {
    opts: Options,
    pricing: PricingOf,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

fn open(root: &Path) -> Result<Repo> {
    let opts = CTX.get().map(|c| c.opts.clone()).unwrap_or_else(Options::from_config);
    let opts = Options { cwd: None, ..opts };
    // through the relay it may be the repository of another viewer: as that one was started
    let safe = auth::scope().is_some_and(|s| s.safe);
    Repo::open(root, if safe { opts.safe() } else { opts })
}

fn pricing(repo: &Repo) -> Pricing {
    (CTX.get().expect("serve() sets the context").pricing)(repo)
}

/// Called once with the server's address (see `ServeOpts::ready`).
pub type Ready = Box<dyn FnOnce(&serde_json::Value) + Send>;

pub struct ServeOpts {
    pub port: u16,
    pub bind: String,
    pub open: bool,
    pub fetch_interval: u64,
    /// Asked for each repository that is shown: through the relay it can be another one than this server's.
    pub pricing: PricingOf,
    /// Pages only: POST requests are refused, review and merge forms are not shown, nothing is fetched.
    pub read_only: bool,
    /// Visitors from the network may read everything without a login. They never act.
    pub public_read: bool,
    /// `https://host[:port]` of the reverse proxy on this machine, the only way to log in from the network.
    pub public_url: Option<String>,
    /// Called once the server listens, with `{url, port, pid, read_only}` (the CLI prints it for `--json`).
    pub ready: Option<Ready>,
}

/// Serve the repository of `repo` until the process ends. Prints where it listens to stderr (the one
/// message a server owes its operator).
pub fn serve(repo: &Repo, o: ServeOpts) -> Result<Out> {
    let ServeOpts { port, bind, open, fetch_interval, pricing, read_only, public_read, public_url, ready } = o;
    let public_url = public_url.as_deref().map(auth::PublicUrl::parse).transpose()?;
    let _ = CTX.set(Ctx { opts: repo.opts.clone(), pricing });
    let root = repo.root.clone();
    if let Some(r) = control::running(repo).into_iter().find(|r| r.info.is_some()) {
        let (url, port) = r.info.map(|i| (i.url, i.port)).unwrap_or_default();
        if open {
            open_browser(&url);
        }
        return Ok(Out::new(
            format!("already running at {url} (pid {})", r.pid),
            serde_json::json!({ "url": url, "port": port, "pid": r.pid, "already_running": true }),
        )
        .next("spruce serve stop"));
    }
    let (listener, port) = (port..port.saturating_add(20))
        .find_map(|p| TcpListener::bind((bind.as_str(), p)).ok().map(|l| (l, p)))
        .ok_or_else(|| Error::new(GENERAL, "bind", format!("cannot listen on {bind}:{port}")))?;
    let at = listener.local_addr().unwrap_or(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port));
    let port = at.port();
    review::init()?;
    let (gate, code) = auth::Gate::new(auth::Config { public_read, read_only, public_url }, auth::Now::read())?;
    let url = format!("http://{}:{port}/", url_host(&bind, at.ip()));
    control::write_info(
        repo,
        &control::Info { pid: std::process::id(), port, url: url.clone(), started: spruce_vcs_core::util::now() },
    )?;
    // one write, and no panic when nobody reads stderr
    let mut said = format!("spruce: serving {} at {url} (Ctrl-C or `spruce serve stop` to stop)\n", root.display());
    said.push_str(&network_notes(&gate, code, !at.ip().is_loopback(), public_read));
    let _ = std::io::stderr().write_all(said.as_bytes());
    if let Some(f) = ready {
        f(&serde_json::json!({ "url": url, "port": port, "pid": std::process::id(), "read_only": read_only }));
    }
    if fetch_interval > 0 && !read_only {
        let r = root.clone();
        std::thread::spawn(move || {
            loop {
                if let Ok(repo) = crate::open(&r) {
                    let _ = repo.fetch_soft();
                }
                std::thread::sleep(Duration::from_secs(fetch_interval));
            }
        });
    }
    if open {
        open_browser(&url);
    }
    let gate = Arc::new(gate);
    let safe = repo.opts.git_env.iter().any(|(k, v)| k == safe::ENV && safe::truthy(v));
    let here = root.clone();
    let me = move || {
        let root = crate::open(&here).map_or(here, |r| relay::place(&r));
        relay::store::Viewer { root, read_only, safe }
    };
    relay::link::start(me, gate.clone());
    for stream in listener.incoming().flatten() {
        let (root, gate) = (root.clone(), gate.clone());
        std::thread::spawn(move || {
            let _ = handle(stream, &root, &gate);
        });
    }
    Ok(Out::new("", serde_json::Value::Null))
}

/// The host of the address to open: one the server answers to (see `auth.rs`), so an address rather than another name.
fn url_host(bind: &str, ip: IpAddr) -> String {
    match ip {
        _ if bind == "localhost" => bind.to_string(),
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.to_string(),
        IpAddr::V6(ip) if ip.is_unspecified() => format!("[{}]", Ipv6Addr::LOCALHOST),
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    }
}

/// What the operator of a server that the network can reach has to know; the login code is said here and nowhere else.
fn network_notes(gate: &auth::Gate, code: Option<String>, on_network: bool, public_read: bool) -> String {
    let mut s = String::new();
    if let (Some(url), Some(code)) = (gate.public_url(), code) {
        s.push_str(&format!(
            "spruce: one-time login code for {}: {code} (for {} minutes and one login; a restart gives a new one)\n",
            url.as_str(),
            auth::CODE_LIFETIME.as_secs() / 60
        ));
    } else if on_network {
        s.push_str(
            "spruce: nobody can log in from the network: that takes an HTTPS reverse proxy on this machine and \
             --public-url https://host[:port]\n",
        );
    }
    if public_read && !s.is_empty() {
        s.push_str(
            "spruce: --public-read: whoever reaches this server reads the code, the agents' prompts and the output of \
             their commands\n",
        );
    }
    s
}

pub fn open_browser(url: &str) {
    let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = Command::new(cmd).arg(url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// Most a POST body may carry (review comments).
const MAX_BODY: usize = 1 << 20;

const TEXT: &str = "text/plain; charset=utf-8";
const HTML: &str = "text/html; charset=utf-8";

struct Resp {
    status: u16,
    ctype: &'static str,
    body: Vec<u8>,
    location: Option<String>,
    cookie: Option<String>,
    retry_after: Option<u64>,
}

impl Resp {
    fn new(status: u16, ctype: &'static str, body: impl Into<Vec<u8>>) -> Resp {
        Resp { status, ctype, body: body.into(), location: None, cookie: None, retry_after: None }
    }
    fn see_other(location: impl Into<String>) -> Resp {
        Resp { location: Some(location.into()), ..Resp::new(303, TEXT, "") }
    }
}

fn handle(mut s: TcpStream, root: &Path, gate: &auth::Gate) -> std::io::Result<()> {
    let conn = auth::Conn { peer: s.peer_addr()?, local: s.local_addr()? };
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(p + 4);
        }
        if buf.len() > 65536 {
            break None;
        }
        match s.read(&mut chunk)? {
            0 if buf.is_empty() => return Ok(()),
            0 => break None,
            n => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = match head_end {
        Some(h) => auth::Head::parse(&buf[..h]),
        None => Err(auth::Refusal { status: 400, message: "bad request: incomplete or too large headers" }),
    };
    let mut whole = false;
    let resp = match &head {
        Err(r) => Resp::new(r.status, TEXT, r.message),
        Ok(head) => {
            let mut body = buf.split_off(head_end.unwrap_or(buf.len()));
            while body.len() < head.content_length.min(MAX_BODY) {
                match s.read(&mut chunk)? {
                    0 => break,
                    n => body.extend_from_slice(&chunk[..n]),
                }
            }
            whole = body.len() >= head.content_length;
            // everything below, pages and actions, goes by this one decision
            match gate.admit(&conn, head, auth::Now::read()) {
                Err(r) => Resp::new(r.status, TEXT, r.message),
                Ok(_) if !whole || head.content_length > MAX_BODY => {
                    Resp::new(413, TEXT, "request body too large or incomplete")
                }
                Ok(admitted) => {
                    auth::set_current(admitted.access);
                    answer(root, gate, &conn, head, &admitted, &body[..head.content_length])
                }
            }
        }
    };
    let reason = match resp.status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        _ => "Internal Server Error",
    };
    let mut extra = String::new();
    for (name, value) in [
        ("Location", resp.location),
        ("Set-Cookie", resp.cookie),
        ("Retry-After", resp.retry_after.map(|n| n.to_string())),
    ] {
        if let Some(v) = value {
            extra.push_str(&format!("{name}: {v}\r\n"));
        }
    }
    write!(
        s,
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{extra}\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.ctype,
        resp.body.len()
    )?;
    if !head.is_ok_and(|h| h.method == "HEAD") {
        s.write_all(&resp.body)?;
    }
    s.flush()?;
    if !whole {
        // closing with unread input resets the connection, and the answer may be lost with it
        s.shutdown(Shutdown::Write)?;
        s.set_read_timeout(Some(Duration::from_millis(500)))?;
        let mut left = 4 * MAX_BODY;
        while left > 0 {
            match s.read(&mut chunk)? {
                0 => break,
                n => left = left.saturating_sub(n),
            }
        }
    }
    Ok(())
}

/// The answer to a request `admitted` decided about.
fn answer(
    root: &Path,
    gate: &auth::Gate,
    conn: &auth::Conn,
    head: &auth::Head,
    admitted: &auth::Admitted,
    body: &[u8],
) -> Resp {
    let access = admitted.access;
    let cookies = head.get("cookie").unwrap_or("");
    html::Theme::from_cookie(cookies).set_current();
    let target = head.target.as_str();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let get = matches!(head.method.as_str(), "GET" | "HEAD");
    if get {
        // what the login page needs, and nothing of the repository
        match path {
            "/style.css" => return Resp::new(200, "text/css; charset=utf-8", html::style(html::Theme::current())),
            "/favicon.svg" | "/favicon.ico" => return Resp::new(200, "image/svg+xml", html::FAVICON),
            _ => {}
        }
    }
    if path == "/login" && access.guest() {
        return match head.method.as_str() {
            "GET" | "HEAD" => login_page(gate, access, 200, "/", None),
            "POST" if access.via == auth::Via::Proxy => login(gate, conn, access, body),
            "POST" => login_page(gate, access, 403, "/", None),
            _ => Resp::new(405, TEXT, "method not allowed"),
        };
    }
    if get && !access.read {
        let status = if access.via == auth::Via::Proxy { 401 } else { 403 };
        return login_page(gate, access, status, target, None);
    }
    if path == relay::page::AT || path.starts_with("/relay/") {
        return relay::page::local(root, access, &head.method, path, query, body);
    }
    match head.method.as_str() {
        "GET" | "HEAD" if path == "/login" => Resp::see_other("/"),
        "GET" | "HEAD" if path == "/theme" => {
            // pick a theme: remember it and go back to the page the reader was on
            let set = html::qparam(query, "set").and_then(|v| html::Theme::parse(&v));
            let set = set.unwrap_or_else(|| html::Theme::current().next());
            let cookie = match set {
                html::Theme::Auto => format!("{}=; Path=/; Max-Age=0; SameSite=Lax", html::THEME_COOKIE),
                t => format!("{}={}; Path=/; Max-Age=31536000; SameSite=Lax", html::THEME_COOKIE, t.name()),
            };
            Resp { cookie: Some(cookie), ..Resp::see_other(admitted.back(head).unwrap_or("/")) }
        }
        "GET" | "HEAD" => {
            let (status, body) = respond(root, path, query);
            Resp::new(status, HTML, body)
        }
        "POST" => {
            let r = review::post(root, path, access, body);
            Resp { location: r.location, ..Resp::new(r.status, TEXT, r.body) }
        }
        _ => Resp::new(405, TEXT, "method not allowed"),
    }
}

/// The page a guest gets instead of what it may not see: the form behind the proxy, the way to set one up elsewhere.
fn login_page(gate: &auth::Gate, access: auth::Access, status: u16, next: &str, error: Option<&str>) -> Resp {
    let page = match access.via {
        auth::Via::Proxy => pages::login(auth::local_path(next).unwrap_or("/"), error),
        _ => pages::network_setup(gate.public_url().map(|u| u.as_str())),
    };
    Resp::new(status, HTML, page)
}

/// POST `/login` through the proxy: the code for a session.
fn login(gate: &auth::Gate, conn: &auth::Conn, access: auth::Access, body: &[u8]) -> Resp {
    let f = review::form(body);
    let next = f.get("next").and_then(|n| auth::local_path(n)).filter(|n| !n.starts_with("/login")).unwrap_or("/");
    match gate.redeem(conn, f.get("code").map(|c| c.trim()).unwrap_or(""), auth::Now::read()) {
        Ok(id) => Resp { cookie: Some(auth::session_cookie(&id)), ..Resp::see_other(next) },
        Err(auth::LoginError::Refused) => {
            let why = "This code is wrong, too old or already used. Restarting the viewer prints a new one.";
            login_page(gate, access, 401, next, Some(why))
        }
        Err(auth::LoginError::Later(secs)) => {
            let why = format!("Too many failed logins. Try again in {secs} s.");
            Resp { retry_after: Some(secs), ..login_page(gate, access, 429, next, Some(&why)) }
        }
    }
}

fn respond(root: &Path, path: &str, query: &str) -> (u16, String) {
    let segs: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(html::pct_decode).collect();
    let repo = match crate::open(root) {
        Ok(r) => r,
        Err(e) => return (500, error_page("spruce", &e.message)),
    };
    match pages::route(&repo, &segs, query) {
        Ok(Some(body)) => (200, body),
        Ok(None) => (404, error_page("Not found", "Nothing lives at this address.")),
        Err(e) => (500, error_page("Something broke", &e.message)),
    }
}

fn error_page(title: &str, msg: &str) -> String {
    // a phone has pages of several repositories: this one says whose it is too
    let name = auth::scope().map_or_else(|| "spruce".into(), |s| pages::repo_name(&s.root));
    html::page(
        &name,
        "",
        title,
        &format!(
            "<div class=\"head\"><h1>{}</h1></div><section class=\"card\"><div class=\"note\">{}</div></section>",
            html::esc(title),
            html::esc(msg)
        ),
    )
}
