//! What this person allowed over the relay: the key of this computer, the repositories, the paired devices and the
//! codes that wait. One folder outside every repository, for its owner alone; `state.json` in it is the only truth.
//! The command line, the local page and the viewer that holds the connection all read and change it here, under a lock.

use crate::auth;
use blindrelay::devices::{DeviceInfo, DeviceStore, NewDevice};
use blindrelay::keys::KeyPair;
use serde::{Deserialize, Serialize};
use spruce_vcs_core::error::{Error, GENERAL, Result, USAGE};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// What a device may do; the owner says it when the code is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Allow {
    #[default]
    Read,
    /// Read, and what the forms of the viewer do.
    Act,
}

impl Allow {
    pub fn as_str(self) -> &'static str {
        match self {
            Allow::Read => "read",
            Allow::Act => "act",
        }
    }
    pub fn parse(s: &str) -> Option<Allow> {
        [Allow::Read, Allow::Act].into_iter().find(|a| a.as_str() == s)
    }
    pub fn words(self) -> &'static str {
        match self {
            Allow::Read => "read only",
            Allow::Act => "read and act",
        }
    }
}

/// A repository the owner selected.
#[derive(Clone, Serialize, Deserialize)]
pub struct Enrolled {
    /// Random, in the addresses on the phone; a repository that was removed and added again has another one.
    pub id: String,
    pub root: PathBuf,
}

impl Enrolled {
    pub fn name(&self) -> String {
        crate::pages::repo_name(&self.root)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    #[serde(with = "hex")]
    pub key: [u8; 32],
    /// The device's own words.
    pub name: String,
    pub kind: String,
    pub allow: Allow,
    pub revoked: bool,
    pub paired: String,
    /// Of this one pairing: a device that pairs again has another.
    pub grant: String,
}

impl Device {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            id: self.id.clone(),
            key: self.key,
            name: self.name.clone(),
            kind: self.kind.clone(),
            revoked: self.revoked,
        }
    }
}

/// A code that was given out.
#[derive(Clone, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    /// `None`: a device took it and has not finished pairing.
    pub secret: Option<String>,
    /// Unix seconds.
    pub expires: u64,
    pub allow: Allow,
}

/// `state.json`. (No `Debug`: it holds secrets.)
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    version: u32,
    pub enabled: bool,
    /// The private key of this computer, in hex.
    pub key: Option<String>,
    pub repositories: Vec<Enrolled>,
    pub devices: Vec<Device>,
    pub offers: Vec<Offer>,
}

const VERSION: u32 = 1;

impl State {
    /// The paired device with this key that was not revoked, while access is on.
    pub fn device(&self, key: &[u8; 32]) -> Option<&Device> {
        self.devices.iter().find(|d| self.enabled && &d.key == key && !d.revoked)
    }

    pub fn repository(&self, id: &str) -> Option<&Enrolled> {
        self.repositories.iter().find(|r| r.id == id)
    }

    pub fn keys(&self) -> Option<KeyPair> {
        let private = hex::decode(self.key.as_ref()?).ok()?;
        Some(KeyPair::from_private(private.try_into().ok()?))
    }
}

/// A viewer that runs now.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Viewer {
    pub root: PathBuf,
    pub read_only: bool,
    /// It was started in safe mode.
    pub safe: bool,
}

/// How the connection is, as the viewer that holds it says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub connected: bool,
    pub problem: Option<Problem>,
}

/// Why there is no connection. A word of a fixed list, never what a server or a library said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    NotFound,
    Unreachable,
    NotARelay,
}

impl Problem {
    pub fn words(self) -> &'static str {
        match self {
            Problem::NotFound => "the address of the service was not found: check the network and [relay] service",
            Problem::Unreachable => "nothing answers at the address of the service",
            Problem::NotARelay => "the service answers, but gives no connection: is it a blindrelay?",
        }
    }
}

/// Changes when a file does.
pub type Stamp = Option<(u64, u64, i64, i64)>;

/// The folder, and the personal settings of this computer.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
    config: PathBuf,
}

/// A file whose kernel lock is held until this is dropped, so at the latest until the process ends.
pub struct Held {
    _file: File,
    /// Goes away with it.
    path: Option<PathBuf>,
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn flock(f: &File, how: i32) -> bool {
    loop {
        // SAFETY: the descriptor is open as long as `f` is borrowed
        if unsafe { libc::flock(f.as_raw_fd(), how) } == 0 {
            return true;
        }
        if std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return false;
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn unsafe_storage(p: &Path, why: &str) -> Error {
    Error::new(GENERAL, "relay_unsafe_storage", format!("{}: {why}; it holds the keys of phone access", p.display()))
}

/// Only this user reads and writes it, and it is no link to somewhere else.
fn owned(p: &Path, m: &std::fs::Metadata) -> Result<()> {
    // SAFETY: only asks for a number
    if m.file_type().is_symlink() || m.uid() != unsafe { libc::geteuid() } {
        return Err(unsafe_storage(p, "it is a link or belongs to another user"));
    }
    if m.mode() & 0o077 != 0 {
        return Err(unsafe_storage(p, "other users can open it (chmod go= it)"));
    }
    Ok(())
}

impl Store {
    /// The folder of who runs this: `$XDG_STATE_HOME/spruce/relay`, else `~/.local/state/spruce/relay`
    /// (`~/Library/Application Support/spruce/relay` on macOS); the settings: `$XDG_CONFIG_HOME/spruce/config.toml`,
    /// else `~/.config/spruce/config.toml`.
    pub fn personal() -> Result<Store> {
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = || var("HOME").ok_or_else(|| Error::new(USAGE, "no_home", "HOME is not set"));
        let state = match var("XDG_STATE_HOME") {
            Some(d) => d,
            None if cfg!(target_os = "macos") => home()?.join("Library/Application Support"),
            None => home()?.join(".local/state"),
        };
        let config = match var("XDG_CONFIG_HOME") {
            Some(d) => d,
            None => home()?.join(".config"),
        };
        Ok(Store { dir: state.join("spruce/relay"), config: config.join("spruce/config.toml") })
    }

    #[cfg(test)]
    pub fn at(root: &Path) -> Store {
        Store { dir: root.join("state"), config: root.join("config.toml") }
    }

    #[cfg(test)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn config(&self) -> &Path {
        &self.config
    }

    /// `[relay] service` of the personal settings. A repository has no say: its files are not looked at.
    pub fn service_setting(&self) -> Result<Option<String>> {
        let bad = |why: String| Error::new(USAGE, "relay_bad_settings", format!("{}: {why}", self.config.display()));
        let text = match std::fs::read_to_string(&self.config) {
            Ok(t) => t,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(bad(e.kind().to_string())),
        };
        let table: toml::Table = toml::from_str(&text).map_err(|_| bad("not TOML".into()))?;
        match table.get("relay").and_then(|r| r.get("service")) {
            None => Ok(None),
            Some(toml::Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(bad("relay.service is not a text".into())),
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    pub fn load(&self) -> Result<State> {
        let p = self.file();
        let mut f = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&p) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(State::default()),
            Err(_) => return Err(unsafe_storage(&p, "it cannot be read")),
        };
        owned(&self.dir, &std::fs::symlink_metadata(&self.dir)?)?;
        owned(&p, &f.metadata()?)?;
        let mut text = String::new();
        f.read_to_string(&mut text)?;
        // (what a parser says could quote a secret)
        let state: State = serde_json::from_str(&text).map_err(|_| unsafe_storage(&p, "it is damaged"))?;
        if state.version > VERSION {
            return Err(unsafe_storage(&p, "a newer spruce wrote it"));
        }
        Ok(state)
    }

    /// What tells whether the state or the settings changed.
    pub fn stamp(&self) -> [Stamp; 2] {
        [self.file(), self.config.clone()].map(|p| {
            let m = std::fs::metadata(p).ok()?;
            Some((m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
        })
    }

    fn make_dir(&self, d: &Path) -> Result<()> {
        if let Some(above) = d.parent() {
            std::fs::create_dir_all(above)?;
        }
        match DirBuilder::new().mode(0o700).create(d) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        owned(d, &std::fs::symlink_metadata(d)?)
    }

    fn open(&self, p: &Path) -> Result<File> {
        let mut o = OpenOptions::new();
        let f = o.read(true).write(true).create(true).truncate(false).mode(0o600).custom_flags(libc::O_NOFOLLOW);
        let f = f.open(p)?;
        owned(p, &f.metadata()?)?;
        Ok(f)
    }

    /// Written beside and renamed: who reads sees the old text or the new one.
    fn replace(&self, p: &Path, text: &str) -> Result<()> {
        let draft = p.with_extension(format!("{}.tmp", auth::random_hex(4)?));
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&draft)
            .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
            .and_then(|()| std::fs::rename(&draft, p));
        if written.is_err() {
            let _ = std::fs::remove_file(&draft);
        }
        Ok(written?)
    }

    fn locked(&self) -> Result<File> {
        self.make_dir(&self.dir)?;
        let f = self.open(&self.dir.join("lock"))?;
        match flock(&f, libc::LOCK_EX) {
            true => Ok(f),
            false => Err(unsafe_storage(&self.dir, "files cannot be locked here")),
        }
    }

    /// Change the state; nothing is written when `f` fails.
    pub fn update<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let _lock = self.locked()?;
        let mut state = self.load()?;
        let now = now_secs();
        state.offers.retain(|o| o.expires > now);
        let done = f(&mut state)?;
        state.version = VERSION;
        self.replace(&self.file(), &serde_json::to_string_pretty(&state)?)?;
        Ok(done)
    }

    /// Keys do not belong where git could take them along.
    pub fn outside_of_git(&self) -> Result<()> {
        let bare = |d: &Path| d.join("HEAD").is_file() && d.join("objects").is_dir() && d.join("refs").is_dir();
        match self.dir.ancestors().find(|d| d.join(".git").exists() || bare(d)) {
            None => Ok(()),
            Some(d) => Err(unsafe_storage(
                &self.dir,
                &format!("it is inside the git repository {}: set XDG_STATE_HOME to a folder outside", d.display()),
            )),
        }
    }

    // ---- the viewers that run, and which of them holds the connection ----

    /// Say that this process serves `v.root`, for as long as what is returned lives.
    pub fn register(&self, v: &Viewer) -> Result<Held> {
        let _lock = self.locked()?;
        let dir = self.dir.join("viewers");
        self.make_dir(&dir)?;
        for old in std::fs::read_dir(&dir)?.flatten() {
            // whose process is gone
            if File::open(old.path()).is_ok_and(|f| flock(&f, libc::LOCK_SH | libc::LOCK_NB)) {
                let _ = std::fs::remove_file(old.path());
            }
        }
        let path = dir.join(format!("{}.json", auth::random_hex(8)?));
        let mut f = self.open(&path)?;
        flock(&f, libc::LOCK_EX);
        f.write_all(serde_json::to_string(v)?.as_bytes())?;
        Ok(Held { _file: f, path: Some(path) })
    }

    /// The repositories whose viewer runs now, each once: of several viewers (one in each worktree) every limit holds.
    pub fn viewers(&self) -> Vec<Viewer> {
        let Ok(all) = std::fs::read_dir(self.dir.join("viewers")) else { return vec![] };
        let running = all.flatten().filter_map(|e| {
            let mut f = File::open(e.path()).ok()?;
            let mut text = String::new();
            f.read_to_string(&mut text).ok()?;
            let runs = !flock(&f, libc::LOCK_SH | libc::LOCK_NB);
            runs.then(|| serde_json::from_str::<Viewer>(&text).ok()).flatten()
        });
        let mut found: Vec<Viewer> = vec![];
        for v in running {
            match found.iter_mut().find(|f| f.root == v.root) {
                Some(f) => (f.read_only, f.safe) = (f.read_only || v.read_only, f.safe || v.safe),
                None => found.push(v),
            }
        }
        found
    }

    /// Become the one viewer that holds the connection: two with one key would push each other out.
    pub fn take_link(&self) -> Option<Held> {
        let f = self.open(&self.dir.join("link")).ok()?;
        flock(&f, libc::LOCK_EX | libc::LOCK_NB).then(|| Held { _file: f, path: Some(self.dir.join("link.json")) })
    }

    pub fn show(&self, s: Shown) {
        if let Ok(text) = serde_json::to_string(&s) {
            let _ = self.replace(&self.dir.join("link.json"), &text);
        }
    }

    /// What the viewer that holds the connection says of it; `None`: there is none.
    pub fn shown(&self) -> Option<Shown> {
        let f = File::open(self.dir.join("link")).ok()?;
        if flock(&f, libc::LOCK_SH | libc::LOCK_NB) {
            return None;
        }
        let text = std::fs::read_to_string(self.dir.join("link.json")).ok();
        Some(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    }
}

/// How blindrelay asks. It cannot take an error for an answer, so what fails here is a refusal.
impl DeviceStore for Store {
    fn active(&self, key: &[u8; 32]) -> Option<DeviceInfo> {
        self.load().ok()?.device(key).map(Device::info)
    }

    /// The permission is the one the owner gave the code. When the code is gone (access was turned off meanwhile),
    /// nothing is kept, and the gate knows no such device.
    fn add(&self, new: NewDevice) -> DeviceInfo {
        let mut device = Device {
            id: blindrelay::keys::device_id(&new.key),
            key: new.key,
            name: new.name,
            kind: new.kind,
            allow: Allow::Read,
            revoked: false,
            paired: spruce_vcs_core::util::now(),
            grant: new.offer,
        };
        let info = device.info();
        let _ = self.update(|s| {
            let taken = s.offers.iter().position(|o| o.id == device.grant && o.secret.is_none());
            if let (true, Some(i)) = (s.enabled, taken) {
                device.allow = s.offers.remove(i).allow;
                s.devices.retain(|d| d.key != device.key);
                s.devices.push(device);
            }
            Ok(())
        });
        info
    }

    fn revoke(&self, id: &str) -> bool {
        let known = |s: &State| s.devices.iter().any(|d| d.id == id);
        // (the link calls it to end the sessions of a device that is revoked already)
        if self.load().is_ok_and(|s| s.devices.iter().all(|d| d.id != id || d.revoked)) {
            return self.load().is_ok_and(|s| known(&s));
        }
        let done = self.update(|s| {
            for d in s.devices.iter_mut().filter(|d| d.id == id) {
                d.revoked = true;
            }
            Ok(known(s))
        });
        done.unwrap_or(false)
    }

    fn put_offer(&self, offer: &str, secret: [u8; 32], expires: u64) {
        let (id, secret) = (offer.to_string(), Some(hex::encode(secret)));
        let _ = self.update(|s| {
            s.offers.push(Offer { id, secret, expires, allow: Allow::Read });
            Ok(())
        });
    }

    fn take_offer(&self, offer: &str, now: u64) -> Option<[u8; 32]> {
        let taken = self.update(|s| {
            let on = s.enabled;
            let o = s.offers.iter_mut().find(|o| on && o.id == offer && o.expires > now);
            Ok(o.and_then(|o| o.secret.take()))
        });
        hex::decode(taken.ok()??).ok()?.try_into().ok()
    }

    fn list(&self) -> Vec<DeviceInfo> {
        self.load().map(|s| s.devices.iter().map(Device::info).collect()).unwrap_or_default()
    }
}
