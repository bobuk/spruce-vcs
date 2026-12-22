//! File locks: `spruce lock` / `unlock` / `locks`; locked paths refuse checkpoints, finish and merge of other
//! branches; `[locks] required`; released on merge and close.

mod common;
use common::*;

#[test]
fn locks_keep_other_branches_off_a_file_until_released() {
    let env = Env::new();
    env.ok(&env.root, &["init", "a", "--create-remote", "remote.git"]);
    let a = env.root.join("a");
    let b = env.root.join("b");
    env.ok(&env.root, &["clone", "remote.git", "b"]);
    env.always_fetch(&a);
    env.always_fetch(&b);
    env.ok(&a, &["start", "--name", "art", "New logo"]);
    std::fs::write(a.join("logo.png"), "v1").unwrap();
    env.ok(&a, &["commit", "--push"]);
    let v = env.ok(&a, &["lock", "logo.png", "--reason", "redrawing"]);
    assert_eq!(v["locked"], json!(["logo.png"]));

    env.ok(&b, &["start", "--name", "other", "Other work"]);
    let l = env.ok(&b, &["locks"]);
    assert_eq!(l["locks"][0]["branch"], "art", "{l:#}");
    assert_eq!(l["locks"][0]["reason"], "redrawing");
    std::fs::write(b.join("logo.png"), "mine").unwrap();
    let st = env.ok(&b, &["status"]);
    assert_eq!(st["locks"]["blocking"][0]["path"], "logo.png", "{st:#}");
    let (code, v) = env.spruce(&b, &["commit"]);
    assert_eq!(code, 5, "{v:#}");
    assert_eq!(v["error"]["kind"], "locked");
    assert!(v["error"]["message"].as_str().unwrap().contains("art"));
    let (code, _) = env.spruce(&b, &["lock", "logo.png"]);
    assert_eq!(code, 5);
    let (code, _) = env.spruce(&b, &["unlock", "logo.png"]);
    assert_eq!(code, 5, "someone else's lock");
    std::fs::remove_file(b.join("logo.png")).unwrap();

    // [locks] required
    std::fs::create_dir_all(b.join(".git/spruce")).unwrap();
    std::fs::write(b.join(".git/spruce/config.toml"), "[git]\nfetch_fresh_secs = 0\n[locks]\nrequired = [\"*.psd\"]\n")
        .unwrap();
    std::fs::write(b.join("design.psd"), "psd").unwrap();
    let (code, v) = env.spruce(&b, &["commit"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (5, Some("lock_required")), "{v:#}");
    env.ok(&b, &["lock", "design.psd"]);
    env.ok(&b, &["commit", "--push"]);
    assert_eq!(env.ok(&b, &["status"])["locks"]["held"][0]["path"], "design.psd");

    // a change made before the lock was taken: finish refused until it is released
    std::fs::write(b.join("shared.txt"), "b").unwrap();
    env.ok(&b, &["commit", "--push"]);
    env.ok(&a, &["lock", "shared.txt"]);
    let (code, v) = env.spruce(&b, &["finish", "--desc", "Other"]);
    assert_eq!((code, v["error"]["kind"].as_str()), (5, Some("locked")), "{v:#}");
    env.ok(&a, &["unlock", "shared.txt"]);

    // viewer
    {
        let v = env.viewer(&a, true);
        let (code, page) = v.get("/locks");
        assert!(code == 200 && page.contains("logo.png") && page.contains("design.psd"), "{page}");
        let (_, page) = v.get("/branch/art");
        assert!(page.contains("Locks · 1"));
    }

    // merge releases
    env.ok(&a, &["finish", "--desc", "New logo"]);
    env.ok(&a, &["merge", "art"]);
    let l = env.ok(&b, &["locks"]);
    assert_eq!(l["locks"].as_array().unwrap().len(), 1, "{l:#}");
    assert_eq!(l["locks"][0]["path"], "design.psd");
    env.ok(&b, &["finish", "--desc", "Other"]);
    env.ok(&b, &["merge", "other"]);
    assert_eq!(env.ok(&b, &["locks"])["locks"], json!([]));

    // close releases; --force breaks
    env.ok(&a, &["start", "--name", "t2", "t2"]);
    env.ok(&a, &["lock", "x.txt", "y.txt"]);
    env.ok(&b, &["start", "--name", "t3", "t3"]);
    env.ok(&b, &["unlock", "--force", "y.txt"]);
    env.ok(&a, &["close", "t2"]);
    assert_eq!(env.ok(&b, &["locks"])["locks"], json!([]));
    assert_eq!(env.ok(&a, &["verify"])["violations"], 0);
}
