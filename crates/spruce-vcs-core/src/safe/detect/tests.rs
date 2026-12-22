use super::*;

/// Calibration, by hand: `SCAN_DIR=dir cargo test -p spruce-vcs-core --release calibrate -- --ignored --nocapture`.
#[test]
#[ignore = "reads a folder named by SCAN_DIR"]
fn calibrate() {
    fn files(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) { files(&e.path(), out) } else { out.push(e.path()) }
        }
    }
    let mut all = vec![];
    files(std::path::Path::new(&std::env::var("SCAN_DIR").unwrap()), &mut all);
    let (start, next, read) =
        (std::time::Instant::now(), std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).max(1);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(p) = all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let Ok(b) = std::fs::read(p) else { continue };
                    read.fetch_add(b.len(), std::sync::atomic::Ordering::Relaxed);
                    let t = String::from_utf8_lossy(&b);
                    for f in scan(&b, &Default::default(), &[]) {
                        let line = f.line.and_then(|l| t.lines().nth(l - 1)).unwrap_or("");
                        println!("{}\t{}:{}\t{:.150}", f.rule, p.display(), f.line.unwrap_or(0), line.trim());
                    }
                }
            });
        }
    });
    println!("files {} bytes {} in {:?} on {threads} threads", all.len(), read.into_inner(), start.elapsed());
}

/// Seconds of each rule over the text of one folder's `.rs` files.
#[test]
#[ignore = "reads a folder named by SCAN_DIR"]
fn speed() {
    let d = std::env::var("SCAN_DIR").unwrap();
    let mut text = String::new();
    for e in std::fs::read_dir(d).unwrap().flatten() {
        if let Ok(t) = std::fs::read_to_string(e.path()) {
            text.push_str(&t)
        }
    }
    while text.len() < 20_000_000 {
        text = text.repeat(2)
    }
    let time = |name: &str, f: &dyn Fn() -> usize| {
        let s = std::time::Instant::now();
        let n = f();
        println!("{name}: {n} in {:?} ({:.0} MB/s)", s.elapsed(), text.len() as f64 / 1e6 / s.elapsed().as_secs_f64());
    };
    time("redact", &|| crate::redact::hits(&text).len());
    time("addresses", &|| addresses(&text).len());
    time("assignments", &|| assignments(&text).len());
    for r in more() {
        time(r.id, &|| r.re.find_iter(&text).count());
    }
    time("all", &|| secrets(&text, &[]).len());
}

fn rules(s: &str) -> Vec<String> {
    let mut r: Vec<String> = secrets(s, &[]).into_iter().map(|(_, r)| r).collect();
    r.sort();
    r.dedup();
    r
}

#[test]
fn secrets_in_many_forms() {
    let assignment = [
        "password=hunter22",
        "password: hunter22",
        "db_password = \"hunter-two\"",
        "PASSWORD='s3cr3t!'",
        "\"api_key\": \"abc123def456\"",
        r#"{\"password\": \"hunter22\"}"#,
        "clientSecret: 'Zq8vXw2Lk9'",
        "password = \"\"\"\nhunter22secret\n\"\"\"",
        "password: |\n  hunter22secret\n",
        "password: >-\n    hunter22secret\nnext: 1",
        "password=\\\n  hunter22secret",
        "password:\n  hunter22secret",
        "PASSWORD=${PASSWORD:-hunter22}",
        "Server=db;User Id=sa;Password=hunter22;",
        "<password>hunter22</password>",
        "mysql --password hunter22x",
        "machine h login me password hunter",
        "secret => 'k9d8f7g6h5'",
        "pwd = \"q1w2e3r4\"",
        "aws_session_token = FwoGZXIvYXdzEBYaD0abc",
        "password = \"p(a)ss1word\"",
        "password: 12345678",
        "credentials['token'] = 'a1b2c3d4e5'",
    ];
    for c in assignment {
        assert!(rules(c).contains(&"secret/assignment".to_string()), "{c}");
    }
    let named = [
        ("postgres://app:hunter@db/x", "secret/url-credentials"),
        ("redis://:hunter22@cache:6379/0", "secret/url-credentials"),
        ("mongodb+srv://me:pw12@c.example.net", "secret/url-credentials"),
        ("aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "secret/aws-secret-key"),
        ("AKIAIOSFODNN7EXAMPLE", "secret/aws-key-id"),
        (
            "DefaultEndpointsProtocol=https;AccountName=x;AccountKey=Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9vYmFy==;",
            "secret/azure-key",
        ),
        ("GOCSPX-abcdefghijklmnopqrstuvwx", "secret/google-oauth"),
        ("-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkq\n-----END PRIVATE KEY-----", "secret/private-key"),
        ("k = \"-----BEGIN RSA PRIVATE KEY-----\\n\" +\n  \"MIIEpAIBAAKCAQEA\"", "secret/private-key"),
        ("-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\n", "secret/private-key"),
        ("PuTTY-User-Key-File-3: ssh-ed25519", "secret/private-key"),
    ];
    for (c, rule) in named {
        assert!(rules(c).contains(&rule.to_string()), "{c}: {:?}", rules(c));
    }
}

#[test]
fn references_placeholders_and_code_pass() {
    for c in [
        "password=$DB_PASSWORD",
        "password: ${DB_PASSWORD}",
        "password: \"${DB_PASSWORD:?no password}\"",
        "password: ${{ secrets.DB_PASSWORD }}",
        "password: {{ vault_password }}",
        "PASSWORD=%DB_PASS%",
        "password = os.environ[\"DB_PASSWORD\"]",
        "password = process.env.DB_PASSWORD",
        "postgres://user:password@localhost/x",
        "postgres://$USER:$PASS@db/x",
        "postgres://app:${DB_PASS}@db/x",
        "password = \"changeme\"",
        "api_key: your-api-key",
        "token: <TOKEN>",
        "password=********",
        "let token = next_token;",
        "pub token: Colon2,",
        "fn login(password: String, token: Token2) -> bool",
        "max_tokens: 100000",
        "tokenizer: \"gpt2-medium-1\"",
        "password_url = \"https://example.com/reset1\"",
        "token_type: \"Bearer\"",
        "\"password\": \"Must have at least 8 characters!\"",
        "secret:\n  name: app-1",
        "private_key = \"/etc/ssl/private/key1.pem\"",
        "public_key = \"AAAAB3NzaC1yc2E12345\"",
        "if password == \"\" { return }",
        "text.starts_with(\"-----BEGIN PRIVATE KEY-----\")",
        "cache_key = \"user:12\"",
        "use a bearer token for authentication",
        "password = f\"{user_password}\"",
    ] {
        assert_eq!(rules(c), Vec::<String>::new(), "{c}");
    }
}

#[test]
fn lines_are_counted() {
    let f = scan(b"a\nb\npassword=hunter22\nAKIAIOSFODNN7EXAMPLE\n", &Default::default(), &[]);
    let got: Vec<_> = f.iter().map(|f| (f.line, f.rule.as_str())).collect();
    assert_eq!(got, vec![(Some(3), "secret/assignment"), (Some(4), "secret/aws-key-id")]);
}
