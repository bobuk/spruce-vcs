//! `spruce serve`: an HTML viewer of the repository, served from git on every request. The only writes are
//! the review actions on the branch page (POST forms, see `review.rs`).

mod control;
mod graph;
mod html;
mod marks;
mod overlap;
mod pages;
mod review;
mod search;
mod usage;

use spruce_vcs_core::error::{Error, GENERAL, Result};
use spruce_vcs_core::usage::Pricing;
use spruce_vcs_core::{Options, Out, Repo};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

pub use control::{status, stop};

/// How every request opens the repository, and the model prices for the usage pages.
struct Ctx {
    opts: Options,
    pricing: Pricing,
    read_only: bool,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

fn open(root: &Path) -> Result<Repo> {
    let opts = CTX.get().map(|c| c.opts.clone()).unwrap_or_else(Options::from_config);
    Repo::open(root, Options { cwd: None, ..opts })
}

/// `serve --read-only`: pages only; no review actions, no background fetch.
pub(crate) fn read_only() -> bool {
    CTX.get().is_some_and(|c| c.read_only)
}

fn pricing() -> &'static Pricing {
    &CTX.get().expect("serve() sets the context").pricing
}

/// Called once with the server's address (see `ServeOpts::ready`).
pub type Ready = Box<dyn FnOnce(&serde_json::Value) + Send>;

pub struct ServeOpts {
    pub port: u16,
    pub bind: String,
    pub open: bool,
    pub fetch_interval: u64,
    pub pricing: Pricing,
    /// Pages only: POST requests are refused, review and merge forms are not shown, nothing is fetched.
    pub read_only: bool,
    /// Called once the server listens, with `{url, port, pid, read_only}` (the CLI prints it for `--json`).
    pub ready: Option<Ready>,
}

/// Serve the repository of `repo` until the process ends. Prints where it listens to stderr (the one
/// message a server owes its operator).
pub fn serve(repo: &Repo, o: ServeOpts) -> Result<Out> {
    let ServeOpts { port, bind, open, fetch_interval, pricing, read_only, ready } = o;
    let _ = CTX.set(Ctx { opts: repo.opts.clone(), pricing, read_only });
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
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    review::init(&bind, port);
    let host = if bind == "0.0.0.0" { "127.0.0.1" } else { bind.as_str() };
    let url = format!("http://{host}:{port}/");
    eprintln!("spruce: serving {} at {url} (Ctrl-C or `spruce serve stop` to stop)", root.display());
    control::write_info(
        repo,
        &control::Info { pid: std::process::id(), port, url: url.clone(), started: spruce_vcs_core::util::now() },
    )?;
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
    for stream in listener.incoming().flatten() {
        let root = root.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &root);
        });
    }
    Ok(Out::new("", serde_json::Value::Null))
}

pub fn open_browser(url: &str) {
    let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = Command::new(cmd).arg(url).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// Most a POST body may carry (review comments).
const MAX_BODY: usize = 1 << 20;

fn content_length(head: &str) -> usize {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0)
}

fn handle(mut s: TcpStream, root: &Path) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut head_end = None;
    loop {
        let n = s.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if head_end.is_none() {
            head_end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
        }
        match head_end {
            Some(h) if buf.len() >= h + content_length(&String::from_utf8_lossy(&buf[..h])).min(MAX_BODY) => break,
            None if buf.len() > 65536 => break,
            _ => {}
        }
    }
    let h = head_end.unwrap_or(buf.len());
    let req = String::from_utf8_lossy(&buf[..h]).into_owned();
    let mut lines = req.lines();
    let mut parts = lines.next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let header = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    html::Theme::from_cookie(header("cookie").unwrap_or("")).set_current();
    let mut location = None;
    let mut cookie = None;
    let (status, ctype, body) = if (method == "GET" || method == "HEAD")
        && (target == "/theme" || target.starts_with("/theme?"))
    {
        // pick a theme: remember it and go back to the page the reader was on
        let set = target.split_once("set=").and_then(|(_, v)| html::Theme::parse(v.split('&').next().unwrap_or("")));
        let set = set.unwrap_or_else(|| html::Theme::current().next());
        cookie = Some(match set {
            html::Theme::Auto => format!("{}=; Path=/; Max-Age=0; SameSite=Lax", html::THEME_COOKIE),
            t => format!("{}={}; Path=/; Max-Age=31536000; SameSite=Lax", html::THEME_COOKIE, t.name()),
        });
        location = Some(back(header("host"), header("referer")));
        (303, "text/plain; charset=utf-8", vec![])
    } else if method == "GET" || method == "HEAD" {
        respond(root, target)
    } else if method == "POST" {
        let body = &buf[h..];
        if content_length(&req) > MAX_BODY || body.len() < content_length(&req) {
            (413, "text/plain; charset=utf-8", b"request body too large or incomplete".to_vec())
        } else {
            let r = review::post(root, target, &headers, body);
            location = r.location;
            (r.status, "text/plain; charset=utf-8", r.body.into_bytes())
        }
    } else {
        (405, "text/plain; charset=utf-8", b"method not allowed".to_vec())
    };
    let reason = match status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        _ => "Internal Server Error",
    };
    let location = location.map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
    let cookie = cookie.map(|c| format!("Set-Cookie: {c}\r\n")).unwrap_or_default();
    write!(
        s,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{location}{cookie}\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if method != "HEAD" {
        s.write_all(&body)?;
    }
    s.flush()
}

/// Where to return after a theme switch: the referring page when it is a page of this server, else the overview.
fn back(host: Option<&str>, referer: Option<&str>) -> String {
    let (Some(host), Some(r)) = (host, referer) else { return "/".into() };
    match r.strip_prefix(&format!("http://{host}")) {
        Some(path) if path.starts_with('/') && !path.starts_with("//") && !path.contains(['\r', '\n']) => {
            path.to_string()
        }
        _ => "/".into(),
    }
}

fn respond(root: &Path, target: &str) -> (u16, &'static str, Vec<u8>) {
    const HTML: &str = "text/html; charset=utf-8";
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    match path {
        "/style.css" => return (200, "text/css; charset=utf-8", html::style(html::Theme::current()).into_bytes()),
        "/favicon.svg" | "/favicon.ico" => return (200, "image/svg+xml", html::FAVICON.as_bytes().to_vec()),
        _ => {}
    }
    let segs: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(html::pct_decode).collect();
    let repo = match crate::open(root) {
        Ok(r) => r,
        Err(e) => return (500, HTML, error_page("spruce", &e.message).into_bytes()),
    };
    match pages::route(&repo, &segs, query) {
        Ok(Some(body)) => (200, HTML, body.into_bytes()),
        Ok(None) => (404, HTML, error_page("Not found", "Nothing lives at this address.").into_bytes()),
        Err(e) => (500, HTML, error_page("Something broke", &e.message).into_bytes()),
    }
}

fn error_page(title: &str, msg: &str) -> String {
    html::page(
        "spruce",
        "",
        title,
        &format!(
            "<div class=\"head\"><h1>{}</h1></div><section class=\"card\"><div class=\"note\">{}</div></section>",
            html::esc(title),
            html::esc(msg)
        ),
    )
}
