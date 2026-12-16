//! `lockmerge::configure_git_dir` with a relative git dir, bare and not: the path is taken against the current
//! directory, not against the git dir git runs in. Its own test binary: it changes the process's directory.

use spruce_vcs_core::lockmerge;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn lockmerge_configure_git_dir_with_relative_git_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "--bare", "r1.git"]);
    git(&root, &["init", "-q", "w"]);
    std::env::set_current_dir(&root).unwrap();
    let exe = Path::new("/opt/it's/spruce");
    for (dir, config) in [("r1.git", "r1.git"), ("w/.git", "w")] {
        lockmerge::configure_git_dir(Path::new(dir), exe).unwrap_or_else(|e| panic!("{dir}: {}", e.message));
        let at = root.join(config);
        assert_eq!(
            git(&at, &["config", "merge.spruce-lock.driver"]),
            "'/opt/it'\\''s/spruce' merge-driver lock %O %A %B %P"
        );
        assert_eq!(
            git(&at, &["config", "merge.spruce-code.driver"]),
            "'/opt/it'\\''s/spruce' merge-driver code %O %A %B %P"
        );
        assert!(git(&at, &["config", "merge.spruce-code.name"]).starts_with("spruce:"));
    }
}
