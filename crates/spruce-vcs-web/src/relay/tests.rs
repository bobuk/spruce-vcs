use super::store::{Shown, Viewer};
use super::*;
use blindrelay::devices::{DeviceStore, NewDevice};
use std::os::unix::fs::PermissionsExt;

struct Home(tempfile::TempDir);

impl Home {
    fn new(settings: &str) -> (Home, Store) {
        let t = tempfile::tempdir().unwrap();
        let store = Store::at(t.path());
        std::fs::write(store.config(), settings).unwrap();
        (Home(t), store)
    }
}

const SETTINGS: &str = "[relay]\nservice = \"relay.example.com\"\n";

#[test]
fn addresses_of_the_service() {
    for (set, is) in [
        ("relay.example.com", Some("wss://relay.example.com")),
        ("relay.example.com:8443", Some("wss://relay.example.com:8443")),
        ("wss://relay.example.com", Some("wss://relay.example.com")),
        ("ws://127.0.0.1:7373", Some("ws://127.0.0.1:7373")),
        ("ws://localhost:7373", Some("ws://localhost:7373")),
        ("ws://relay.example.com", None),
        ("ws://10.0.0.1", None),
        ("http://127.0.0.1", None),
        ("https://relay.example.com", None),
        ("relay.example.com/path", None),
        ("user:pass@relay.example.com", None),
        ("", None),
    ] {
        let (_home, store) = Home::new(&format!("[relay]\nservice = {set:?}\n"));
        assert_eq!(service(&store).ok().as_deref(), is, "{set}");
    }
    let (home, store) = Home::new("");
    let e = service(&store).unwrap_err();
    assert!(e.slug == "relay_no_service" && e.message.contains(&home.0.path().display().to_string()), "{}", e.message);
}

/// As the server of blindrelay asks when a device comes with a code.
fn pair_one(store: &Store, allow: Allow, key: u8) -> bool {
    let code = PairingCode::parse(PREFIX, &offer(store, allow).unwrap().code).unwrap();
    let now = chrono::Utc::now().timestamp() as u64;
    assert_eq!(store.take_offer(&code.offer_id(), now), Some(code.secret));
    assert_eq!(store.take_offer(&code.offer_id(), now), None, "once");
    let new = NewDevice { key: [key; 32], name: "Phone".into(), kind: "Test".into(), offer: code.offer_id() };
    store.add(new);
    store.active(&[key; 32]).is_some()
}

#[test]
fn codes_devices_and_permissions() {
    let (_home, store) = Home::new(SETTINGS);
    assert_eq!(offer(&store, Allow::Read).err().unwrap().slug, "relay_off");
    turn_on(&store).unwrap();
    let key = store.load().unwrap().key;
    assert!(pair_one(&store, Allow::Read, 1) && pair_one(&store, Allow::Act, 2));
    let allow = |k: u8| store.load().unwrap().device(&[k; 32]).map(|d| d.allow);
    assert_eq!([allow(1), allow(2), allow(3)], [Some(Allow::Read), Some(Allow::Act), None]);

    // too old
    let code = PairingCode::parse(PREFIX, &offer(&store, Allow::Read).unwrap().code).unwrap();
    let later = chrono::Utc::now().timestamp() as u64 + OFFER_TTL + 1;
    assert_eq!(store.take_offer(&code.offer_id(), later), None);

    // turned off between the code and the end of the pairing: nobody is let in
    let code = PairingCode::parse(PREFIX, &offer(&store, Allow::Act).unwrap().code).unwrap();
    assert!(store.take_offer(&code.offer_id(), 0).is_some());
    turn_off(&store).unwrap();
    store.add(NewDevice { key: [5; 32], name: "Late".into(), kind: "".into(), offer: code.offer_id() });
    assert!(store.active(&[1; 32]).is_none(), "off is off for all");
    turn_on(&store).unwrap();
    assert!(store.load().unwrap().offers.is_empty() && allow(5).is_none());
    assert_eq!(store.load().unwrap().key, key, "the devices know this computer by its key");

    let id = store.load().unwrap().devices[0].id.clone();
    take_away(&store, &id).unwrap();
    assert_eq!([allow(1), allow(2)], [None, Some(Allow::Act)]);
    turn_off(&store).unwrap();
    turn_on(&store).unwrap();
    assert_eq!(allow(1), None, "revoked stays revoked");
    // the same device with a new code
    assert!(pair_one(&store, Allow::Read, 2));
    assert_eq!(allow(2), Some(Allow::Read));
    assert_eq!(store.load().unwrap().devices.len(), 2);
}

#[test]
fn storage_is_for_the_owner_alone() {
    let (home, store) = Home::new(SETTINGS);
    turn_on(&store).unwrap();
    let state = store.dir().join("state.json");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(store.dir()), mode(&state)), (0o700, 0o600));
    let refused = |what: &str| {
        let e = store.load().err().unwrap_or_else(|| panic!("{what}"));
        assert_eq!(e.slug, "relay_unsafe_storage", "{what}");
        assert!(store.active(&[1; 32]).is_none() && turn_on(&store).is_err(), "{what}");
    };
    let set = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    set(&state, 0o640);
    refused("others read the file");
    set(&state, 0o600);
    set(store.dir(), 0o755);
    refused("others look into the folder");
    set(store.dir(), 0o700);
    assert!(store.load().unwrap().enabled);
    let text = std::fs::read_to_string(&state).unwrap();
    std::fs::write(&state, &text[..40]).unwrap();
    refused("damaged");
    assert!(!store.load().err().unwrap().message.contains(&text[10..20]));
    std::fs::remove_file(&state).unwrap();
    std::fs::write(home.0.path().join("elsewhere"), &text).unwrap();
    std::os::unix::fs::symlink(home.0.path().join("elsewhere"), &state).unwrap();
    refused("a link");
}

#[test]
fn one_viewer_holds_the_connection() {
    let (_home, store) = Home::new(SETTINGS);
    turn_on(&store).unwrap();
    assert!(store.shown().is_none() && store.viewers().is_empty());
    let link = store.take_link().unwrap();
    store.show(Shown { connected: true, problem: None });
    assert!(store.take_link().is_none());
    assert_eq!(store.shown(), Some(Shown { connected: true, problem: None }), "who did not get it breaks nothing");
    drop(link);
    assert!(store.shown().is_none() && store.take_link().is_some());

    let viewer = |r: &str| Viewer { root: r.into(), read_only: false, safe: false };
    let (a, _b) = (store.register(&viewer("/a")).unwrap(), store.register(&viewer("/b")).unwrap());
    assert_eq!(store.viewers().len(), 2);
    drop(a);
    assert_eq!(store.viewers()[0].root, Path::new("/b"));

    // one more in each of two other worktrees: what one of the three does not do is not done in this repository
    let _read_only = store.register(&Viewer { read_only: true, ..viewer("/b") }).unwrap();
    let _safe = store.register(&Viewer { safe: true, ..viewer("/b") }).unwrap();
    let all: Vec<_> = store.viewers().into_iter().map(|v| (v.root, v.read_only, v.safe)).collect();
    assert_eq!(all, [(PathBuf::from("/b"), true, true)]);
}

#[test]
fn the_picture_is_the_code() {
    let code = format!("{PREFIX}:{}", "Ab-_".repeat(30));
    let q = qr(&code).unwrap();
    let text = terminal_qr(&code, false).unwrap();
    let rows: Vec<Vec<char>> = text.lines().take_while(|l| !l.is_empty()).map(|l| l.chars().collect()).collect();
    for y in 0..q.size() {
        for x in 0..q.size() {
            let (col, row) = ((x + QUIET) as usize, (y + QUIET) as usize);
            let light = matches!((rows[row / 2][col], row % 2), ('█', _) | ('▀', 0) | ('▄', 1));
            assert_eq!(light, !q.get_module(x, y), "{x} {y}");
        }
    }
    assert!(qr(&"x".repeat(5000)).is_err());
}
