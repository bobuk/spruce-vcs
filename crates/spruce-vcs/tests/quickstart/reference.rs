//! The reference pages against the program: links, commands and options, settings.

use crate::doc::{Doc, broken_links, root};
use crate::world::{SPRUCE, World, put, read};
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

const TOPICS: [&str; 6] = ["commands", "configuration", "privacy", "teamwork", "github", "troubleshooting"];

/// Every document whose links are looked at: all of `docs/`, those at the root and those of the crates.
fn documents() -> Vec<Doc> {
    let mut all = vec![];
    let folders = std::fs::read_dir(root().join("crates")).unwrap().flatten();
    let folders = folders.map(|e| format!("crates/{}/", e.file_name().to_str().unwrap()));
    for dir in ["".to_string(), "docs/".into()].into_iter().chain(folders) {
        for e in std::fs::read_dir(root().join(&dir)).unwrap().flatten() {
            let name = e.file_name().into_string().unwrap();
            if name.ends_with(".md") {
                all.push(Doc::of(&format!("{dir}{name}")));
            }
        }
    }
    all.sort_by(|a, b| a.path.cmp(&b.path));
    all
}

#[test]
fn every_local_link_leads_somewhere() {
    let all = documents();
    for want in
        ["README.md", "SPEC.md", "docs/ci.md", "docs/json.md", "docs/privacy.md", "crates/spruce-vcs-merge/README.md"]
    {
        assert!(all.iter().any(|d| d.path == want), "{want} was not looked at");
    }
    let broken: Vec<String> = all.iter().flat_map(broken_links).collect();
    assert!(broken.is_empty(), "{}", broken.join("\n"));
    let local = |d: &Doc| d.links().iter().filter(|(_, l)| !l.contains("://")).count();
    assert!(all.iter().map(local).sum::<usize>() > 100, "the links were found");
}

#[test]
fn a_broken_link_is_found() {
    let says = |text: &str| {
        let d = Doc {
            path: "docs/x.md".into(),
            text: format!("# X\n\n## Some `code`, here\n\n## Twice\n\n## Twice\n\n{text}\n"),
        };
        broken_links(&d)
    };
    for good in [
        "[a](ci.md)",
        "[a](../README.md#five-minutes)",
        "[a](#some-code-here)",
        "[a](#twice) [b](#twice-1)",
        "[a](https://example.com/no#where)",
        "`[a](nowhere.md)`",
        "```\n[a](nowhere.md)\n```",
        "[a](https://github.com/bobuk/spruce-vcs/blob/main/docs/ci.md)",
        "[a]: ci.md",
    ] {
        assert_eq!(says(good), Vec::<String>::new(), "{good}");
    }
    for (bad, why) in [
        ("[a](nowhere.md)", "no such file"),
        ("[a](../README.md#configuration)", "no such heading"),
        ("[a](#twice-2)", "no such heading"),
        ("[a](CI.md)", "no such file"),
        ("[a](../../outside.md)", "no such file"),
        ("[a](https://github.com/bobuk/spruce-vcs/blob/main/docs/nowhere.md)", "no such file"),
        ("[a](https://github.com/bobuk/spruce-vcs/blob/main/README.md#nowhere)", "no such heading"),
        ("[a]: nowhere.md", "no such file"),
        ("Some text, then [good](ci.md) and [a](../action.yml#x)", "no such heading"),
    ] {
        let found = says(bad);
        assert!(found.len() == 1 && found[0].ends_with(why), "{bad}: {found:?}");
    }
}

#[test]
fn the_readme_leads_to_every_topic() {
    let readme = Doc::of("README.md");
    let table = readme.section("Reference");
    for t in TOPICS {
        assert!(table.contains(&format!("](docs/{t}.md)")), "no row for {t}");
        let d = Doc::of(&format!("docs/{t}.md"));
        assert!(d.headings().iter().filter(|(n, _)| *n == 1).count() == 1 && d.headings().len() > 1, "{t}");
    }
    // the texts the program sends its users to
    for name in ["Safe mode", "The viewer from the network"] {
        assert!(
            readme.links().iter().any(|(_, l)| l.ends_with(&format!("#{}", name.to_lowercase().replace(' ', "-"))))
        );
        assert!(readme.text.contains(&format!("[{name}]")), "{name}");
    }
}

/// The command line as `--help` tells it: per command (`branch show`) its options and its subcommands.
struct Cli {
    commands: BTreeMap<String, (BTreeSet<String>, Vec<String>)>,
}

impl Cli {
    fn read() -> Cli {
        let mut cli = Cli { commands: BTreeMap::new() };
        cli.look(&[]);
        cli
    }

    fn look(&mut self, at: &[&str]) {
        let out = Command::new(SPRUCE).args(at).arg("--help").output().unwrap();
        let help = String::from_utf8(out.stdout).unwrap();
        let options = help.lines().flat_map(options_in).collect();
        let listed = help.split("\nCommands:\n").nth(1).unwrap_or_default();
        let listed =
            listed.lines().take_while(|l| !l.is_empty()).filter(|l| l.starts_with("  ") && !l.starts_with("   "));
        let subs: Vec<String> =
            listed.map(|l| l.split_whitespace().next().unwrap().to_string()).filter(|s| s != "help").collect();
        for s in &subs {
            self.look(&[at, &[s.as_str()]].concat());
        }
        self.commands.insert(at.join(" "), (options, subs));
    }

    /// What is wrong with a command as a document has it: `spruce branch show [NAME] --json`.
    fn wrong(&self, command: &str) -> Option<String> {
        let mut words = command.split_whitespace().skip(1).peekable();
        let mut at = String::new();
        let globals = &self.commands[""].0;
        while let Some(w) = words.peek().copied() {
            let (_, subs) = &self.commands[&at];
            // `spruce mark` and `spruce marks` are one, `setup` is another name of `init`
            let name = match w {
                "marks" if at.is_empty() => "mark",
                "setup" if at.is_empty() => "init",
                w => w,
            };
            if subs.iter().any(|s| s == name) {
                at = if at.is_empty() { name.into() } else { format!("{at} {name}") };
            } else if at.is_empty() && w.starts_with("--") {
                let option = options_in(w).pop()?;
                if !globals.contains(&option) {
                    return Some(format!("{command}: no option {w}"));
                }
                if option == "--color" {
                    words.next();
                }
            } else if at.is_empty() && w.starts_with(|c: char| c.is_ascii_lowercase()) {
                return Some(format!("{command}: no command {w}"));
            } else {
                let plain =
                    w.starts_with(|c: char| c.is_ascii_lowercase()) && w.chars().all(|c| c.is_ascii_alphabetic());
                let only_subs = plain && self.needs_sub(&at);
                if only_subs {
                    return Some(format!("{command}: {at} has no {w}"));
                }
                break;
            }
            words.next();
        }
        let own = &self.commands[&at].0;
        // what is after ` -- ` is for another program
        for w in words.take_while(|w| !matches!(*w, "--" | "#" | "|" | "&&" | ";" | ">")) {
            // (one that `--help` keeps to itself, such as `spruce worktree prune --auto`, is taken all the same)
            let hidden = |o: &String| {
                let args = at.split(' ').chain([o.as_str(), "--help"]);
                Command::new(SPRUCE).args(args).output().unwrap().status.success()
            };
            if let Some(o) = options_in(w).into_iter().find(|o| !own.contains(o) && !hidden(o)) {
                return Some(format!("{command}: {at} has no option {o}"));
            }
        }
        None
    }

    fn needs_sub(&self, at: &str) -> bool {
        let (_, subs) = &self.commands[at];
        // (of these a word that is no subcommand is an argument)
        !subs.is_empty() && !matches!(at, "safe")
    }
}

/// `[--name NAME]` → `--name`.
fn options_in(text: &str) -> Vec<String> {
    let mut all = vec![];
    for (i, _) in text.match_indices("--") {
        let before = text[..i].chars().last();
        let name: String = text[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        if before.is_none_or(|c| matches!(c, ' ' | '[' | '(' | '|' | ','))
            && name.starts_with(|c: char| c.is_ascii_lowercase())
        {
            all.push(format!("--{name}"));
        }
    }
    all
}

/// The commands a document tells its reader to run: in blocks of `sh`, and quoted.
fn commands(d: &Doc) -> Vec<String> {
    let blocks = d.blocks().into_iter().filter(|b| b.lang == "sh");
    let lines = blocks.flat_map(|b| b.text.replace("\\\n", " ").lines().map(String::from).collect::<Vec<_>>());
    let quoted = d.code().into_iter().map(|(_, c)| c);
    let mut all = vec![];
    for c in lines.chain(quoted) {
        // what a line of the shell runs may be several, also over ssh
        for part in c.split([';', '\'', '\n']).flat_map(|c| c.split("&& ")).flat_map(|c| c.split(" | ")) {
            let part = part.trim().trim_start_matches("$ ");
            if part.starts_with("spruce ") && !part.starts_with("spruce init` ") {
                all.push(part.to_string());
            }
        }
    }
    all
}

#[test]
fn the_documents_name_only_commands_and_options_there_are() {
    let cli = Cli::read();
    assert!(cli.commands.len() > 60, "the help was read: {:?}", cli.commands.keys());
    let mut wrong = vec![];
    let mut looked = 0;
    let topics = TOPICS.iter().map(|t| format!("docs/{t}.md"));
    for path in topics.chain(["README.md".into(), "docs/ci.md".into(), "docs/json.md".into()]) {
        let d = Doc::of(&path);
        for c in commands(&d) {
            looked += 1;
            wrong.extend(cli.wrong(&c).map(|w| format!("{path}: {w}")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(looked > 300, "{looked}");
    // and that this finds something
    for (c, why) in [
        ("spruce land hello", "no command land"),
        ("spruce branch remove hello", "branch has no remove"),
        ("spruce finish --land", "finish has no option --land"),
        ("spruce --quiet status", "no option --quiet"),
        ("spruce merge NAME [--agent EMAIL \\| --force]", "merge has no option --force"),
    ] {
        assert!(cli.wrong(c).is_some_and(|w| w.ends_with(why)), "{c}: {:?}", cli.wrong(c));
    }
}

// ---- settings

/// A table of TOML as `section.key` → value.
fn flat(t: &toml::Table, at: &str, all: &mut BTreeMap<String, toml::Value>) {
    for (k, v) in t {
        let name = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
        match v {
            toml::Value::Table(t) => flat(t, &name, all),
            v => drop(all.insert(name, v.clone())),
        }
    }
}

fn settings(text: &str) -> BTreeMap<String, toml::Value> {
    let mut all = BTreeMap::new();
    flat(&toml::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}")), "", &mut all);
    all
}

/// What spruce goes by without any config: the defaults of the library, those of the agent commands as they are used
/// (below), and what the config of a new project says.
fn defaults() -> BTreeMap<String, toml::Value> {
    let built_in = spruce_vcs_core::config::Config::default();
    let mut all = settings(&toml::to_string(&built_in).unwrap());
    let w = World::new();
    for (k, v) in settings(&read(&w.app.join(".spruce/config.toml"))) {
        // (the two must not differ, or the documents could not tell one default; `main` has the empty string for "remote")
        let known = all.insert(k.clone(), v.clone());
        assert!(known.is_none_or(|b| b == v || k == "main"), "{k}: the new config says {v}");
    }
    all
}

#[test]
fn the_settings_are_those_there_are_with_their_defaults() {
    let d = Doc::of("docs/configuration.md");
    let section = d.text.split("\n## ").next().unwrap();
    let block = d.blocks().into_iter().find(|b| b.lang == "toml").unwrap();
    let mut shown = settings(&block.text);
    let known = defaults();
    let mut wrong = vec![];
    // `records` and those of `[agent]` have their default where they are used
    for k in ["records", "agent.command", "agent.headless"] {
        assert!(shown.remove(k).is_some() || known.contains_key(k), "{k}");
    }
    for (k, v) in &shown {
        if known.get(k) != Some(v) {
            wrong.push(format!("the example has {k} = {v}, the default is {:?}", known.get(k)));
        }
    }
    let mut told: BTreeSet<String> = shown.keys().cloned().collect();
    for row in Doc::table(section) {
        let key = row[0].trim_matches('`').to_string();
        told.insert(key.clone());
        let default = row[1].trim_matches('`');
        let Ok(t) = toml::from_str::<toml::Table>(&format!("v = {default}")) else {
            // in words: decided by something else, or none
            assert!(
                ["none", "not set", "built in", "by who can read the remote"].contains(&default),
                "{key}: {default}"
            );
            continue;
        };
        if !matches!(key.as_str(), "records" | "agent.command" | "agent.headless") && known.get(&key) != Some(&t["v"]) {
            wrong.push(format!("the table has {key} = {default}, the default is {:?}", known.get(&key)));
        }
    }
    wrong.extend(known.keys().filter(|k| !told.contains(*k)).map(|k| format!("nobody tells of {k}")));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn records_and_the_agent_commands_have_the_defaults_told() {
    let d = Doc::of("docs/configuration.md");
    let shown = settings(&d.blocks().into_iter().find(|b| b.lang == "toml").unwrap().text);
    let rows = Doc::table(&d.text);
    let row = |k: &str| rows.iter().find(|r| r[0] == format!("`{k}`")).unwrap()[1].trim_matches('`').to_string();
    let w = World::new();
    assert_eq!(w.ok(&w.app, &["records"])["records"]["mode"], shown["records"].as_str().unwrap());
    assert_eq!(row("records"), shown["records"].to_string());
    let log = w.root.join("asked");
    w.fake("claude", &format!("printf '%s\\n' \"$0\" \"$@\" >'{}'", log.display()));
    for (key, args) in [
        ("agent.command", &["agent", "run", "--name", "a", "T"][..]),
        ("agent.headless", &["agent", "run", "--detach", "--name", "b", "T"]),
    ] {
        let _ = std::fs::remove_file(&log);
        assert!(w.spruce(&w.app, args).status.success());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !std::fs::read_to_string(&log).is_ok_and(|t| t.ends_with("T\n")) {
            assert!(std::time::Instant::now() < end, "{key}: the agent was not started");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut want: Vec<String> = shown[key].as_array().unwrap().iter().map(|v| v.as_str().unwrap().into()).collect();
        assert_eq!(row(key), shown[key].to_string(), "{key}");
        want[0] = w.bin.join(&want[0]).to_str().unwrap().into();
        assert_eq!(read(&log).lines().take(want.len()).collect::<Vec<_>>(), want, "{key}");
    }
}

/// The keys of `config.toml`; a file with others is another one.
const CONFIG: [&str; 15] = [
    "safe",
    "main",
    "records",
    "checkpoint",
    "journal",
    "worktree",
    "git",
    "merge",
    "pr",
    "paths",
    "locks",
    "agent",
    "pricing",
    "safe_rules",
    "safe_exceptions",
];

/// The settings of the user, below their home: no repository has a say in them.
const PERSONAL: &str = ".config/spruce/config.toml";

#[test]
fn every_example_of_a_file_of_spruce_is_one() {
    // each block of TOML in the pages, in the clone's own copy of the file it is for: spruce reads it, and does not refuse it
    let files: [(&str, &[&str], &[&str]); 4] = [
        ("config.toml", &CONFIG, &["status", "journal sources"]),
        ("people.toml", &["people", "github"], &["verify"]),
        ("verify.toml", &["accept"], &["verify"]),
        (PERSONAL, &["relay"], &["serve relay enable"]),
    ];
    let mut looked: BTreeMap<&str, usize> = BTreeMap::new();
    for page in ["configuration", "privacy", "teamwork", "ci"] {
        for b in Doc::of(&format!("docs/{page}.md")).blocks().into_iter().filter(|b| b.lang == "toml") {
            let table: toml::Table = toml::from_str(&b.text).unwrap_or_else(|e| panic!("{page}: {e}\n{}", b.text));
            let file = files.iter().find(|(_, keys, _)| table.keys().all(|k| keys.contains(&k.as_str())));
            let (name, _, readers) = file.unwrap_or_else(|| panic!("{page}: this is none of the files:\n{}", b.text));
            let w = World::new();
            let folder = if *name == PERSONAL { w.home.clone() } else { w.app.join(".git/spruce") };
            put(&folder.join(name), &b.text);
            for command in *readers {
                w.ok(&w.app, &command.split(' ').collect::<Vec<_>>());
            }
            *looked.entry(name).or_default() += 1;
        }
    }
    let at_least = [("config.toml", 9), ("people.toml", 3), ("verify.toml", 1), (PERSONAL, 1)];
    assert!(at_least.iter().all(|(f, n)| looked.get(f) >= Some(n)), "{looked:?}");
    // what is wrong in one is refused: the short id of a key, and a short commit
    for (name, wrong, kind) in [
        ("people.toml", "[[people]]\nname = \"Ann\"\nsigning_key = \"647DC7CEA10B42E3\"\n", "bad_people"),
        ("verify.toml", "[[accept]]\ncommit = \"91c392c4\"\nreason = \"r\"\n", "bad_verify_toml"),
    ] {
        let w = World::new();
        put(&w.app.join(".git/spruce").join(name), wrong);
        let out = w.spruce(&w.app, &["--json", "verify"]);
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.code() == Some(2) && said.contains(&format!("\"{kind}\"")), "{name}: {said}");
    }
}

#[test]
fn access_from_a_phone_is_told_as_it_is() {
    let cli = Cli::read();
    let subs = &cli.commands["serve relay"].1;
    assert_eq!(subs, &["status", "enable", "disable", "add", "remove", "pair", "devices", "revoke"]);
    // each command has its row, with every option it has, and its fields in docs/json.md
    let (table, json) = (Doc::of("docs/commands.md"), Doc::of("docs/json.md"));
    let fields = json.section("`spruce serve relay`");
    for s in subs {
        let start =
            if s == "status" { "`spruce serve relay [status]".into() } else { format!("`spruce serve relay {s}") };
        let row = table.text.lines().find(|l| l.starts_with(&format!("| {start}"))).unwrap_or_else(|| panic!("no {s}"));
        for o in cli.commands[&format!("serve relay {s}")].0.iter().filter(|o| !cli.commands[""].0.contains(*o)) {
            // (the help of `add` speaks of an option of the viewer)
            assert!(
                matches!(o.as_str(), "--help" | "--read-only") || row.contains(o.as_str()),
                "{s}: nothing about {o}"
            );
        }
        assert!(fields.contains(&format!("`{s}`")), "docs/json.md: no {s}");
    }

    // the setting: personal, without a default, and nothing in a repository
    let settings = Doc::of("docs/configuration.md");
    let text = settings.section("Your personal settings");
    assert!(text.contains(&format!("`~/{PERSONAL}`")) && text.contains("Not set: there is none"), "{text}");
    let w = World::new();
    let turn_on = |w: &World| {
        let out = w.spruce(&w.app, &["--json", "serve", "relay", "enable"]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for f in [".spruce/config.toml", ".git/spruce/config.toml"] {
        assert!(text.contains(&format!("`{f}`")), "{f}");
        put(&w.app.join(f), "[relay]\nservice = \"relay.example.com\"\n");
    }
    assert!(turn_on(&w).contains("relay_no_service"));
    put(&w.home.join(PERSONAL), "[relay]\nservice = \"relay.example.com\"\n");
    assert!(turn_on(&w).contains("\"ok\": true"), "{}", turn_on(&w));

    // where the keys are
    let privacy = Doc::of("docs/privacy.md");
    let text = privacy.section("The viewer on a phone");
    let folder = if cfg!(target_os = "macos") {
        "Library/Application Support/spruce/relay"
    } else {
        ".local/state/spruce/relay"
    };
    assert!(text.contains(&format!("`~/{folder}`")) && w.home.join(folder).join("state.json").is_file());
    let guide = Doc::of("docs/teamwork.md");
    let guide = guide.section("The viewer on a phone");
    for word in ["revoke ID", "disable", "--allow act", "10 minutes", "--read-only", "Доступ с телефона"]
    {
        assert!(guide.contains(word), "{word}");
    }
    let news = Doc::of("CHANGELOG.md").text;
    assert!(news.contains("`spruce serve relay`") && news.contains("#the-viewer-on-a-phone"));
}
