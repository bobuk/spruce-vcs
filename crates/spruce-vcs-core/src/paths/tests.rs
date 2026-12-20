use super::*;

fn config(text: &str) -> Config {
    let t: toml::Table = toml::from_str(text).unwrap();
    let mut c: Config = toml::Value::Table(t.clone()).try_into().unwrap();
    c.raw = t;
    c
}

fn class(rules: &PathRules, path: &str) -> Class {
    rules.classify(path, path.ends_with('/')).class
}

#[test]
fn the_secret_predicate() {
    for p in [".env", ".env.local", "app/.env.production", "prod.env", "certs/server.pem", "tls.key", "id_rsa"] {
        assert!(is_secret(p.as_bytes(), false), "{p}");
    }
    for p in ["id_ed25519_work", ".npmrc", ".pypirc", ".netrc", "a/b/credentials.json", ".git-credentials"] {
        assert!(is_secret(p.as_bytes(), false), "{p}");
    }
    for p in [".env.example", ".env.sample", ".env.template", ".env.dist", "id_rsa.pub", "environment.rs", "keys.md"] {
        assert!(!is_secret(p.as_bytes(), false), "{p}");
    }
    assert!(is_secret(b".aws", true) && is_secret(b"home/.ssh", true) && !is_secret(b".aws", false));
    // a folder named .env is a Python environment, not a file of secrets
    assert!(!is_secret(b".env", true));
}

#[test]
fn built_in_classes() {
    let r = PathRules::built_in();
    assert_eq!(class(&r, ".env"), Class::Local);
    assert_eq!(class(&r, ".env.example"), Class::Source);
    assert_eq!(class(&r, ".aws/credentials"), Class::Local, "everything below a folder of secrets");
    assert_eq!(class(&r, "target/"), Class::Cache);
    assert_eq!(class(&r, "crates/x/target/debug/x"), Class::Cache, "any depth, and below");
    assert_eq!(class(&r, "web/node_modules/"), Class::Cache);
    assert_eq!(class(&r, ".venv/"), Class::Hidden);
    assert_eq!(class(&r, ".env/"), Class::Hidden, "a folder named .env");
    assert_eq!(class(&r, "pkg/__pycache__/m.pyc"), Class::Hidden);
    assert_eq!(class(&r, "docs/.DS_Store"), Class::Hidden);
    assert_eq!(class(&r, "src/main.rs"), Class::Source);
    assert_eq!(class(&r, "target"), Class::Source, "a file named target: the rule is for folders");
}

#[test]
fn the_first_matching_rule_wins_and_the_project_comes_first() {
    let c = config(
        r#"[paths]
rules = ["source config/dev.env", "local config/*.yaml", "hidden build/", "cache .cache/", "source vendor/"]
"#,
    );
    let r = PathRules::from_config(&c).unwrap();
    assert_eq!(r.rules[0].text(), "source config/dev.env");
    assert_eq!(r.rules[5].origin, Origin::BuiltIn, "the built-in rules after the project's");
    assert_eq!(class(&r, "config/dev.env"), Class::Source, "the project's source rule before `local secret`");
    assert_eq!(class(&r, "config/prod.env"), Class::Local);
    assert_eq!(class(&r, "config/db.yaml"), Class::Local);
    assert_eq!(class(&r, "build/out.o"), Class::Hidden);
    assert_eq!(class(&r, ".cache/"), Class::Cache);
    assert_eq!(class(&r, "vendor/"), Class::Source, "over the built-in `cache vendor/`");
    let v = r.classify("build/sub/.env", false);
    assert_eq!((v.class, v.rule, v.at.as_str()), (Class::Hidden, Some(2), "build"), "a folder decides first");
}

#[test]
fn a_source_folder_does_not_stop_the_rules_below_it() {
    let c = config("[paths]\nrules = [\"source app/\"]\n");
    let r = PathRules::from_config(&c).unwrap();
    assert_eq!(class(&r, "app/"), Class::Source);
    assert_eq!(class(&r, "app/.env"), Class::Local);
}

#[test]
fn old_keys_become_rules_after_the_projects() {
    let c = config(
        r#"[paths]
rules = ["hidden cache/tmp/"]
[worktree]
copy = ["cache", "./models/"]
[journal]
snapshot_ignore = ["logs", "target", "a/b"]
"#,
    );
    let r = PathRules::from_config(&c).unwrap();
    let texts: Vec<String> = r.rules.iter().take(5).map(|r| r.text()).collect();
    assert_eq!(texts, ["hidden cache/tmp/", "cache /cache", "cache /models", "hidden logs/", "cache target/"]);
    assert_eq!(r.rules[1].origin, Origin::OldKey { key: "worktree.copy".into() });
    assert_eq!(r.rules[3].origin, Origin::OldKey { key: "journal.snapshot_ignore".into() });
    assert_eq!(class(&r, "cache/"), Class::Cache);
    assert_eq!(class(&r, "sub/cache/"), Class::Source, "worktree.copy names a path from the root");
    assert_eq!(class(&r, "x/logs/"), Class::Hidden, "snapshot_ignore names folders at any depth");
}

#[test]
fn the_default_snapshot_ignore_adds_no_rules() {
    let r = PathRules::from_config(&config("")).unwrap();
    assert_eq!(r.signature(), PathRules::built_in().signature());
}

#[test]
fn bad_rules() {
    for bad in ["secret .env", "local", "local !x", "keep x"] {
        let c = config(&format!("[paths]\nrules = [\"{bad}\"]\n"));
        let e = PathRules::from_config(&c).unwrap_err();
        assert_eq!(e.slug, "bad_path_rule", "{bad}");
        assert_eq!(PathRules::lenient(&c).signature(), PathRules::built_in().signature(), "{bad}");
    }
}

#[test]
fn tracked_paths_are_exempt_from_snapshot_rules() {
    let r = PathRules::built_in();
    let tracked: Vec<Vec<u8>> = [
        "src/main.rs",
        "vendor/lib/a.go",
        "vendor/lib/b.go",
        "config/.env.example",
        "keys/tls.key",
        "home/.ssh/config",
    ]
    .iter()
    .map(|p| p.as_bytes().to_vec())
    .collect();
    let found = r.tracked_exceptions(&tracked);
    let texts: Vec<&str> = found.iter().map(|p| std::str::from_utf8(p).unwrap()).collect();
    assert_eq!(texts, ["vendor", "keys/tls.key", "home/.ssh"], "the highest folder the rules decide on");
    let snap = r.with_exempt(found);
    assert!(!snap.leaves_out(b"vendor", true) && !snap.leaves_out(b"keys/tls.key", false));
    assert!(snap.leaves_out(b"keys/other.key", false) && snap.leaves_out(b".env", false), "the rest as before");
    assert_eq!(snap.classify("vendor/new.go", false).class, Class::Source);
    assert_eq!(snap.classify("home/.ssh/id_rsa", false).class, Class::Local, "files below an exempt folder");
    assert_eq!(snap.classify("x/vendor/", true).class, Class::Cache, "another folder of that name");
    assert_ne!(snap.signature(), r.signature());
}

#[test]
fn rule_lines_are_found() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("w");
    std::fs::create_dir_all(root.join(".spruce")).unwrap();
    let text = "[journal]\nenabled = true\n\n[paths]\nrules = [\n  \"cache .cache/\",\n  'local *.secret',\n]\n";
    std::fs::write(root.join(".spruce/config.toml"), text).unwrap();
    let mut r = PathRules::from_config(&config(text)).unwrap();
    r.locate(&root, &tmp.path().join("git"));
    let at = |i: usize| r.rules[i].origin.to_string();
    assert_eq!((at(0).as_str(), at(1).as_str()), (".spruce/config.toml line 6", ".spruce/config.toml line 7"));
}
