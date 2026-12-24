//! The connection to the service, and the requests that come through it.
//!
//! Every viewer has a thread that looks at the personal state. While access is off it does nothing else: no connection,
//! no name looked up. While it is on, one of the viewers of this user (whoever gets the kernel's lock) holds the one
//! connection of this computer and answers for every selected repository whose viewer runs; when it stops, another
//! takes over. A change of the state, made by whatever process, reaches the connection within [`TICK`]; the rights of a
//! request are read from the state itself, each time.

use super::store::{Held, Problem, Shown, Store, Viewer};
use crate::auth::{self, Gate, Place};
use crate::{HTML, MAX_BODY, Resp, TEXT, html};
use blindrelay::bridge::http::{HeaderName, HeaderValue, Request, Response, StatusCode};
use blindrelay::bridge::{Bridge, HttpHandler};
use blindrelay::daemon::{self, DaemonConfig, DaemonHandle};
use blindrelay::devices::DeviceInfo;
use std::cell::LazyCell;
use std::collections::HashSet;
use std::future::Future;
use std::net::{TcpStream, ToSocketAddrs};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(200);
/// Requests answered at the same time, each on a thread of its own.
const AT_ONCE: usize = 16;
/// How often it is looked why there is no connection.
const LOOK: Duration = Duration::from_secs(5);

/// Watch the personal state for as long as this viewer runs. Who it is takes git to say, so `me` is not asked before access
/// is on: a server starts without git.
pub fn start(me: impl FnOnce() -> Viewer + Send + 'static, gate: Arc<Gate>) {
    // without a home there is nowhere access could have been turned on
    let Ok(store) = Store::personal() else { return };
    let me = Me::new(Box::new(me));
    let mut watch = Watch { store, me, gate, seen: None, wanted: None, registered: None, link: None };
    std::thread::spawn(move || {
        loop {
            watch.step();
            match &watch.link {
                Some(l) => l.runtime.block_on(async { tokio::time::sleep(TICK).await }),
                None => std::thread::sleep(TICK),
            }
        }
    });
}

/// What a connection is made with.
#[derive(Clone, PartialEq)]
struct Wanted {
    service: String,
    key: [u8; 32],
}

type Me = LazyCell<Viewer, Box<dyn FnOnce() -> Viewer + Send>>;

struct Watch {
    store: Store,
    me: Me,
    gate: Arc<Gate>,
    /// The files as they were read last.
    seen: Option<[super::store::Stamp; 2]>,
    wanted: Option<Wanted>,
    registered: Option<Held>,
    link: Option<Link>,
}

impl Watch {
    fn step(&mut self) {
        let now = self.store.stamp();
        if self.seen != Some(now) {
            self.seen = Some(now);
            // what cannot be read allows nothing
            let state = self.store.load().unwrap_or_default();
            if !state.enabled {
                (self.link, self.wanted, self.registered) = (None, None, None);
                return;
            }
            self.wanted = super::service(&self.store)
                .ok()
                .and_then(|service| Some(Wanted { service, key: state.keys()?.private }));
            if self.link.as_ref().is_some_and(|l| Some(&l.made_with) != self.wanted.as_ref()) {
                self.link = None;
            }
            if let Some(l) = &mut self.link {
                for d in state.devices.iter().filter(|d| d.revoked) {
                    if l.ended.insert(d.grant.clone()) {
                        l.handle.revoke(&d.id);
                    }
                }
            }
        }
        let Some(wanted) = &self.wanted else { return };
        if self.registered.is_none() {
            self.registered = self.store.register(&self.me).ok();
        }
        if self.link.is_none()
            && let Some(lease) = self.store.take_link()
        {
            self.link = Link::open(&self.store, wanted, &self.gate, lease);
        }
        if let Some(l) = &mut self.link {
            l.tell(&self.store);
        }
    }
}

struct Link {
    // dropped in this order: the client, then all that is left of its tasks, then the right to hold a connection
    handle: DaemonHandle,
    runtime: tokio::runtime::Runtime,
    _lease: Held,
    made_with: Wanted,
    /// The pairings whose sessions were ended.
    ended: HashSet<String>,
    shown: Option<Shown>,
    looked: Instant,
    found: Arc<Mutex<Option<Problem>>>,
}

impl Link {
    fn open(store: &Store, wanted: &Wanted, gate: &Arc<Gate>, lease: Held) -> Option<Link> {
        with_tls();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        let slots = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let pages = Arc::new(Pages { store: store.clone(), gate: gate.clone(), slots });
        let config = DaemonConfig {
            relay: wanted.service.clone(),
            prefix: super::PREFIX.into(),
            name: computer(),
            keys: blindrelay::keys::KeyPair::from_private(wanted.key),
            handler: Arc::new(Bridge::new(pages)),
            devices: Arc::new(store.clone()),
        };
        let handle = {
            let _in = runtime.enter();
            daemon::spawn(config)
        };
        // no session of these can be open yet
        let revoked = store.load().map(|s| s.devices).unwrap_or_default();
        let ended = revoked.into_iter().filter(|d| d.revoked).map(|d| d.grant).collect();
        let (shown, found) = (None, Arc::default());
        let made_with = wanted.clone();
        Some(Link { handle, runtime, _lease: lease, made_with, ended, shown, looked: Instant::now(), found })
    }

    /// Say how the connection is, for the other processes.
    fn tell(&mut self, store: &Store) {
        let connected = self.runtime.block_on(self.handle.connected(Duration::ZERO)).is_ok();
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        if connected {
            *found = None;
        }
        let now = Shown { connected, problem: *found };
        drop(found);
        if !connected && self.looked.elapsed() > if self.shown == Some(now) { LOOK } else { TICK } {
            self.looked = Instant::now();
            let (service, found) = (self.made_with.service.clone(), Arc::downgrade(&self.found));
            std::thread::spawn(move || {
                let why = look(&service, || found.strong_count() > 0);
                if let Some(found) = found.upgrade() {
                    *found.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
                }
            });
        }
        if self.shown != Some(now) {
            self.shown = Some(now);
            store.show(now);
        }
    }
}

/// Why the service gives no connection. blindrelay goes on trying and does not say. To find the address can take longer than
/// to turn the access off, and then nothing may go to the service any more: `wanted` is asked before each connection.
fn look(service: &str, wanted: impl Fn() -> bool) -> Problem {
    let (scheme, at) = service.split_once("://").unwrap_or(("wss", service));
    let port = if scheme == "ws" { 80 } else { 443 };
    // (the port is there, or it is not: the address was checked before)
    let known = at.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let at = if known { at.to_string() } else { format!("{at}:{port}") };
    let Ok(all) = at.to_socket_addrs() else { return Problem::NotFound };
    let answers = all.take(4).any(|a| wanted() && TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok());
    if answers { Problem::NotARelay } else { Problem::Unreachable }
}

/// blindrelay leaves it to the program which cryptography TLS uses, and stops with a panic when nobody says.
// deprecated for having no post-quantum algorithms; the other one needs cmake wherever spruce is built, and what TLS
// carries here blindrelay has encrypted from end to end already
#[allow(deprecated)]
fn with_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// The name of this computer, for the list in the phone.
fn computer() -> String {
    let mut b = [0u8; 256];
    // SAFETY: the buffer is as long as said, and its last byte stays 0
    let got = unsafe { libc::gethostname(b.as_mut_ptr().cast(), b.len() - 1) } == 0;
    let name = String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or_default()).into_owned();
    let name = name.split('.').next().unwrap_or_default().to_string();
    if got && !name.is_empty() { name } else { "spruce".into() }
}

// ---------- requests ----------

struct Pages {
    store: Store,
    gate: Arc<Gate>,
    slots: Arc<tokio::sync::Semaphore>,
}

impl HttpHandler for Pages {
    fn request(
        &self,
        device: DeviceInfo,
        request: Request<Vec<u8>>,
    ) -> Pin<Box<dyn Future<Output = Response<Vec<u8>>> + Send>> {
        let (store, gate, slots) = (self.store.clone(), self.gate.clone(), self.slots.clone());
        Box::pin(async move {
            let _slot = slots.acquire_owned().await;
            let (tx, rx) = tokio::sync::oneshot::channel();
            // a thread of its own, as for every request: what it may do is kept there
            std::thread::spawn(move || {
                let device = auth::RelayDevice::proved(&device);
                let _ = tx.send(answer(&store, &gate, &device, &request));
            });
            http_response(rx.await.unwrap_or_else(|_| Resp::new(500, TEXT, "something broke")))
        })
    }
}

/// The answer to a request of `device`. Nothing of a repository is touched before the gate let it in.
pub(crate) fn answer(store: &Store, gate: &Gate, device: &auth::RelayDevice, request: &Request<Vec<u8>>) -> Resp {
    let head = auth::Head::of_bridge(request);
    let body = request.body();
    let get = matches!(head.method.as_str(), "GET" | "HEAD");
    if body.len() > MAX_BODY {
        return refusal(413, "The request is too large.");
    }
    let state = store.load().unwrap_or_default();
    let admitted = match gate.admit_relay(&state, &store.viewers(), Some(device), &head, body) {
        Ok(a) => a,
        Err(r) => return refusal(r.status, r.message),
    };
    let mut resp = match admitted.place {
        Place::Style => Resp::new(200, "text/css; charset=utf-8", html::style(html::Theme::Auto)),
        Place::Icon => Resp::new(200, "image/svg+xml", html::FAVICON),
        Place::Chooser => {
            auth::set_current(admitted.access);
            Resp::new(200, HTML, super::page::chooser(&state, &store.viewers()))
        }
        Place::Repository { scope, path } => {
            auth::set_current_in(admitted.access, scope.clone());
            html::Theme::Auto.set_current();
            let (path, query) = path.split_once('?').unwrap_or((&path, ""));
            if get {
                let (status, page) = crate::respond(&scope.root, path, query);
                Resp::new(status, HTML, page)
            } else {
                let r = crate::review::post(&scope.root, path, admitted.access, body);
                let location = r.location.map(|to| scope.path(&to));
                match r.status {
                    303 => Resp { location, ..Resp::new(303, TEXT, "") },
                    s => refusal(s, &r.body),
                }
            }
        }
    };
    if head.method == "HEAD" {
        resp.body.clear();
    }
    resp
}

fn refusal(status: u16, why: &str) -> Resp {
    Resp::new(status, HTML, super::page::refusal(why))
}

/// Pages of all computers share one origin in the browser of the phone, with the key of the device in it. The viewer has
/// no scripts, so none may run, whatever a repository holds.
const POLICY: &str = "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; form-action 'self'; \
                      base-uri 'none'";

fn http_response(r: Resp) -> Response<Vec<u8>> {
    let mut out = Response::new(r.body);
    *out.status_mut() = StatusCode::from_u16(r.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut set = |name: &'static str, value: &str| {
        if let Ok(v) = HeaderValue::from_str(value) {
            out.headers_mut().insert(HeaderName::from_static(name), v);
        }
    };
    set("content-type", r.ctype);
    set("cache-control", "no-store");
    set("x-content-type-options", "nosniff");
    set("content-security-policy", POLICY);
    if let Some(to) = &r.location {
        set("location", to);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a crypto provider the client of blindrelay panics at the first `wss://`, and no test with a relay on this
    /// computer would see it.
    #[test]
    fn a_connection_with_tls_can_start() {
        with_tls();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let service = format!("wss://localhost:{}", l.local_addr().unwrap().port());
        // speaks no TLS
        std::thread::spawn(move || l.incoming().for_each(drop));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let keys = blindrelay::keys::KeyPair::generate();
        let e = runtime.block_on(blindrelay::device::connect(&service, &[1; 32], &keys)).err().unwrap();
        assert!(matches!(e, blindrelay::Error::Ws(_) | blindrelay::Error::Closed), "{e}");
        assert_eq!(look(&service, || true), Problem::NotARelay);
    }

    #[test]
    fn why_there_is_no_connection() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(look(&format!("ws://127.0.0.1:{free}"), || true), Problem::Unreachable);
        assert_eq!(look("wss://no-such-host.invalid", || true), Problem::NotFound);

        // turned off while the address was looked up
        let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        service.set_nonblocking(true).unwrap();
        look(&format!("ws://{}", service.local_addr().unwrap()), || false);
        assert!(service.accept().is_err());
    }
}
