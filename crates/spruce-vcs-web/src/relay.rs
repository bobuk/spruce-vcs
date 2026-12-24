//! Access from a phone through a blindrelay service: the same pages, with no port open to the network. The transport,
//! the pairing, the proof of a device and the shell in its browser are blindrelay's; here is what the owner allows.
//!
//! - `store.rs`: what was allowed, in a folder of this user outside every repository.
//! - `link.rs`: the one connection of this computer, and the requests that come through it.
//! - `page.rs`: the local page of the viewer; the functions here are the commands of `spruce serve relay`.
//! - who may do what is decided in `auth.rs` (`Gate::admit_relay`), as for every other request.

pub(crate) mod link;
pub(crate) mod page;
pub(crate) mod store;

use crate::auth;
use blindrelay::pairing::{OFFER_TTL, PairingCode};
use serde_json::{Value, json};
use spruce_vcs_core::error::{Error, Result, USAGE};
use spruce_vcs_core::output::Out;
use spruce_vcs_core::repo::Repo;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
pub use store::Allow;
use store::{Device, Enrolled, Offer, State, Store};

/// The product's prefix of the pairing codes: the shell the service gives is built with the same one.
pub const PREFIX: &str = "spruce1";

/// The service used without `[relay] service`.
const SERVICE: Option<&str> = None;

/// How long a command waits until the viewer that runs has done what was asked.
const PATIENCE: Duration = Duration::from_secs(3);

// ---------- the service ----------

/// The address of the service, as blindrelay takes it.
fn service(store: &Store) -> Result<String> {
    let set = store.service_setting()?;
    let Some(s) = set.as_deref().or(SERVICE) else {
        let what = format!(
            "no relay service is set: write its address into {}, a file of yours alone\n\n[relay]\nservice = \
             \"relay.example.com\"",
            store.config().display()
        );
        return Err(Error::new(USAGE, "relay_no_service", what));
    };
    let bad = |why: &str| {
        Err(Error::new(USAGE, "relay_bad_service", format!("[relay] service {s:?}: {why}; write HOST or HOST:PORT")))
    };
    let (scheme, at) = s.split_once("://").unwrap_or(("wss", s));
    match (scheme, auth::loopback_authority(at)) {
        (_, None) => bad("not a host with an optional port"),
        ("wss", Some(_)) | ("ws", Some(true)) => Ok(blindrelay::relay_url(s)),
        ("ws", Some(false)) => bad("without TLS only a service on this computer is taken"),
        _ => bad("only wss is taken"),
    }
}

/// Where the phone finds the shell: the service gives it at the address it relays at.
fn page_of_service(store: &Store) -> Result<String> {
    Ok(service(store)?.replacen("wss://", "https://", 1).replacen("ws://", "http://", 1) + "/")
}

// ---------- commands ----------

fn count(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

/// The state of the connection in one word, and the reason when there is none.
fn connection(store: &Store, state: &State) -> (&'static str, Option<String>) {
    if !state.enabled {
        return ("off", None);
    }
    if let Err(e) = service(store) {
        return ("failed", Some(e.message.lines().next().unwrap_or_default().to_string()));
    }
    match store.shown() {
        None => ("no_viewer", Some("no viewer is running: start one with `spruce serve`".into())),
        Some(s) if s.connected => ("connected", None),
        Some(s) => match s.problem {
            None => ("connecting", None),
            Some(p) => ("failed", Some(p.words().into())),
        },
    }
}

fn repository_rows(store: &Store, state: &State) -> Vec<Value> {
    let viewers = store.viewers();
    let row = |r: &Enrolled| {
        let v = viewers.iter().find(|v| v.root == r.root);
        json!({ "id": r.id, "name": r.name(), "path": r.root, "viewer": v.is_some(), "read_only": v.map(|v| v.read_only) })
    };
    state.repositories.iter().map(row).collect()
}

/// `spruce serve relay status`. How many devices there are, and not which.
pub fn status() -> Result<Out> {
    let store = Store::personal()?;
    let state = store.load()?;
    let (word, why) = connection(&store, &state);
    let rows = repository_rows(&store, &state);
    let paired = state.devices.iter().filter(|d| !d.revoked).count();
    let mut human = match state.enabled {
        true => format!("access from a phone: on, {}", word.replace('_', " ")),
        false => "access from a phone: off".to_string(),
    };
    if let Some(why) = &why {
        human.push_str(&format!("\n  {why}"));
    }
    human.push_str(&format!(
        "\n{}, {}",
        count(state.repositories.len(), "repository", "repositories"),
        count(paired, "device", "devices")
    ));
    for r in &rows {
        let runs = match (r["viewer"] == true, r["read_only"] == true) {
            (false, _) => "no viewer is running",
            (true, true) => "read only",
            (true, false) => "running",
        };
        human.push_str(&format!("\n  {}  {}  {runs}", r["id"].as_str().unwrap_or(""), state_path(r)));
    }
    let service = service(&store).ok();
    let data = json!({
        "enabled": state.enabled, "connection": word, "problem": why, "service": service, "repositories": rows,
        "devices": paired,
    });
    let out = Out::new(human, data);
    Ok(if state.enabled { out.next("spruce serve relay devices") } else { out.next("spruce serve relay enable") })
}

fn state_path(row: &Value) -> &str {
    row["path"].as_str().unwrap_or("")
}

/// `spruce serve relay enable`.
pub fn enable() -> Result<Out> {
    let store = Store::personal()?;
    turn_on(&store)?;
    let out = Out::new("access from a phone is on", json!({ "enabled": true }));
    let state = store.load()?;
    Ok(match (state.repositories.is_empty(), store.shown().is_none()) {
        (true, _) => out.next("spruce serve relay add"),
        (_, true) => out.next("spruce serve"),
        _ => out.next("spruce serve relay pair"),
    })
}

fn turn_on(store: &Store) -> Result<()> {
    service(store)?;
    store.outside_of_git()?;
    store.update(|s| {
        if s.keys().is_none() {
            s.key = Some(hex::encode(blindrelay::keys::KeyPair::generate().private));
        }
        s.enabled = true;
        Ok(())
    })
}

/// `spruce serve relay disable`: the connection is closed when it returns, and no code that was given out works.
pub fn disable() -> Result<Out> {
    let store = Store::personal()?;
    turn_off(&store)?;
    let human = "access from a phone is off; the paired devices are kept for the next time";
    Ok(Out::new(human, json!({ "enabled": false })))
}

fn turn_off(store: &Store) -> Result<()> {
    // who never turned it on gets no files
    if !store.load()?.enabled {
        return Ok(());
    }
    store.update(|s| {
        s.enabled = false;
        s.offers.clear();
        Ok(())
    })?;
    let end = Instant::now() + PATIENCE;
    while store.shown().is_some() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// `spruce serve relay add`: let devices see these repositories.
pub fn add(repos: &[Repo]) -> Result<Out> {
    let store = Store::personal()?;
    let mut rows = vec![];
    for r in repos {
        let e = select(&store, r)?;
        rows.push(json!({ "id": e.id, "name": e.name(), "path": e.root }));
    }
    let human = rows.iter().map(|r| format!("added {}", state_path(r))).collect::<Vec<_>>().join("\n");
    Ok(Out::new(human, json!({ "added": rows })).next("spruce serve relay pair"))
}

fn select(store: &Store, repo: &Repo) -> Result<Enrolled> {
    store.outside_of_git()?;
    let root = place(repo);
    let id = auth::random_hex(8)?;
    store.update(|s| {
        if let Some(e) = s.repositories.iter().find(|e| e.root == root) {
            return Ok(e.clone());
        }
        let e = Enrolled { id, root };
        s.repositories.push(e.clone());
        Ok(e)
    })
}

/// `spruce serve relay remove`: a path, or the id in `status` (for a folder that is gone).
pub fn remove(which: &[String]) -> Result<Out> {
    let store = Store::personal()?;
    let gone = which.iter().map(|w| deselect(&store, w)).collect::<Result<Vec<_>>>()?;
    let human = gone.iter().map(|e| format!("removed {}", e.root.display())).collect::<Vec<_>>().join("\n");
    let rows: Vec<Value> = gone.iter().map(|e| json!({ "id": e.id, "name": e.name(), "path": e.root })).collect();
    Ok(Out::new(human, json!({ "removed": rows })))
}

fn deselect(store: &Store, which: &str) -> Result<Enrolled> {
    let path = canonical(Path::new(which));
    let is = |e: &Enrolled| e.id == which || e.root == path;
    let missing = || {
        Error::not_found("repository", format!("{which} is not among the selected repositories"))
            .next("spruce serve relay status")
    };
    if !store.load()?.repositories.iter().any(is) {
        return Err(missing());
    }
    store.update(|s| {
        let i = s.repositories.iter().position(is).ok_or_else(missing)?;
        Ok(s.repositories.remove(i))
    })
}

/// Where a repository is, for the owner and for the devices: its main worktree, whichever one a command or a viewer is in.
pub fn place(repo: &Repo) -> PathBuf {
    canonical(&spruce_vcs_core::ops::worktree::main_root(repo))
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// A code for one device. It is a secret: it goes to the person who asked and nowhere else.
pub(crate) struct Pairing {
    pub code: String,
    /// Unix seconds.
    pub expires: u64,
    pub allow: Allow,
}

fn offer(store: &Store, allow: Allow) -> Result<Pairing> {
    let off = || Error::new(USAGE, "relay_off", "access from a phone is off").next("spruce serve relay enable");
    if !store.load()?.enabled {
        return Err(off());
    }
    let url = service(store)?;
    store.update(|s| {
        let keys = s.keys().filter(|_| s.enabled).ok_or_else(off)?;
        let code = PairingCode::fresh(keys.public, &url);
        let now = chrono::Utc::now().timestamp().max(0) as u64;
        let expires = now + OFFER_TTL;
        let secret = Some(hex::encode(code.secret));
        s.offers.push(Offer { id: code.offer_id(), secret, expires, allow });
        Ok(Pairing { code: code.to_text(PREFIX), expires, allow })
    })
}

/// How `spruce serve relay pair` draws the QR code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Qr {
    No,
    Plain,
    /// With the colours said, for a terminal: it is dark on light whatever the theme.
    Coloured,
}

/// `spruce serve relay pair`.
pub fn pair(allow: Allow, qr: Qr) -> Result<Out> {
    let store = Store::personal()?;
    let state = store.load()?;
    let p = offer(&store, allow)?;
    let mut human = String::new();
    if qr != Qr::No {
        human.push_str(&terminal_qr(&p.code, qr == Qr::Coloured)?);
    }
    let at = page_of_service(&store)?;
    human.push_str(&format!(
        "{}\n\nOpen {at} on the phone and give it this code. It works once and for {} minutes; the device may {}.",
        p.code,
        OFFER_TTL / 60,
        match allow {
            Allow::Read => "read",
            Allow::Act => "read and act as you do",
        }
    ));
    let mut out = |more: &str, next: &str| {
        human.push_str(more);
        Out::new(human.clone(), json!({ "code": p.code, "expires": rfc3339(p.expires), "permission": allow.as_str() }))
            .next(next)
    };
    Ok(match (state.repositories.is_empty(), store.shown()) {
        (true, _) => out("\nNo repository is selected yet.", "spruce serve relay add"),
        (_, None) => out("\nNo viewer is running: the phone gets no answer until one does.", "spruce serve"),
        _ => out("", "spruce serve relay devices"),
    })
}

fn rfc3339(secs: u64) -> String {
    let t = chrono::DateTime::from_timestamp(secs as i64, 0).unwrap_or_default();
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn device_row(d: &Device) -> Value {
    json!({
        "id": d.id, "name": d.name, "kind": d.kind, "permission": d.allow.as_str(), "paired": d.paired,
        "revoked": d.revoked,
    })
}

/// `spruce serve relay devices`.
pub fn devices() -> Result<Out> {
    let state = Store::personal()?.load()?;
    let line = |d: &Device| {
        let what = if d.revoked { "revoked" } else { d.allow.words() };
        format!("{}  {}  {what}  paired {}", d.id, d.name, d.paired)
    };
    let human = match state.devices.is_empty() {
        true => "no device is paired".to_string(),
        false => state.devices.iter().map(line).collect::<Vec<_>>().join("\n"),
    };
    let rows: Vec<Value> = state.devices.iter().map(device_row).collect();
    let out = Out::new(human, json!({ "devices": rows }));
    Ok(match state.devices.iter().find(|d| !d.revoked) {
        Some(d) => out.next(format!("spruce serve relay revoke {}", d.id)),
        None => out.next("spruce serve relay pair"),
    })
}

/// `spruce serve relay revoke`: from now on nothing of the device is answered. The viewer that holds the connection
/// ends its sessions.
pub fn revoke(id: &str) -> Result<Out> {
    let store = Store::personal()?;
    let d = take_away(&store, id)?;
    Ok(Out::new(format!("revoked {} ({})", d.id, d.name), json!({ "revoked": device_row(&d) })))
}

fn take_away(store: &Store, id: &str) -> Result<Device> {
    let missing = || Error::not_found("device", format!("no paired device {id}")).next("spruce serve relay devices");
    if !store.load()?.devices.iter().any(|d| d.id == id) {
        return Err(missing());
    }
    store.update(|s| {
        let d = s.devices.iter_mut().find(|d| d.id == id).ok_or_else(missing)?;
        d.revoked = true;
        Ok(d.clone())
    })
}

// ---------- the QR code ----------

/// Light modules around the code: readers want them.
const QUIET: i32 = 4;

fn qr(code: &str) -> Result<qrcodegen::QrCode> {
    qrcodegen::QrCode::encode_text(code, qrcodegen::QrCodeEcc::Medium)
        .map_err(|_| Error::new(USAGE, "relay_bad_service", "the address of the service is too long for a QR code"))
}

/// Two rows of modules in a line of text; a block is a light module, as terminals are mostly dark.
fn terminal_qr(code: &str, coloured: bool) -> Result<String> {
    let q = qr(code)?;
    let (from, to) = (-QUIET, q.size() + QUIET);
    let mut out = String::new();
    for y in (from..to).step_by(2) {
        let line: String = (from..to)
            .map(|x| match (q.get_module(x, y), y + 1 >= to || q.get_module(x, y + 1)) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            })
            .collect();
        match coloured {
            true => out.push_str(&format!("\x1b[97;40m{line}\x1b[0m\n")),
            false => out.push_str(&format!("{line}\n")),
        }
    }
    Ok(out + "\n")
}

/// Dark on light in every theme.
fn svg_qr(code: &str) -> Result<String> {
    let q = qr(code)?;
    let side = q.size() + 2 * QUIET;
    let dark: String = (0..q.size())
        .flat_map(|y| (0..q.size()).map(move |x| (x, y)))
        .filter(|(x, y)| q.get_module(*x, *y))
        .map(|(x, y)| format!("M{} {}h1v1h-1z", x + QUIET, y + QUIET))
        .collect();
    Ok(format!(
        "<svg class=\"qr\" viewBox=\"0 0 {side} {side}\" role=\"img\" aria-label=\"QR code of the pairing code\" \
         shape-rendering=\"crispEdges\"><path fill=\"#fff\" d=\"M0 0h{side}v{side}h-{side}z\"/>\
         <path fill=\"#000\" d=\"{dark}\"/></svg>"
    ))
}

#[cfg(test)]
mod tests;
