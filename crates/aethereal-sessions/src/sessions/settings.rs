//! The sessions capability's settings (ADR-0028, ADR-0057): everything a session's container is made from, its
//! limits, and how an idle session is wound down.

use super::effort::Effort;
use crate::Label;
use aethereal_data::Plain;
use core::error::Error;
use core::fmt;
use core::iter;

/// The label key every session's container carries, whose value names the hub that runs it: what a list and the
/// events are filtered by.
pub const HUB_LABEL: &str = "aethereal.sessions";

/// The label key that names a session's container's session, by its number.
pub const SESSION_LABEL: &str = "aethereal.session";

/// The label key a session's bootstrap container alone carries, whose value is its run: a hub that starts again tells
/// it from the session's Claude Code container by it, whatever its record names.
pub const BOOTSTRAP_LABEL: &str = "aethereal.bootstrap";

/// Where the session's home is inside its container, its working directory and its `HOME`.
pub const HOME: &str = "/session/home";

/// Where the session's cargo target directory is inside its container, its `CARGO_TARGET_DIR`.
pub const TARGET: &str = "/session/target";

/// Where the cargo home every session of the hub shares is inside each container, its `CARGO_HOME`.
pub const CARGO: &str = "/session/cargo";

/// What each session is told of where it is, appended to Claude Code's own system prompt: the default of
/// [`SessionsSettings::prompt`], kept beside the session image's Dockerfile.
const PROMPT: &str = include_str!("../../image/prompt.txt");

/// Where the Claude Code binary is inside its container: where the session image's package installs it.
pub const CLAUDE: &str = "/usr/bin/claude";

/// Where the `sccache` binary is inside a session's image: installed from the pinned upstream release.
pub const SCCACHE: &str = "/usr/local/bin/sccache";

/// Where the start script is inside a session's image, the whole command of its bootstrap container: the session image
/// installs it from `aethereal-session-start` beside its Dockerfile. It readies the session's work tree from the hub's
/// repository and exits, 0 once the tree is ready.
pub const START: &str = "/usr/local/bin/aethereal-session-start";

/// The code the start script exits with when a step of its bootstrap fails: sysexits' `EX_CONFIG`.
pub const BOOTSTRAP_FAILED: i64 = 78;

/// The code the start script exits with when a step of its bootstrap runs past its limit: sysexits' `EX_TEMPFAIL`.
pub const BOOTSTRAP_OVERDUE: i64 = 75;

/// The sessions capability's section, `sessions`: what each session's container is made of, and its limits (ADR-0057).
/// Every field of a container comes from here or from the session's number, never from what a caller asked. Where the
/// sessions' records and transcripts are kept is `Files`' setting for its `Save` namespace, and where each home is
/// kept is Docker's.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.sessions.settings")]
#[settings]
pub struct SessionsSettings {
    /// The file of `KEY=VALUE` lines given to each container as its environment: the Claude Code credential. Only its
    /// path is a setting; it is read by the host as each container is made, never through `Files`, and never written
    /// anywhere else.
    #[flag]
    pub credential: String,
    /// The image each container runs: a session image `cargo xtask create-session-image` made on this machine, by
    /// the tag it printed, which holds Claude Code. It holds `/session/home`, `/session/target`, and `/session/cargo`
    /// owned by [`user`](Self::user), which Docker copies into each new volume mounted there; an image without them
    /// leaves each volume root's, and the session cannot write its home.
    #[flag]
    pub image: String,
    /// The model each session runs, stated as print mode otherwise picks its own.
    #[flag]
    pub model: String,
    /// The effort each session's Claude Code spends on a turn, given to it as `--effort`, unless the session was opened
    /// with its own: none for Claude Code's own default, when no `--effort` is given. A flag names it as Claude Code
    /// does, `high`, and a level it does not take is refused as the settings are read.
    #[flag]
    pub effort: Option<Effort>,
    /// The user each container's process runs as, `uid:gid`: the one the image was built for, which owns the
    /// directories its volumes are mounted at.
    #[flag]
    pub user: String,
    /// The sessions' route to the hub's tools, as a container on Docker's default bridge reaches it: the port and
    /// interface of the program's container stack, whose actor layer this capability is (ADR-0035, ADR-0057). Empty
    /// for none.
    #[flag]
    pub hub_url: String,
    /// The hub's repository, as a container on Docker's default bridge reaches it: the sessions' port's `/git`, which
    /// each bootstrap container's start script clones its work tree from, or fetches, and which a session pushes its
    /// own branches to. Given to both of a run's containers as a variable, so neither the script nor the prompt spells
    /// out an address. Empty for none: the start script then readies no work tree.
    #[flag]
    pub git_url: String,
    /// The hub's shared HTTP build cache endpoint for `sccache`, as a container on Docker's default bridge reaches it
    /// (ADR-0057). Empty disables `sccache` in session containers.
    #[flag]
    pub sccache_url: String,
    /// The seconds each step of a bootstrap container's start script is given, before Claude Code's container is
    /// made: its git config, its credential helper, and the clone or the fetch of its work tree. A step that runs past
    /// it fails the bootstrap.
    #[flag]
    pub bootstrap_secs: u32,
    /// The value of the label every container of this hub carries, [`HUB_LABEL`].
    #[flag]
    pub label: String,
    /// More labels every container carries, each `key=value`.
    pub labels: Vec<String>,
    /// The most sessions awake at once, a hibernating or archived session holding no container: a new session, or a
    /// wake, past it is refused, naming the awake ones.
    #[flag]
    pub most_running: u32,
    /// The seconds an awake session with no turn and no background task waits before it is wound down: told, compacted,
    /// and its container stopped, so it hibernates. 55 minutes by default: Claude's prompt cache keeps a session's
    /// context for an hour, so a session idle that long reads its whole context afresh on its next turn whatever the
    /// hub does, and the five minutes left leave the wind-down's own turns, the notice and `/compact`, reading it warm.
    #[flag]
    pub idle_secs: u32,
    /// What the hub tells a session before it compacts it to hibernate: that it is about to be, and nothing of why, as
    /// the same notice comes before a wind-down asked for early as before an idle one; and that it commits and pushes
    /// its work in progress to branches of its own, so the owner and the other sessions see it.
    pub notice: String,
    /// What the hub tells a session whose last container was lost as it wakes, before any line of the owner's: that
    /// its last turn may have been cut short, that its work tree is as that container left it, and that it checks the
    /// tree and pushes what is worth keeping.
    pub lost: String,
    /// What each session is told of where it is, appended to Claude Code's system prompt.
    pub prompt: String,
    /// The seconds the notice's turn, and then the compaction, are each given before the session's container is
    /// stopped anyway.
    #[flag]
    pub wind_down_secs: u32,
    /// The most CPU time a container takes, in thousandths of one CPU.
    #[flag]
    pub millicpus: u32,
    /// The most memory a container holds.
    #[flag]
    pub memory_bytes: u64,
    /// The seconds a container is given to stop before it is killed.
    #[flag]
    pub grace_secs: u32,
    /// The seconds each request of Docker is given, its whole exchange.
    #[flag]
    pub deadline_secs: u32,
}

impl Default for SessionsSettings {
    fn default() -> Self {
        Self {
            credential: String::from("sessions/claude.env"),
            image: String::from("aethereal-session"),
            model: String::from("opus"),
            effort: None,
            user: String::from("1000:1000"),
            hub_url: String::from("http://172.17.0.1:8893/mcp"),
            git_url: String::from("http://172.17.0.1:8893/git"),
            sccache_url: String::from("http://172.17.0.1:8893/sccache"),
            bootstrap_secs: 2 * 60,
            label: String::from("hub"),
            labels: Vec::new(),
            most_running: 4,
            idle_secs: 55 * 60,
            notice: String::from(
                "The hub: this session will be compacted and hibernated next. Before that, write down your loose \
                 threads: unfinished work, open questions, uncommitted changes, and what to pick up next. Then commit \
                 your work in progress in /session/home/work, and push it to a branch under \
                 sessions/$AETHEREAL_SESSION/ named for what it is, not one branch shared by all your work, so the \
                 owner and the other sessions can see it.",
            ),
            lost: String::from(
                "The hub: your last container ended without warning, so your last turn may have been cut short. Your \
                 work tree at /session/home/work is as that container left it. Check it, and push what is worth \
                 keeping to a branch under sessions/$AETHEREAL_SESSION/.",
            ),
            prompt: String::from(PROMPT.trim_end()),
            wind_down_secs: 10 * 60,
            millicpus: 4000,
            memory_bytes: 8 << 30,
            grace_secs: 10,
            deadline_secs: 60,
        }
    }
}

impl SessionsSettings {
    /// The labels every container of this hub carries: the hub's, then each of `labels`.
    ///
    /// # Errors
    ///
    /// The label of `labels` that is not `key=value` with a key.
    pub fn container_labels(&self) -> Result<Vec<Label>, Unlabelled> {
        let hub = Label { key: String::from(HUB_LABEL), value: self.label.clone() };
        let more = self.labels.iter().map(|written| {
            let split = written.split_once('=').filter(|(key, _)| !key.is_empty());
            split
                .map(|(key, value)| Label { key: String::from(key), value: String::from(value) })
                .ok_or_else(|| Unlabelled { label: written.clone() })
        });

        iter::once(Ok(hub)).chain(more).collect()
    }

    /// The label a list and the events are filtered by: the hub's.
    #[must_use]
    pub fn hub_label(&self) -> Label {
        Label { key: String::from(HUB_LABEL), value: self.label.clone() }
    }
}

/// Why the sessions capability did not start: a label of its settings is not `key=value` with a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlabelled {
    /// The label as the settings write it.
    pub label: String,
}

impl fmt::Display for Unlabelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`sessions.labels` holds `{}`, which is not `key=value` with a key", self.label)
    }
}

impl Error for Unlabelled {}
