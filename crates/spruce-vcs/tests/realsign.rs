//! `spruce verify` and real signatures: who signed a landing, by keys that `ssh-keygen` and `gpg` made and check here, and
//! which policy it is judged by. `ssh-keygen` and `gpg` have to be installed: without them these tests fail.

mod common;
use common::*;
use spruce_vcs_core::signature::{self, Found, Keys};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

const MISSING_TOOLS: &str = "the tests of signatures need ssh-keygen (OpenSSH 8.2+) and gpg (GnuPG 2.1+) in PATH";

const ANN: &str = "Ann <ann@example.com>";
const BOB: &str = "Bob <bob@example.com>";
/// Listed without a key.
const EVE: &str = "Eve <eve@example.com>";
const PEOPLE: &str = ".spruce/people.toml";
const ACCEPTS: &str = ".spruce/verify.toml";

/// What a landing is signed with.
#[derive(Clone, Copy, Debug)]
enum By {
    Nobody,
    /// The SSH key of this name, made when it is first used.
    Ssh(&'static str),
    /// The OpenPGP key of this name.
    Gpg(&'static str),
}
use By::{Gpg, Nobody, Ssh};

/// Signs in a home of its own, which has the private keys and gpg's agent; `verify` never sees it.
struct Signer {
    env: Env,
    home: PathBuf,
    keys: RefCell<HashMap<String, String>>,
}

impl Drop for Signer {
    fn drop(&mut self) {
        let _ = self.cmd("gpgconf", &["--kill", "gpg-agent"]).output();
    }
}

impl Signer {
    fn new() -> Signer {
        let env = Env::new();
        let home = env.root.join("k");
        std::fs::create_dir(&home).unwrap();
        let s = Signer { env, home, keys: Default::default() };
        private(&s.home);
        s
    }

    fn cmd(&self, program: &str, args: &[&str]) -> Command {
        let mut c = self.env.cmd(program, &self.home, args);
        c.env("GNUPGHOME", &self.home).env("LC_ALL", "C");
        c
    }

    fn run(&self, program: &str, args: &[&str]) -> String {
        let o = self.cmd(program, args).output().unwrap_or_else(|e| panic!("{program}: {e}: {MISSING_TOOLS}"));
        assert!(o.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// The full fingerprint of the key, as people.toml wants it.
    fn print(&self, by: By) -> String {
        let id = format!("{by:?}");
        if let Some(k) = self.keys.borrow().get(&id) {
            return k.clone();
        }
        let print = match by {
            Nobody => panic!("no key"),
            Ssh(name) => {
                self.run("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", name]);
                let line = self.run("ssh-keygen", &["-l", "-f", &format!("{name}.pub")]);
                line.split(' ').nth(1).unwrap().to_string()
            }
            Gpg(name) => {
                let uid = format!("{name} <{name}@keys.example>");
                self.run("gpg", &["--batch", "--passphrase", "", "--quick-gen-key", &uid, "ed25519", "sign", "never"]);
                self.fingerprints(name)[0].clone()
            }
        };
        self.keys.borrow_mut().insert(id, print.clone());
        print
    }

    /// Of the OpenPGP key and its subkeys.
    fn fingerprints(&self, name: &str) -> Vec<String> {
        let list = self.run("gpg", &["--batch", "--with-colons", "--list-keys", &format!("{name}@keys.example")]);
        list.lines().filter_map(|l| l.strip_prefix("fpr:")).map(|l| l.trim_matches(':').to_string()).collect()
    }

    fn public(&self, name: &str) -> String {
        self.run("gpg", &["--batch", "--armor", "--export", &format!("{name}@keys.example")])
    }

    /// The git options that sign with this key.
    fn options(&self, by: By) -> Vec<String> {
        let print = if let Nobody = by { String::new() } else { self.print(by) };
        let (format, key) = match by {
            Nobody => return vec![],
            Ssh(name) => ("ssh", self.home.join(name).to_string_lossy().into_owned()),
            Gpg(_) => ("openpgp", format!("{print}!")),
        };
        vec!["-c".into(), format!("gpg.format={format}"), "-c".into(), format!("user.signingkey={key}")]
    }
}

fn private(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// An entry of people.toml.
fn entry(who: &str, key: Option<&str>, more: &str) -> String {
    let (name, email) = who.trim_end_matches('>').split_once(" <").unwrap();
    let key = key.map(|k| format!("signing_key = \"{k}\"\n")).unwrap_or_default();
    format!("[[people]]\nname = \"{name}\"\nemail = \"{email}\"\n{key}{more}\n")
}

/// `spruce verify`, said twice: `--json` and for people.
struct Verdict {
    code: i32,
    json: Value,
    text: String,
}

impl Verdict {
    fn of(&self, sha: &str) -> &Value {
        let all = self.json["landings"].as_array().unwrap_or_else(|| panic!("no landings: {:#}", self.json));
        all.iter().find(|l| l["commit"] == sha).unwrap_or_else(|| panic!("{sha} is not checked: {:#}", self.json))
    }

    fn kinds(&self, sha: &str) -> Vec<&str> {
        self.of(sha)["violations"].as_array().unwrap().iter().map(|v| v["kind"].as_str().unwrap()).collect()
    }

    fn status(&self, sha: &str) -> &str {
        self.of(sha)["signature"]["status"].as_str().unwrap()
    }

    /// The landing has this status, and these violations and no others, in the JSON and in the text.
    #[track_caller]
    fn is(&self, sha: &str, status: &str, kinds: &[&str]) {
        let l = self.of(sha);
        assert_eq!((self.status(sha), &self.kinds(sha)[..]), (status, kinds), "{l:#}");
        let s = &l["signature"];
        assert_eq!(s["authenticated"], status == "verified", "{s:#}");
        assert_eq!(s["required"], status != "not_authenticated", "{s:#}");
        let line = self.text.lines().find(|t| t.contains(&sha[..10]) && t.contains(" landed by ")).unwrap();
        assert!(line.starts_with(if kinds.is_empty() { "ok " } else { "!! " }), "{line}");
        if !s["participant"].is_null() {
            assert!(line.contains(&format!("[signature: {status}")), "{line}");
        }
        for k in kinds {
            assert!(self.text.contains(&format!("     {k}: ")), "{}", self.text);
        }
        if status != "not_authenticated" && status != "verified" {
            assert_eq!(kinds.last(), Some(&format!("signature_{status}").as_str()));
        }
    }

    fn warnings(&self) -> Vec<(&str, &str)> {
        let all = self.json["warnings"].as_array().unwrap().iter();
        all.map(|w| (w["kind"].as_str().unwrap(), w["commit"].as_str().unwrap())).collect()
    }

    /// An error instead of a verdict: this exit code and `error.kind`, and no landings.
    #[track_caller]
    fn fails(&self, code: i32, kind: &str) {
        assert_eq!((self.code, self.json["error"]["kind"].as_str()), (code, Some(kind)), "{:#}", self.json);
        assert!(self.json["landings"].is_null() && self.text.contains("error: "), "{:#}", self.json);
    }
}

struct World {
    signer: Signer,
    /// The repository and what `verify` runs with: gpg knows public keys only.
    env: Env,
    dir: PathBuf,
    gnupg: PathBuf,
    count: Cell<u32>,
}

impl World {
    /// A new project with these files at its first commit, which is not a spruce landing.
    fn new(files: &[(&str, &str)]) -> World {
        let env = Env::new();
        let (dir, gnupg) = (env.root.join("app"), env.root.join("g"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir(&gnupg).unwrap();
        private(&gnupg);
        put(&dir, files);
        env.ok(&dir, &["init", "--local-main"]);
        World { signer: Signer::new(), env, dir, gnupg, count: Cell::new(0) }
    }

    /// `World::new` where Ann signs with the SSH key "ann", Bob with the OpenPGP key "bob", and Eve with none.
    fn three() -> World {
        let w = World::new(&[]);
        let policy = w.three_people();
        w.at_the_boundary(&[(PEOPLE, &policy)]);
        w.knows("bob");
        w
    }

    fn three_people(&self) -> String {
        let key = |by| Some(self.signer.print(by));
        entry(ANN, key(Ssh("ann")).as_deref(), "") + &entry(BOB, key(Gpg("bob")).as_deref(), "") + &entry(EVE, None, "")
    }

    /// The verifier gets the public key of this OpenPGP key.
    fn knows(&self, name: &str) {
        self.signer.print(Gpg(name.to_string().leak()));
        self.import(&self.signer.public(name));
    }

    fn import(&self, armored: &str) {
        let file = self.env.root.join("public.asc");
        std::fs::write(&file, armored).unwrap();
        let o = self.env.cmd("gpg", &self.dir, &["--batch", "--import", file.to_str().unwrap()]);
        let mut o = o;
        assert!(o.env("GNUPGHOME", &self.gnupg).output().expect(MISSING_TOOLS).status.success());
    }

    /// These files on main with plain git, before any spruce landing.
    fn at_the_boundary(&self, files: &[(&str, &str)]) -> String {
        self.commit(files, "Before spruce", EVE, Nobody, &[])
    }

    /// The tree of main with these files changed (`""`: the file goes).
    fn tree(&self, files: &[(&str, &str)]) -> String {
        self.env.git(&self.dir, &["switch", "-q", "--detach", "main"]);
        self.env.git(&self.dir, &["reset", "-q", "--hard"]);
        put(&self.dir, files);
        self.env.git(&self.dir, &["add", "-A"]);
        self.env.git(&self.dir, &["write-tree"])
    }

    /// A commit on main made with git alone. `env`: more for git, such as dates.
    fn commit(&self, files: &[(&str, &str)], message: &str, who: &str, by: By, env: &[(&str, &str)]) -> String {
        let sha = self.object(&self.tree(files), message, who, by, env);
        self.to_main(&sha);
        sha
    }

    fn object(&self, tree: &str, message: &str, who: &str, by: By, env: &[(&str, &str)]) -> String {
        let (name, email) = who.trim_end_matches('>').split_once(" <").unwrap();
        let mut args = self.signer.options(by);
        args.extend(["commit-tree", tree, "-p", "main", "-m", message].map(String::from));
        if !matches!(by, Nobody) {
            args.push("-S".into());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut c = self.signer.cmd("git", &args);
        c.current_dir(&self.dir).envs(env.iter().copied());
        for k in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{k}_NAME"), name).env(format!("GIT_{k}_EMAIL"), email);
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn to_main(&self, sha: &str) {
        self.env.git(&self.dir, &["update-ref", "refs/heads/main", sha]);
    }

    /// A spruce landing with everything it has, by a program that signs: a task adopted, its trailers, its record.
    fn land_as(&self, who: &str, by: By, files: &[(&str, &str)], more: &str, env: &[(&str, &str)]) -> String {
        let n = self.count.get() + 1;
        self.count.set(n);
        let (name, text) = (format!("t{n}"), format!("{n}\n"));
        let files = if files.is_empty() { &[("a.txt", text.as_str())][..] } else { files };
        let tree = self.tree(files);
        let head = self.object(&tree, "wip", who, Nobody, &[]);
        self.env.git(&self.dir, &["branch", &name, &head]);
        self.env.ok(&self.dir, &["branch", "adopt", &name, "--desc", &format!("Task {name}")]);
        let t = self.env.ok(&self.dir, &["branch", "trailers", &name, "--by", who]);
        let message = format!("Task {name}\n\n{}\n{more}", t["trailers"].as_str().unwrap().trim_end());
        let sha = self.object(&tree, message.trim_end(), who, by, env);
        self.to_main(&sha);
        self.env.ok(&self.dir, &["branch", "merged", &name, "--commit", &sha, "--by", who]);
        sha
    }

    fn land(&self, who: &str, by: By, files: &[(&str, &str)]) -> String {
        self.land_as(who, by, files, "", &[])
    }

    /// The last commit of main again with something else in its message, and the signature it had.
    fn tamper(&self) -> String {
        let raw = self.env.git(&self.dir, &["cat-file", "commit", "main"]);
        let bad = raw.replacen("Task t", "Task T", 1);
        assert_ne!(raw, bad);
        let file = self.env.root.join("tampered");
        std::fs::write(&file, bad + "\n").unwrap();
        self.env.git(&self.dir, &["hash-object", "-t", "commit", "-w", file.to_str().unwrap()])
    }

    fn verify_with(&self, dir: &Path, env: &[(&str, &str)]) -> Verdict {
        let run = |args: &[&str]| {
            let mut c = self.env.cmd(env!("CARGO_BIN_EXE_spruce"), dir, args);
            c.env("GNUPGHOME", &self.gnupg).envs(env.iter().copied()).output().unwrap()
        };
        let (json, text) = (run(&["--json", "verify"]), run(&["verify"]));
        assert_eq!(json.status.code(), text.status.code(), "both say the same");
        Verdict {
            code: json.status.code().unwrap(),
            json: serde_json::from_slice(&json.stdout).unwrap(),
            text: format!("{}{}", String::from_utf8_lossy(&text.stdout), String::from_utf8_lossy(&text.stderr)),
        }
    }

    /// `spruce verify`: exit 1 exactly when there are violations that count.
    #[track_caller]
    fn verify(&self) -> Verdict {
        let v = self.verify_with(&self.dir, &[]);
        let counted = v.json["violations"].as_u64().unwrap_or_else(|| panic!("{:#}", v.json));
        assert_eq!((v.code, &v.json["ok"]), (i32::from(counted > 0), &json!(counted == 0)), "{:#}", v.json);
        v
    }

    /// A folder with git and nothing else of what is in PATH, and these scripts.
    fn path_with(&self, name: &str, scripts: &[(&str, &str)]) -> String {
        use std::os::unix::fs::PermissionsExt;
        let bin = self.env.root.join(name);
        std::fs::create_dir(&bin).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let git = std::env::split_paths(&path).map(|d| d.join("git")).find(|p| p.is_file()).unwrap();
        std::os::unix::fs::symlink(git, bin.join("git")).unwrap();
        for (program, text) in scripts {
            std::fs::write(bin.join(program), text).unwrap();
            std::fs::set_permissions(bin.join(program), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin.to_string_lossy().into_owned()
    }
}

fn put(dir: &Path, files: &[(&str, &str)]) {
    for (file, text) in files {
        let p = dir.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        match *text {
            "" => std::fs::remove_file(p).unwrap(),
            _ => std::fs::write(p, text).unwrap(),
        }
    }
}

fn accept(sha: &str) -> String {
    format!("[[accept]]\ncommit = \"{sha}\"\nreason = \"seen\"\n")
}

// ---- signatures

#[test]
fn ssh_signatures() {
    let w = World::three();
    let good = w.land(ANN, Ssh("ann"), &[]);
    let v = w.verify();
    v.is(&good, "verified", &[]);
    let s = &v.of(&good)["signature"];
    assert_eq!((&s["format"], &s["signer"]), (&json!("ssh"), &json!("personal")), "{s:#}");
    assert_eq!((&s["fingerprint"], &s["participant"]), (&json!(w.signer.print(Ssh("ann"))), &json!(ANN)));
    assert_eq!(v.code, 0);

    let unsigned = w.land(ANN, Nobody, &[]);
    let unknown = w.land(ANN, Ssh("other"), &[]);
    // the key of someone else who may land, of either kind, is not Ann's
    let bobs = w.land(ANN, Gpg("bob"), &[]);
    w.land(ANN, Ssh("ann"), &[]);
    let bad = w.tamper();
    w.to_main(&bad);
    let v = w.verify();
    v.is(&good, "verified", &[]);
    v.is(&unsigned, "missing", &["signature_missing"]);
    v.is(&unknown, "wrong_key", &["signature_wrong_key"]);
    assert_eq!(v.of(&unknown)["signature"]["fingerprint"], w.signer.print(Ssh("other")).as_str());
    v.is(&bobs, "wrong_key", &["signature_wrong_key"]);
    v.is(&bad, "invalid", &["meta_other_commit", "signature_invalid"]);
    assert_eq!((v.code, v.json["error"]["kind"].as_str()), (1, Some("violations")));

    // nothing to verify with, or a program too old for it: not a pass, and not «invalid» either
    let old = "#!/bin/sh\necho 'unknown option -- Y' >&2\necho 'usage: ssh-keygen [-q]' >&2\nexit 1\n";
    for path in [w.path_with("none", &[]), w.path_with("old", &[("ssh-keygen", old)])] {
        let v = w.verify_with(&w.dir, &[("PATH", &path)]);
        assert_eq!(v.code, 1);
        v.is(&good, "unavailable", &["signature_unavailable"]);
        v.is(&unsigned, "missing", &["signature_missing"]);
    }
}

#[test]
fn openpgp_signatures() {
    let w = World::three();
    let good = w.land(BOB, Gpg("bob"), &[]);
    let v = w.verify();
    v.is(&good, "verified", &[]);
    let s = &v.of(&good)["signature"];
    assert_eq!((&s["format"], &s["fingerprint"]), (&json!("openpgp"), &json!(w.signer.print(Gpg("bob")))), "{s:#}");

    let unsigned = w.land(BOB, Nobody, &[]);
    let anns = w.land(BOB, Ssh("ann"), &[]);
    let stranger = w.land(BOB, Gpg("stranger"), &[]);
    w.land(BOB, Gpg("bob"), &[]);
    let bad = w.tamper();
    w.to_main(&bad);
    let v = w.verify();
    v.is(&good, "verified", &[]);
    v.is(&unsigned, "missing", &["signature_missing"]);
    v.is(&anns, "wrong_key", &["signature_wrong_key"]);
    // no public key: nobody can tell, until there is one
    v.is(&stranger, "unavailable", &["signature_unavailable"]);
    let why = v.of(&stranger)["signature"]["message"].as_str().unwrap();
    assert!(why.contains("no public key") && why.contains(&w.signer.print(Gpg("stranger"))), "{why}");
    v.is(&bad, "invalid", &["meta_other_commit", "signature_invalid"]);
    w.knows("stranger");
    w.verify().is(&stranger, "wrong_key", &["signature_wrong_key"]);

    let path = w.path_with("none", &[]);
    let v = w.verify_with(&w.dir, &[("PATH", &path)]);
    v.is(&good, "unavailable", &["signature_unavailable"]);
    assert_eq!(v.code, 1);
}

#[test]
fn a_subkey_signs_for_its_main_key_and_expiry_is_the_policys() {
    let w = World::three();
    let main = w.signer.print(Gpg("carol"));
    w.signer.run("gpg", &["--batch", "--passphrase", "", "--quick-add-key", &main, "ed25519", "sign", "never"]);
    let sub = w.signer.fingerprints("carol")[1].clone();
    // git signs with exactly the key it is told
    w.signer.keys.borrow_mut().insert("Gpg(\"carol-sub\")".into(), sub.clone());
    w.knows("carol");
    let carol = |key: &str| w.three_people() + &entry("Carol <carol@example.com>", Some(key), "");
    let who = "Carol <carol@example.com>";
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &carol(&main.to_lowercase()))]);
    let by_sub = w.land(who, Gpg("carol-sub"), &[]);
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &carol(&sub))]);
    let still = w.land(who, Gpg("carol-sub"), &[]);
    let by_main = w.land(who, Gpg("carol"), &[]);
    // the key expires in the keyring: what decides is the policy
    w.signer.run("gpg", &["--batch", "--passphrase", "", "--quick-set-expire", &main, "seconds=1"]);
    w.signer.run("gpg", &["--batch", "--passphrase", "", "--quick-set-expire", &main, "seconds=1", "*"]);
    std::thread::sleep(std::time::Duration::from_millis(2100));
    w.knows("carol");
    let v = w.verify();
    v.is(&by_sub, "verified", &[]);
    v.is(&still, "verified", &[]);
    v.is(&by_main, "wrong_key", &["signature_wrong_key"]);
}

#[test]
fn every_kind_of_lander_needs_its_key_and_keeps_its_rules() {
    let w = World::new(&[]);
    let key = |by| w.signer.print(by);
    let for_ann = "on_behalf_of = \"ann@example.com\"\n";
    let (queue, lost) = ("Queue <queue@example.com>", "Lost <lost@example.com>");
    let claude = "Claude <claude@agents.example>";
    let people = entry(ANN, Some(&key(Ssh("ann"))), "")
        + &entry(EVE, None, "")
        + &entry(queue, Some(&key(Ssh("queue"))), &format!("role = \"external_agent\"\n{for_ann}"))
        + &entry(lost, Some(&key(Ssh("lost"))), "role = \"external_agent\"\n")
        + &entry(claude, Some(&key(Ssh("claude"))), &format!("role = \"agent\"\n{for_ann}"));
    w.at_the_boundary(&[(PEOPLE, &people)]);
    let via = |sponsor: &str| format!("Spruce-Landed-Via: agent\nSpruce-Sponsor: {sponsor}\n");
    let agent = |by, sponsor: &str| w.land_as(claude, by, &[], &via(sponsor), &[]);

    let q = w.land(queue, Ssh("queue"), &[]);
    let a = agent(Ssh("claude"), ANN);
    let e = w.land(EVE, Nobody, &[]);
    let v = w.verify();
    v.is(&q, "verified", &[]);
    v.is(&a, "verified", &[]);
    assert_eq!((&v.of(&q)["on_behalf_of"], &v.of(&a)["on_behalf_of"]), (&json!(ANN), &json!(ANN)));
    // no key: admitted as before, and said so
    v.is(&e, "not_authenticated", &[]);
    assert!(v.of(&e)["signature"]["message"].as_str().unwrap().contains("not authenticated by a personal signature"));
    assert!(v.text.contains("(1 landing(s) not_authenticated: the lander has no signing_key"), "{}", v.text);

    // the sponsor's signature is not the program's, nor the agent's; and a good one excuses nothing else
    let q = w.land(queue, Ssh("ann"), &[]);
    let a = agent(Ssh("ann"), ANN);
    let other = agent(Ssh("claude"), EVE);
    let plain = w.land(claude, Ssh("claude"), &[]);
    let l = w.land(lost, Ssh("lost"), &[]);
    let stranger = w.land("Mallory <mallory@example.com>", Ssh("ann"), &[]);
    let no_trailers = w.commit(&[("b.txt", "b\n")], "By hand", ANN, Ssh("ann"), &[]);
    // whose name it has counts, also where the address is another
    let renamed = w.land("Ann <ann@elsewhere.example>", Ssh("other"), &[]);
    let v = w.verify();
    v.is(&q, "wrong_key", &["signature_wrong_key"]);
    v.is(&a, "wrong_key", &["signature_wrong_key"]);
    v.is(&other, "verified", &["no_sponsor"]);
    v.is(&plain, "verified", &["agent_landed"]);
    v.is(&l, "verified", &["no_sponsor"]);
    v.is(&stranger, "not_authenticated", &["unknown_lander"]);
    v.is(&no_trailers, "verified", &["no_trailers"]);
    v.is(&renamed, "wrong_key", &["signature_wrong_key"]);
}

// ---- GitHub

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/realsign").join(name)).unwrap()
}

/// GitHub's key since 2024, of the fixture.
const WEB_FLOW: &str = "968479A1AFF927E37D1A566BB5690EEEBB952194";
const GITHUB: &str = "GitHub <noreply@github.com>";

fn github(key: &str) -> String {
    format!("[github]\nsigning_keys = [\"{key}\"]\n")
}

#[test]
fn a_real_commit_of_a_pull_request_that_github_signed() {
    let w = World::new(&[]);
    let raw = fixture("github-pr.commit");
    let file = w.env.root.join("commit");
    std::fs::write(&file, &raw).unwrap();
    let id = w.env.git(&w.dir, &["hash-object", "-t", "commit", file.to_str().unwrap()]);
    assert_eq!(id, "42a046da7fe9df4edeae1aa50ece178da2ed1ff1", "the bytes GitHub made");
    let env = [("GNUPGHOME".to_string(), w.gnupg.to_string_lossy().into_owned())];
    let check = |raw: &[u8]| signature::verify_commit(raw, false, &env).unwrap();
    assert!(matches!(check(&raw), Found::Unavailable { .. }), "no public key yet");
    w.import(&String::from_utf8(fixture("web-flow.asc")).unwrap());
    let found = check(&raw);
    assert!(matches!(&found, Found::Good { fingerprints, .. } if *fingerprints == [WEB_FLOW]), "{found:?}");
    let text = String::from_utf8(raw).unwrap();
    assert!(text.contains(&format!("committer {GITHUB} ")));
    let bad = check(text.replace("Bump", "Dump").as_bytes());
    assert!(matches!(bad, Found::Invalid { .. }), "{bad:?}");

    let judge = |people: &str, who: &str, found: Found| {
        let list = spruce_vcs_core::people::People::parse(people).unwrap();
        signature::judge(list.find(who, None), &Keys::parse(people, "f").unwrap(), || Ok(found)).unwrap()
    };
    // GitHub, by a key the policy names; not by its name and address, and not for a key that is somebody's own
    let s = judge(&(entry(GITHUB, None, "") + &github(WEB_FLOW)), GITHUB, found.clone());
    assert_eq!((s.status.as_str(), s.signer.as_deref()), ("not_authenticated", Some("github")));
    assert_eq!(s.fingerprint.as_deref(), Some(WEB_FLOW));
    assert!(!s.authenticated && s.message.contains("signed by GitHub"), "{}", s.message);
    let s = judge(&entry(GITHUB, None, ""), GITHUB, found.clone());
    assert_eq!((s.status.as_str(), s.signer), ("not_authenticated", None));
    let ann = entry(ANN, Some(&w.signer.print(Ssh("ann"))), "") + &github(WEB_FLOW);
    let s = judge(&ann, ANN, found.clone());
    assert_eq!((s.status.as_str(), s.signer.as_deref(), s.authenticated), ("wrong_key", Some("github"), false));
    let s = judge(&(entry(GITHUB, None, "") + &github(WEB_FLOW)), GITHUB, bad);
    assert_eq!((s.status.as_str(), s.signer), ("not_authenticated", None));
}

#[test]
fn github_is_told_by_its_key_and_is_nobodys_own() {
    // (the key "hub" stands for GitHub's: a history that ends in a commit GitHub signed cannot be made here)
    let w = World::new(&[]);
    let hub = w.signer.print(Gpg("hub"));
    let people = |ann: Option<&str>| entry(ANN, ann, "") + &entry(GITHUB, None, "") + &github(&hub);
    w.at_the_boundary(&[(PEOPLE, &people(None))]);
    w.knows("hub");
    let merged = w.land(GITHUB, Gpg("hub"), &[]);
    let for_ann = w.land(ANN, Gpg("hub"), &[]);
    let named = w.land(GITHUB, Nobody, &[]);
    let other = w.land(GITHUB, Ssh("other"), &[]);
    let v = w.verify();
    for (sha, signer) in
        [(&merged, json!("github")), (&for_ann, json!("github")), (&named, json!(null)), (&other, json!(null))]
    {
        v.is(sha, "not_authenticated", &[]);
        assert_eq!(v.of(sha)["signature"]["signer"], signer);
        let line = v.text.lines().find(|l| l.contains(&sha[..10])).unwrap();
        assert_eq!(line.contains("[signature: not_authenticated, signed by GitHub]"), signer == "github", "{line}");
    }
    // admission is as before: a name nobody lists
    let stranger = w.land("Zed <zed@example.com>", Gpg("hub"), &[]);
    let v = w.verify();
    v.is(&stranger, "not_authenticated", &["unknown_lander"]);
    assert_eq!(v.of(&stranger)["signature"]["signer"], "github");
    // someone with a key of their own has to use it
    let key = w.signer.print(Ssh("ann"));
    w.land(ANN, Nobody, &[(PEOPLE, &people(Some(&key)))]);
    let for_ann = w.land(ANN, Gpg("hub"), &[]);
    let v = w.verify();
    v.is(&for_ann, "wrong_key", &["signature_wrong_key"]);
    assert_eq!(v.of(&for_ann)["signature"]["signer"], "github");
    // nor can the policy make GitHub's key somebody's
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &people(Some(&hub)))]);
    w.verify_with(&w.dir, &[]).fails(2, "bad_people");
}

// ---- the policy through time

/// What docs/teamwork.md says of replacing and revoking keys, done line by line.
#[test]
fn the_keys_change_as_the_table_of_the_page_says() {
    let w = World::new(&[]);
    let key = |k: &str| match k {
        "A" => w.signer.print(Ssh("a")),
        "B" => w.signer.print(Gpg("b")),
        "C" => w.signer.print(Ssh("c")),
        "revoked" => k.to_string(),
        _ => panic!("{k}"),
    };
    let people = |ann: &str| entry(ANN, Some(&key(ann)), "") + &entry(BOB, Some(&w.signer.print(Ssh("bob"))), "");
    w.at_the_boundary(&[(PEOPLE, &people("A"))]);
    w.knows("b");
    let mut rows = vec![];
    for row in documented("docs/teamwork.md", "rotation").lines().skip(2) {
        let cells: Vec<&str> = row.trim_matches('|').split('|').map(|c| c.trim().trim_matches('`')).collect();
        let [who, ann, by, status] = cells[..] else { panic!("{row}") };
        let who = if who == "Ann" { ANN } else { BOB };
        let by = match by {
            "A" => Ssh("a"),
            "B" => Gpg("b"),
            "C" => Ssh("c"),
            _ => Ssh("bob"),
        };
        let n = rows.len();
        let policy = format!("# {n}\n{}", people(ann));
        // dates say nothing: each landing claims to be older than the one before it
        let date = format!("{} +0000", 1_700_000_000 - 1000 * n);
        let env = [("GIT_COMMITTER_DATE", date.as_str()), ("GIT_AUTHOR_DATE", &date)];
        rows.push((w.land_as(who, by, &[(PEOPLE, &policy)], "", &env), status.to_string()));
    }
    assert_eq!(rows.len(), 10);
    // all at once at the end: what comes later changes nothing of what was
    let v = w.verify();
    for (sha, status) in &rows {
        let kind = format!("signature_{status}");
        let kinds = [kind.as_str()];
        v.is(sha, status, if status == "verified" { &[] } else { &kinds });
        assert_eq!(v.of(sha)["policy_change"]["trusted"], status == "verified", "{:#}", v.of(sha));
    }
    // judged by the change before it that counted
    assert_eq!(v.of(&rows[3].0)["judged_by"], rows[2].0.as_str());
    assert_eq!(v.of(&rows[7].0)["judged_by"], rows[5].0.as_str());
    // newest first, as ever
    let order: Vec<&str> =
        v.json["landings"].as_array().unwrap().iter().map(|l| l["commit"].as_str().unwrap()).collect();
    let mut want: Vec<&str> = rows.iter().map(|(sha, _)| sha.as_str()).collect();
    want.reverse();
    assert_eq!(order, want);
}

#[test]
fn a_change_that_did_not_pass_counts_for_nothing() {
    let w = World::three();
    let ann = |w: &World| w.land(ANN, Ssh("ann"), &[]);
    let first = ann(&w);
    let mallory = "Mallory <mallory@example.com>";
    let evil = w.signer.print(Ssh("evil"));

    // Ann's key becomes another, signed with that one; the next landing uses it
    let swapped = w.three_people().replace(&w.signer.print(Ssh("ann")), &evil) + &entry(mallory, Some(&evil), "");
    let own_key = w.land(ANN, Ssh("evil"), &[(PEOPLE, &swapped)]);
    let next = w.land(ANN, Ssh("evil"), &[]);
    let guest = w.land(mallory, Ssh("evil"), &[]);
    // exceptions for them, brought by the same hand; and the policy gone altogether
    let excuse = w.land(ANN, Ssh("evil"), &[(ACCEPTS, &(accept(&own_key) + &accept(&next)))]);
    let gone = w.land(ANN, Nobody, &[(PEOPLE, "")]);
    let after = w.land(ANN, Nobody, &[]);
    let good = ann(&w);
    let v = w.verify();
    v.is(&first, "verified", &[]);
    v.is(&own_key, "wrong_key", &["signature_wrong_key"]);
    v.is(&next, "wrong_key", &["signature_wrong_key"]);
    v.is(&guest, "not_authenticated", &["unknown_lander"]);
    v.is(&excuse, "wrong_key", &["signature_wrong_key"]);
    v.is(&gone, "missing", &["signature_missing"]);
    v.is(&after, "missing", &["signature_missing"]);
    v.is(&good, "verified", &[]);
    assert_eq!((&v.json["accepted"], &v.json["people_file"]), (&json!(0), &json!(PEOPLE)));
    assert_eq!(v.warnings(), [("policy_not_trusted", gone.as_str()), ("policy_not_trusted", excuse.as_str())]);
    assert!(v.text.contains("     the change of .spruce/people.toml does not count\n"), "{}", v.text);
    assert!(v.text.contains("(policy_not_trusted)"), "{}", v.text);
    let judged = v.of(&good)["judged_by"].clone();
    assert_eq!(judged, v.of(&first)["judged_by"], "the last trusted one");

    // Ann accepts all of it, and nothing else: the exceptions count, but make nobody's policy the one in force
    let all: String = [&own_key, &next, &guest, &excuse, &gone, &after].map(|s| accept(s)).concat();
    w.land(ANN, Ssh("ann"), &[(ACCEPTS, &all)]);
    let still = w.land(ANN, Ssh("evil"), &[]);
    let v = w.verify();
    v.is(&still, "wrong_key", &["signature_wrong_key"]);
    assert_eq!((&v.json["violations"], &v.json["accepted"]), (&json!(1), &json!(6)));
    assert_eq!(v.warnings(), [("policy_not_trusted", gone.as_str())]);
    // a landing that passes puts the file right
    let policy = w.three_people();
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &policy), (ACCEPTS, &(all + &accept(&still)))]);
    let v = w.verify();
    assert_eq!((v.code, v.warnings()), (0, vec![]), "{}", v.text);
}

#[test]
fn a_change_with_plain_git_does_not_count_and_a_lost_record_does_not_undo_one() {
    let w = World::three();
    w.land(EVE, Nobody, &[]);
    // signed by Ann herself, but not a landing
    let mallory = entry("Mallory <mallory@example.com>", None, "");
    let plain = w.commit(&[(PEOPLE, &(w.three_people() + &mallory))], "By hand", ANN, Ssh("ann"), &[]);
    let guest = w.land("Mallory <mallory@example.com>", Nobody, &[]);
    let v = w.verify();
    v.is(&plain, "verified", &["no_trailers"]);
    v.is(&guest, "not_authenticated", &["unknown_lander"]);
    // Ann's key is revoked; then the record of that landing is deleted, as anyone who can push may
    let revoked = w.three_people().replace(&w.signer.print(Ssh("ann")), "revoked");
    let sha = w.land(BOB, Gpg("bob"), &[(PEOPLE, &revoked)]);
    let task = w.verify().of(&sha)["branch"].as_str().unwrap().to_string();
    w.env.git(&w.dir, &["update-ref", "-d", &format!("refs/spruce/branches/{task}")]);
    let ann = w.land(ANN, Ssh("ann"), &[]);
    let v = w.verify();
    v.is(&sha, "verified", &["no_meta"]);
    assert_eq!(v.of(&sha)["policy_change"], json!({ "files": [PEOPLE], "trusted": true }));
    v.is(&ann, "revoked", &["signature_revoked"]);
}

/// The report is made from what git prints of each commit; nothing in a message may look like the end of one.
#[test]
fn no_message_hides_a_commit() {
    let w = World::three();
    w.land(ANN, Ssh("ann"), &[]);
    let mallory = "Mallory <mallory@example.com>";
    let evil = w.three_people() + &entry(mallory, None, "");
    let mut hidden = vec![];
    for (n, title) in
        ["a\u{1e}b\u{1f}c", "\u{1e}", "x\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}\u{1f}"]
            .iter()
            .enumerate()
    {
        let policy = format!("# {n}\n{evil}");
        hidden.push(w.commit(&[(PEOPLE, &policy)], title, ANN, Nobody, &[]));
    }
    let next = w.land(ANN, Ssh("ann"), &[]);
    let guest = w.land(mallory, Nobody, &[]);
    let v = w.verify();
    for sha in &hidden {
        assert_eq!(v.kinds(sha), ["no_trailers", "signature_missing"]);
    }
    v.is(&next, "verified", &[]);
    assert_eq!(v.of(&next)["policy_change"], json!(null), "it changed nothing itself");
    v.is(&guest, "not_authenticated", &["unknown_lander"]);
}

/// A repository with SHA-256 ids keeps the signature in another header.
#[test]
fn sha256_repositories() {
    let w = World::three();
    let dir = w.env.root.join("sha256");
    w.env.git(&w.env.root, &["init", "-q", "--object-format=sha256", "sha256"]);
    let env = [("GNUPGHOME".to_string(), w.gnupg.to_string_lossy().into_owned())];
    for by in [Ssh("ann"), Gpg("bob")] {
        let mut args = w.signer.options(by);
        args.extend(["commit", "-q", "-S", "--allow-empty", "-m", "Signed"].map(String::from));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert!(w.signer.cmd("git", &args).current_dir(&dir).status().unwrap().success());
        let raw = w.env.cmd("git", &dir, &["cat-file", "commit", "HEAD"]).output().unwrap().stdout;
        let found = signature::verify_commit(&raw, true, &env).unwrap();
        let print = w.signer.print(by);
        assert!(matches!(&found, Found::Good { fingerprints, .. } if *fingerprints == [print.as_str()]), "{found:?}");
        assert_eq!(signature::verify_commit(&raw, false, &env).unwrap(), Found::Missing);
    }
}

#[test]
fn neither_the_worktree_nor_this_clones_replacements_count() {
    let w = World::three();
    let bad = w.land(ANN, Ssh("evil"), &[]);
    let same = |v: Verdict| {
        v.is(&bad, "wrong_key", &["signature_wrong_key"]);
        assert_eq!(v.json["accepted"], 0);
    };
    let swapped = w.three_people().replace(&w.signer.print(Ssh("ann")), &w.signer.print(Ssh("evil")));
    put(&w.dir, &[(PEOPLE, &swapped), (ACCEPTS, &accept(&bad))]);
    same(w.verify());
    w.env.git(&w.dir, &["add", "-A"]);
    same(w.verify());
    // main has its files: the local ones are not read
    put(&w.dir.join(".git/spruce"), &[("people.toml", "not toml")]);
    same(w.verify());
    // `git replace`: another commit is shown in place of this one
    let tree = w.env.git(&w.dir, &["rev-parse", "main^{tree}"]);
    w.env.git(&w.dir, &["reset", "-q", "--hard"]);
    let message = w.env.git(&w.dir, &["log", "-1", "--format=%B", "main"]);
    let parent = w.env.git(&w.dir, &["rev-parse", "main~1"]);
    w.to_main(&parent);
    let good = w.object(&tree, &message, ANN, Ssh("ann"), &[]);
    w.to_main(&bad);
    w.env.git(&w.dir, &["replace", &bad, &good]);
    same(w.verify());
}

#[test]
fn trust_begins_below_the_first_landing() {
    // a history from before spruce, whose last commit has the policy
    let w = World::new(&[]);
    let mallory = "Mallory <mallory@example.com>";
    w.commit(&[(PEOPLE, &entry(mallory, None, ""))], "Old", mallory, Nobody, &[]);
    let policy = w.three_people();
    let boundary = w.at_the_boundary(&[(PEOPLE, &policy)]);
    let v = w.verify();
    assert_eq!((&v.json["before_spruce"], &v.json["boundary"], v.code), (&json!(3), &json!(null), 0), "{}", v.text);
    assert_eq!((&v.json["people"], &v.json["landings"]), (&json!(true), &json!([])));
    let ann = w.land(ANN, Ssh("ann"), &[]);
    let bad = w.land(ANN, Nobody, &[]);
    let old = w.land(mallory, Nobody, &[]);
    let v = w.verify();
    assert_eq!((&v.json["before_spruce"], &v.json["boundary"]), (&json!(3), &json!(boundary)));
    assert_eq!(v.of(&ann)["judged_by"], boundary.as_str());
    v.is(&ann, "verified", &[]);
    v.is(&bad, "missing", &["signature_missing"]);
    v.is(&old, "not_authenticated", &["unknown_lander"]);
}

#[test]
fn the_first_policy_and_none_at_all() {
    // neither file: landers are not checked, and it says so
    let w = World::new(&[]);
    let zed = "Zed <zed@example.com>";
    let before = w.land(zed, Nobody, &[]);
    let v = w.verify();
    v.is(&before, "not_authenticated", &[]);
    assert_eq!(
        (&v.json["people"], &v.json["people_file"], &v.json["verify_file"]),
        (&json!(false), &json!(null), &json!(null))
    );
    assert_eq!(v.of(&before)["judged_by"], json!(null));
    assert!(v.text.contains("landers are not checked)"), "{}", v.text);
    // the first one, not brought by a landing: it does not count, and it says so
    let policy = w.three_people();
    let plain = w.commit(&[(PEOPLE, &policy)], "By hand", zed, Nobody, &[]);
    let unchecked = w.land(zed, Nobody, &[]);
    let v = w.verify();
    v.is(&plain, "not_authenticated", &["no_trailers"]);
    v.is(&unchecked, "not_authenticated", &[]);
    assert_eq!((&v.json["people"], v.warnings()), (&json!(false), vec![("policy_not_trusted", plain.as_str())]));
    // brought by a landing: that one is judged without it, the next one by it
    let first = w.land(zed, Nobody, &[(PEOPLE, &format!("# landed\n{policy}")), (ACCEPTS, &accept(&plain))]);
    let next = w.land(zed, Nobody, &[]);
    let v = w.verify();
    v.is(&first, "not_authenticated", &[]);
    v.is(&next, "not_authenticated", &["unknown_lander"]);
    assert_eq!(v.of(&next)["judged_by"], first.as_str());
    assert_eq!((&v.json["accepted"], v.warnings()), (&json!(1), vec![]));
    assert!(
        v.text.contains("(4 landing(s) while there was no .spruce/people.toml: landers not checked)"),
        "{}",
        v.text
    );
}

#[test]
fn the_local_file_is_for_repositories_without_one_and_has_no_history() {
    let w = World::new(&[]);
    let local = w.dir.join(".git/spruce/people.toml");
    let path = local.to_string_lossy().into_owned();
    put(&w.dir, &[(".git/spruce/people.toml", &w.three_people())]);
    let good = w.land(ANN, Ssh("ann"), &[]);
    let bad = w.land(ANN, Nobody, &[]);
    let v = w.verify();
    v.is(&good, "verified", &[]);
    v.is(&bad, "missing", &["signature_missing"]);
    assert_eq!((&v.json["people_file"], &v.of(&good)["judged_by"]), (&json!(path), &json!("local")));
    assert!(v.text.contains(&format!("(2 landing(s) judged by {path} as it is today: a local file has no history)")));
    // a new key there is the key of all time
    let other = w.three_people().replace(&w.signer.print(Ssh("ann")), &w.signer.print(Ssh("new")));
    put(&w.dir, &[(".git/spruce/people.toml", &other)]);
    w.verify().is(&good, "wrong_key", &["signature_wrong_key"]);
    put(&w.dir, &[(".git/spruce/people.toml", &w.three_people())]);

    // main gets its own; taken away by a landing that may not, it stays in force: no local file steps in
    let policy = entry(BOB, Some(&w.signer.print(Gpg("bob"))), "");
    let main = w.land(ANN, Ssh("ann"), &[(PEOPLE, &policy)]);
    w.knows("bob");
    let gone = w.land(ANN, Ssh("ann"), &[(PEOPLE, "")]);
    let ann = w.land(ANN, Ssh("ann"), &[]);
    let v = w.verify();
    v.is(&main, "verified", &[]);
    v.is(&gone, "not_authenticated", &["unknown_lander"]);
    v.is(&ann, "not_authenticated", &["unknown_lander"]);
    assert_eq!((&v.of(&ann)["judged_by"], &v.json["people_file"]), (&json!(main), &json!(PEOPLE)));
    // taken away by one that may, the repository has none, and the local one counts again, said for each landing
    w.land(BOB, Gpg("bob"), &[(PEOPLE, &policy)]);
    let gone = w.land(BOB, Gpg("bob"), &[(PEOPLE, "")]);
    let ann = w.land(ANN, Ssh("ann"), &[]);
    let v = w.verify();
    v.is(&gone, "verified", &[]);
    v.is(&ann, "verified", &[]);
    assert_eq!((&v.of(&ann)["judged_by"], &v.json["people_file"]), (&json!("local"), &json!(path)));
    // one that cannot be read is an error, as main's is
    put(&w.dir, &[(".git/spruce/people.toml", "[[people]]\nname = \"Ann\"\nsigning_key = \"abc\"\n")]);
    w.verify_with(&w.dir, &[]).fails(2, "bad_people");
}

// ---- what cannot be read

#[test]
fn a_malformed_policy_is_an_error_and_never_in_force() {
    let w = World::three();
    w.land(ANN, Ssh("ann"), &[]);
    let short = "[[people]]\nname = \"Ann\"\nemail = \"ann@example.com\"\nsigning_key = \"B5690EEEBB952194\"\n";
    let bad = w.land(ANN, Ssh("ann"), &[(PEOPLE, short)]);
    let v = w.verify_with(&w.dir, &[]);
    v.fails(2, "bad_people");
    assert!(v.text.contains("a full fingerprint is needed"), "{}", v.text);
    let unsigned = w.land(ANN, Nobody, &[]);
    // repaired: the landing that brought it is a violation, and those after it had the policy before it
    let policy = w.three_people();
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &policy)]);
    let v = w.verify();
    assert_eq!((v.kinds(&bad), v.status(&bad)), (vec!["policy_malformed"], "verified"));
    v.is(&unsigned, "missing", &["signature_missing"]);
    // the same with the exceptions
    let broken = w.land(ANN, Ssh("ann"), &[(ACCEPTS, "[[accept]]\ncommit = \"abc\"\nreason = \"r\"\n")]);
    w.verify_with(&w.dir, &[]).fails(2, "bad_verify_toml");
    w.land(ANN, Ssh("ann"), &[(ACCEPTS, &(accept(&bad) + &accept(&unsigned) + &accept(&broken)))]);
    let v = w.verify();
    assert_eq!((v.code, &v.json["accepted"]), (0, &json!(3)), "{}", v.text);
}

#[test]
fn a_boundary_that_cannot_be_used_is_reported_until_it_is_repaired() {
    let w = World::new(&[]);
    w.at_the_boundary(&[(PEOPLE, "people = 1\n")]);
    let before = w.land(EVE, Nobody, &[]);
    w.verify_with(&w.dir, &[]).fails(2, "bad_people");
    let policy = w.three_people();
    let repair = w.land(EVE, Nobody, &[(PEOPLE, &policy)]);
    let bad = w.land(ANN, Nobody, &[]);
    let v = w.verify();
    assert_eq!((v.kinds(&before), v.kinds(&repair)), (vec!["policy_malformed"], vec!["policy_malformed"]));
    v.is(&bad, "missing", &["signature_missing"]);
}

#[test]
fn a_history_with_holes_is_an_error() {
    let w = World::three();
    let policy = w.three_people();
    w.land(ANN, Ssh("ann"), &[]);
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &format!("# old\n{policy}"))]);
    w.land(ANN, Ssh("ann"), &[(PEOPLE, &policy)]);
    w.land(ANN, Ssh("ann"), &[]);
    assert_eq!(w.verify().code, 0);
    // cut off, with the local file at hand, which does not step in
    let shallow = w.env.root.join("shallow");
    let url = format!("file://{}", w.dir.display());
    w.env.git(&w.env.root, &["clone", "-q", "--depth", "2", "--branch", "main", &url, "shallow"]);
    put(&shallow, &[(".git/spruce/people.toml", &policy)]);
    let v = w.verify_with(&shallow, &[]);
    v.fails(8, "incomplete_history");
    assert_eq!(v.json["recommended_next_commands"][0], "git fetch --unshallow", "{:#}", v.json);
    // a version of the file is gone, then a folder
    let object = |spec: &str| {
        let id = w.env.git(&w.dir, &["rev-parse", spec]);
        w.dir.join(".git/objects").join(&id[..2]).join(&id[2..])
    };
    let (blob, tree) = (object("main~2:.spruce/people.toml"), object("main~2:.spruce"));
    for file in [&blob, &tree] {
        let aside = w.env.root.join("aside");
        std::fs::rename(file, &aside).unwrap();
        w.verify_with(&w.dir, &[]).fails(8, "policy_unreadable");
        std::fs::rename(&aside, file).unwrap();
    }
    assert_eq!(w.verify().code, 0);
}

// ---- the documents

/// The document `file` of the repository.
fn document(file: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// What follows `<!-- realsign: NAME -->` in it: a table, or the inside of a code block.
fn documented(file: &str, name: &str) -> String {
    let text = document(file);
    let mark = format!("<!-- realsign: {name} -->\n");
    let (_, rest) = text.split_once(&mark).unwrap_or_else(|| panic!("{file} has no {mark}"));
    let rest: Vec<&str> = rest.lines().map(str::trim_start).collect();
    let fence = rest[0].starts_with("```");
    let end = if fence { "```" } else { "" };
    let lines = rest.into_iter().skip(usize::from(fence)).take_while(|l| *l != end);
    lines.map(|l| format!("{l}\n")).collect()
}

#[test]
fn the_documents_say_what_verify_says() {
    // the example of the page is a policy, with its keys as they are
    let example = documented("docs/teamwork.md", "keys");
    assert_eq!(Keys::parse(&example, "docs/teamwork.md").unwrap().github, [WEB_FLOW]);
    let w = World::new(&[]);
    w.at_the_boundary(&[(PEOPLE, &example)]);
    let ann = w.land(ANN, Ssh("ann"), &[]);
    let eve = w.land(EVE, Ssh("eve"), &[]);
    let v = w.verify();
    v.is(&ann, "wrong_key", &["signature_wrong_key"]);
    v.is(&eve, "revoked", &["signature_revoked"]);
    // every status and what comes of it, in each document that has them
    let (page, json) = (document("docs/teamwork.md"), document("docs/json.md"));
    for status in ["verified", "missing", "wrong_key", "invalid", "unavailable", "revoked", "not_authenticated"] {
        assert!(page.contains(&format!("| `{status}` | ")) && json.contains(&format!("`{status}`")), "{status}");
        let kind = format!("signature_{status}");
        let violation = !matches!(status, "verified" | "not_authenticated");
        assert_eq!(page.contains(&format!("| `{status}` | `{kind}` |")), violation, "{status}");
        assert_eq!(json.contains(&format!("`{kind}`")), violation, "{status}");
    }
    for name in ["policy_not_trusted", "policy_malformed", "incomplete_history", "policy_unreadable", "bad_people"] {
        for text in [&page, &json, &document("docs/ci.md"), &document("SPEC.md")] {
            assert!(text.contains(name), "{name}: {}", &text[..40]);
        }
    }
}

/// docs/ci.md on a machine that has only what it says: the commands as they are written there, a new home, no private
/// key, no agent, no git config. The history is signed elsewhere.
#[test]
fn a_clean_ci_verifies_both_formats_with_public_keys_only() {
    let w = World::three();
    let remote = w.env.root.join("remote.git");
    w.env.git(&w.env.root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let refs = ["+refs/heads/main:refs/heads/main", "+refs/spruce/branches/*:refs/spruce/branches/*"];
    let publish = || w.env.git(&w.dir, &[&["push", "-q", remote.to_str().unwrap()][..], &refs].concat());
    let public = w.env.root.join("public keys");
    std::fs::create_dir(&public).unwrap();
    std::fs::write(public.join("bob.asc"), w.signer.public("bob")).unwrap();
    std::fs::write(public.join("github.asc"), fixture("web-flow.asc")).unwrap();
    let bin = w.path_with("bin", &[]);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_spruce"), Path::new(&bin).join("spruce")).unwrap();
    let path = format!("{bin}:{}", std::env::var("PATH").unwrap());

    let script = documented("docs/ci.md", "clean");
    let run = |name: &str, spruce: &str| {
        let home = w.env.root.join(name);
        std::fs::create_dir(&home).unwrap();
        let script = script.replace("spruce verify", spruce);
        let mut c = Command::new("sh");
        c.args(["-eu", "-c", &script]).current_dir(&home).env_clear();
        c.env("PATH", &path).env("HOME", &home).env("TMPDIR", &home);
        c.env("REPOSITORY", format!("file://{}", remote.display())).env("PUBLIC_KEYS", &public);
        let o = c.output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        // nothing private came to be there
        for e in walk(&home) {
            let p = e.to_string_lossy().into_owned();
            assert!(
                !p.contains("private-keys-v1.d/") && !p.contains("S.gpg-agent") && !p.ends_with(".gitconfig"),
                "{p}"
            );
        }
        (o.status.code(), text)
    };

    let (ann, bob) = (w.land(ANN, Ssh("ann"), &[]), w.land(BOB, Gpg("bob"), &[]));
    publish();
    let (code, text) = run("good", "spruce verify");
    assert_eq!(code, Some(0), "{text}");
    for sha in [&ann, &bob] {
        let line = text.lines().find(|l| l.contains(&sha[..10])).unwrap_or_else(|| panic!("{text}"));
        assert!(line.starts_with("ok ") && line.contains("[signature: verified]"), "{line}");
    }
    assert!(text.contains("2 landing(s), no violations"), "{text}");
    // each format with a signature that is not of the commit
    let good = w.env.git(&w.dir, &["rev-parse", "main"]);
    for (name, who, by) in [("bad-ssh", ANN, Ssh("ann")), ("bad-gpg", BOB, Gpg("bob"))] {
        w.land(who, by, &[]);
        let bad = w.tamper();
        w.to_main(&bad);
        publish();
        let (code, text) = run(name, "spruce --json verify");
        assert_eq!(code, Some(1), "{text}");
        let v: Value = serde_json::from_str(&text[text.find('{').unwrap()..=text.rfind('}').unwrap()]).unwrap();
        let l = v["landings"].as_array().unwrap().iter().find(|l| l["commit"] == bad).unwrap();
        assert_eq!(l["signature"]["status"], "invalid", "{l:#}");
        w.to_main(&good);
    }
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() && !p.is_symlink() { found.extend(walk(&p)) } else { found.push(p) }
    }
    found
}
