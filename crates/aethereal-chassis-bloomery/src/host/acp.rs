//! The peer session driver on the native host (ADR-0070): ensures its working directory exists and serves the system's
//! randomness, which each session's bearer of the stack its tools are served on is drawn from, to the host for its
//! runners.

use aethereal_actor::{Randomness, Service};
use aethereal_bloomery_acp::{AcpSessions, AcpSessionsSettings};
use aethereal_chassis_headless::SystemRandomness;
use aethereal_substrate::{Boot, Bootstrapping, Serves, Unbuilt};
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// Native bootstrapper for [`AcpSessions`] on any host serving [`Randomness`] (ADR-0029, ADR-0070).
pub struct NativeAcpSessions;

impl<H> Boot<H> for NativeAcpSessions
where
    H: Serves<Service<dyn Randomness>>,
{
    type Root = AcpSessions;
    const SECTION: &'static str = "bloomery_acp";
    type Settings = AcpSessionsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: AcpSessionsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, AcpSessions>,
    ) -> Result<(), Unbuilt> {
        bootstrap_acp_sessions(settings, cx)
    }
}

/// The peer session driver's bootstrap on a native host, whichever it is: ensures `settings.working_dir` exists as a
/// directory, serves the system's randomness for its bearers, and begins the root (ADR-0070).
///
/// Refuses to start when the working directory cannot be created (for example, when it names a regular file) or when
/// the system's randomness does not open.
///
/// # Errors
///
/// [`Unbuilt::Failed`] when the working directory cannot be ensured or the system's randomness cannot open, or
/// [`Unbuilt::Refused`] when the root was refused as it began.
pub fn bootstrap_acp_sessions<H>(
    settings: AcpSessionsSettings,
    cx: &mut Bootstrapping<'_, H, AcpSessions>,
) -> Result<(), Unbuilt>
where
    H: Serves<Service<dyn Randomness>>,
{
    ensure_working_dir(settings.working_dir.as_str())?;
    let randomness = SystemRandomness::open().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
    cx.serve(Service::<dyn Randomness>::of(Arc::new(randomness)));
    cx.begin(&(), settings)?;

    Ok(())
}

/// Ensures `working_dir` exists on disk as a directory before any ACP agent process is spawned in it.
#[allow(
    clippy::disallowed_methods,
    reason = "host bootstrap ensures the configured ACP working directory exists on disk before spawning any agent"
)]
fn ensure_working_dir(working_dir: &str) -> Result<(), Unbuilt> {
    let path = Path::new(working_dir);
    if !path.is_dir() {
        fs::create_dir_all(path).map_err(|why| Unbuilt::Failed(Box::new(why)))?;
    }

    Ok(())
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "tests create and remove temporary directories outside the engine")]
mod tests {
    use super::ensure_working_dir;
    use std::path::PathBuf;
    use std::{env, fs, process};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let root = env::temp_dir().join(format!("aethereal-acp-working-dir-{}-{name}", process::id()));
            let _ = fs::remove_dir_all(&root);
            Self(root)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_missing_nested_working_dir_and_accepts_existing_dir() {
        // Catches a first-launch or overridden `--journal.root` leaving `bloomery_acp.working_dir` absent on disk, which
        // previously caused every ACP agent launch to fault with `InvalidWorkingDir`.
        let dir = TempDir::new("nested");
        let nested = dir.0.join("sub").join("bloomery");
        let nested_str = nested.to_string_lossy().into_owned();

        assert!(!nested.exists());
        ensure_working_dir(&nested_str).expect("missing nested working dir is created");
        assert!(nested.is_dir());
        ensure_working_dir(&nested_str).expect("existing working dir succeeds");
    }

    #[test]
    fn refuses_working_dir_pointing_at_regular_file() {
        // Catches a misconfigured `bloomery_acp.working_dir` that points to a file failing late on first prompt instead
        // of failing fast at bootstrap.
        let dir = TempDir::new("file");
        fs::create_dir_all(&dir.0).expect("create temp root");
        let file = dir.0.join("not-a-dir");
        fs::write(&file, b"x").expect("write regular file");

        assert!(ensure_working_dir(&file.to_string_lossy()).is_err());
    }
}
