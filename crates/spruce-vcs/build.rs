//! Bakes the git commit into `spruce --version` when building from a git checkout of spruce itself.
//! Packagers building from a tarball can set SPRUCE_GIT_COMMIT instead.

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").current_dir(dir).args(args).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn main() {
    println!("cargo:rerun-if-env-changed=SPRUCE_GIT_COMMIT");
    let version = env!("CARGO_PKG_VERSION");
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let commit = std::env::var("SPRUCE_GIT_COMMIT").ok().filter(|c| !c.is_empty()).or_else(|| {
        // only our own checkout: a vendored copy inside another repository must not report that repository's commit
        let top = git(&dir, &["rev-parse", "--show-toplevel"])?;
        if Path::new(&top).canonicalize().ok()? != dir.join("../..").canonicalize().ok()? {
            return None;
        }
        // rebuild when HEAD moves (a worktree's HEAD and the branch ref live in different git dirs)
        // (a missing file would make cargo rerun the script on every build, so only existing ones)
        let head_ref = git(&dir, &["symbolic-ref", "-q", "HEAD"]);
        for p in ["HEAD", "packed-refs"].into_iter().chain(head_ref.as_deref()) {
            if let Some(path) = git(&dir, &["rev-parse", "--path-format=absolute", "--git-path", p])
                && Path::new(&path).exists()
            {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        git(&dir, &["rev-parse", "--short=12", "HEAD"])
    });
    let full = match commit {
        Some(c) => format!("{version} ({c})"),
        None => version.to_string(),
    };
    println!("cargo:rustc-env=SPRUCE_VERSION={full}");
}
