//! A missing or stale helper fails the turn; a repaired one serves the next.
use std::path::{Path, PathBuf};

use super::world::{Defaults, World};
use crate::common::{MASTER_EXE, helper_exe};

/// An install directory on the file system of the build.
struct Install(tempfile::TempDir);

impl Install {
    fn new() -> Self {
        let install = Self(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap());
        std::fs::hard_link(MASTER_EXE, install.master()).unwrap();
        install
    }

    fn master(&self) -> PathBuf {
        self.0.path().join("hn-code-master")
    }

    fn helper(&self) -> PathBuf {
        self.0.path().join("hn-code-script-host")
    }

    /// Replaces the helper in one step, as an installer does.
    fn put_helper(&self, bytes: &[u8]) {
        let new = self.0.path().join("new");
        std::fs::write(&new, bytes).unwrap();
        make_executable(&new);
        std::fs::rename(new, self.helper()).unwrap();
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The real helper under another build identity.
fn stale(helper: &[u8]) -> Vec<u8> {
    const MARK: &[u8] = b":monty-275ef38d:frame-";
    let mut bytes = helper.to_vec();
    let mut patched = 0;
    for start in 0..helper.len() - MARK.len() {
        if helper[start..].starts_with(MARK) {
            bytes[start + MARK.len()] = b'0';
            patched += 1;
        }
    }
    assert!(patched > 0, "the helper names its build");
    bytes
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_then_stale_helper_fails_turns_until_it_is_repaired() {
    let good = std::fs::read(helper_exe()).unwrap();
    let install = Install::new();
    let mut world = World::with_master(&install.master(), Defaults::Allow).await;
    let session = world.session("agent").await;
    let code = "await tools.write(path='made', content='')\nprint('works')";
    for helper in [None, Some(stale(&good))] {
        if let Some(bytes) = &helper {
            install.put_helper(bytes);
        }
        world.model.script(code);
        let turn = world.turn(&session).await;
        assert_eq!(turn.finished()["outcome"], "failed", "{turn:?}");
        let message = turn.finished()["message"].as_str().unwrap();
        assert!(message.contains("reinstall hn-code"), "{message}");
        assert!(!world.exists("made"));
        assert_eq!(world.helpers(), 0);
    }
    install.put_helper(&good);
    let told = world.script(&session, code).await;
    assert!(told.contains("works"), "{told}");
    assert!(world.exists("made"));
    world.stop().await;
}
