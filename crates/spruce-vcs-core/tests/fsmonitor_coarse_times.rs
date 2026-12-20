//! A stuck commit that wrote the index is not run again, even when the file system stamped the index with a time
//! a little before spruce started the command: Linux stamps files from a clock that lags by up to a tick (a few
//! ms), and some file systems keep whole seconds. A fake `git` plays the stuck daemon and stamps the index so.

use spruce_vcs_core::git::Git;
use std::path::PathBuf;
use std::time::Duration;

/// `commit` without `-c core.fsmonitor=false` writes the index, stamps it with `$FAKE_STAMP` (perl: a time
/// before now), then hangs; everything with `-c core.fsmonitor=false` answers.
const FAKE: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_LOG"
case "$*" in
  "config --get core.fsmonitor") echo true; exit 0;;
  "fsmonitor--daemon stop") exit 0;;
  *core.fsmonitor=false*--absolute-git-dir*) echo "$FAKE_GITDIR"; exit 0;;
  *core.fsmonitor=false*--git-path*) echo "$FAKE_GITDIR/fsmonitor--daemon.ipc"; exit 0;;
  *core.fsmonitor=false*) echo ok; exit 0;;
esac
case "$*" in commit*)
  : > "$FAKE_GITDIR/index"
  perl -MTime::HiRes=time,utime -e "\$t = $FAKE_STAMP; utime \$t, \$t, \$ARGV[0] or die" "$FAKE_GITDIR/index";;
esac
exec sleep 60
"#;

struct Fake {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    log: PathBuf,
}

impl Fake {
    fn new() -> Fake {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(dir.join("gitdir")).unwrap();
        std::fs::write(dir.join("git"), FAKE).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.join("log");
        Fake { _tmp: tmp, dir, log }
    }

    /// `stamp`: a perl expression for the index's time.
    fn commit(&self, stamp: &str) -> Result<String, spruce_vcs_core::Error> {
        let env = vec![
            ("FAKE_LOG".to_string(), self.log.to_string_lossy().into_owned()),
            ("FAKE_GITDIR".into(), self.dir.join("gitdir").to_string_lossy().into_owned()),
            ("FAKE_STAMP".into(), stamp.into()),
        ];
        let git = Git::with_envs(&self.dir, env)
            .with_program(self.dir.join("git"))
            .with_timeout(Some(Duration::from_millis(300)));
        git.run(&["commit", "-q", "-m", "x"])
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().map(String::from).collect()
    }

    fn check_not_run_again(&self, stamp: &str) {
        let e = self.commit(stamp).unwrap_err();
        assert_eq!(e.slug, "git_timeout", "{e:?}");
        let calls = self.calls();
        assert!(!calls.iter().any(|c| c.ends_with("commit -q -m x") && c.contains("fsmonitor=false")), "{calls:?}");
        assert!(calls.contains(&"fsmonitor--daemon stop".to_string()), "{calls:?}");
    }
}

#[test]
fn an_index_stamped_by_a_clock_a_tick_behind_counts_as_written() {
    // the commit starts within a few ms of spruce's start; the file system's clock is 15 ms behind
    Fake::new().check_not_run_again("time - 0.015");
}

#[test]
fn an_index_stamped_in_whole_seconds_counts_as_written() {
    Fake::new().check_not_run_again("int(time)");
}
