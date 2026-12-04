//! A session's containers, made only from the capability's settings and the session's own facts (ADR-0057): each run's
//! bootstrap container, from its number, its run, and the bearer of its route; each run's Claude Code container, from
//! those, the conversation Claude named, the credential, and its drop box; and the named volumes they mount, built from
//! the settings and the number. Nothing a caller asked reaches any of them.

#[cfg(test)]
mod tests;

use super::Bearer;
use super::effort::Effort;
use super::record::Conversation;
use super::settings::{
    BOOTSTRAP_LABEL, CARGO, CLAUDE, HOME, SCCACHE, SESSION_LABEL, START, SessionsSettings, TARGET, Unlabelled,
};
use crate::{Access, Bind, ContainerSpec, CreateVolume, Label, Network, Stdin, Variable, Volume, VolumeName};
use aethereal_data::{Str, text, write_json_string};
use aethereal_store::DROP_BOX;

/// The variable that holds the bearer of a session's route in its container's environment, which its MCP config
/// names, so the bearer is never an argument of its command.
pub const BEARER_VARIABLE: &str = "AETHEREAL_HUB_BEARER";

/// The variable that names a session's container's session, by its number: the start script makes it git's author,
/// and the session's own branches are under `sessions/$AETHEREAL_SESSION/`.
pub const SESSION_VARIABLE: &str = "AETHEREAL_SESSION";

/// The variable that holds the hub's repository's URL, the setting `git_url`, which the start script clones from and
/// the credential helper answers for, in both of a run's containers. Not given when the setting is empty.
pub const GIT_URL_VARIABLE: &str = "AETHEREAL_GIT_URL";

/// The variable that holds the seconds each step of the start script is given, the setting `bootstrap_secs`: given to
/// the bootstrap container alone.
pub const BOOTSTRAP_SECS_VARIABLE: &str = "AETHEREAL_BOOTSTRAP_SECS";

/// What a session's Claude Code container is made for: the session, its run, the conversation it carries on, the
/// effort it was opened with, the credential's variables, the bearer of its route to the hub's tools, and the absolute
/// path of its drop box.
pub struct Made<'a> {
    pub session: u32,
    pub run: u32,
    pub conversation: &'a Conversation,
    /// The effort the session was opened with: none for the settings'.
    pub effort: Option<Effort>,
    pub env: Vec<Variable>,
    pub bearer: Bearer,
    pub drop_box: Str,
}

/// Why a session's container, or a volume it mounts, could not be made from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unmade {
    /// A label of the settings is not `key=value` with a key.
    Unlabelled(Unlabelled),
    /// The settings' label makes no name Docker takes for a volume.
    Unnamed,
}

impl From<Unlabelled> for Unmade {
    fn from(unlabelled: Unlabelled) -> Self {
        Self::Unlabelled(unlabelled)
    }
}

/// Whose a volume a session's container mounts is.
#[derive(Clone, Copy)]
enum Kept {
    /// The session's alone, labelled with its number.
    Own,
    /// Every session's of the hub, labelled with the hub's labels alone.
    Shared,
}

/// A named volume a session's container mounts: its name, where it is mounted, and whose it is.
struct Shelf {
    name: VolumeName,
    target: &'static str,
    kept: Kept,
}

/// The named volumes the session numbered `session` mounts, each named for the hub's label, so two hubs on one daemon
/// never share one: its home, `aethereal-session-<label>-<n>`; its cargo target directory,
/// `aethereal-session-<label>-<n>-target`; and the cargo home every session of the hub shares,
/// `aethereal-cargo-<label>`.
fn shelves(settings: &SessionsSettings, session: u32) -> Result<[Shelf; 3], Unmade> {
    let label = &settings.label;
    let named = |name: String| VolumeName::read(&name).ok_or(Unmade::Unnamed);

    Ok([
        Shelf { name: named(format!("aethereal-session-{label}-{session}"))?, target: HOME, kept: Kept::Own },
        Shelf { name: named(format!("aethereal-session-{label}-{session}-target"))?, target: TARGET, kept: Kept::Own },
        Shelf { name: named(format!("aethereal-cargo-{label}"))?, target: CARGO, kept: Kept::Shared },
    ])
}

/// The requests that make the volumes the session numbered `session` mounts, labelled, in the order they are made.
///
/// # Errors
///
/// As [`Unmade`] says.
pub fn volumes(settings: &SessionsSettings, session: u32) -> Result<Vec<CreateVolume>, Unmade> {
    let own = labels(settings, session)?;
    let shared = settings.container_labels()?;
    let made = shelves(settings, session)?.map(|shelf| {
        let labels = match shelf.kept {
            Kept::Own => own.clone(),
            Kept::Shared => shared.clone(),
        };
        CreateVolume { name: shelf.name, labels }
    });

    Ok(Vec::from(made))
}

/// The labels every container and volume of the session numbered `session` carries: the hub's, the settings', and the
/// session's.
///
/// # Errors
///
/// A label of the settings is not `key=value` with a key.
pub fn labels(settings: &SessionsSettings, session: u32) -> Result<Vec<Label>, Unlabelled> {
    let mut labels = settings.container_labels()?;
    labels.push(Label { key: Str::from_static(SESSION_LABEL), value: text!("{session}") });

    Ok(labels)
}

/// The spec of the bootstrap container of the session numbered `session`'s run `run`, as `settings` say every
/// session's is made: the session image, as the session's user, on its home volume alone, its command the start script
/// alone, which readies the work tree and exits. It is given only what the script needs, the session's number, the
/// repository's URL, each step's limit, and `bearer`, which its git presents to the hub's repository, in its
/// environment, never its command; never the credential, as Claude Code does not run in it, nor the drop box. Its
/// stdin is closed, and it carries the label [`BOOTSTRAP_LABEL`], its run, beside every container's.
///
/// # Errors
///
/// As [`Unmade`] says.
pub fn bootstrap(settings: &SessionsSettings, session: u32, run: u32, bearer: Bearer) -> Result<ContainerSpec, Unmade> {
    let mut variables = vec![variable("HOME", Str::from_static(HOME)), variable(SESSION_VARIABLE, text!("{session}"))];
    if !settings.git_url.is_empty() {
        variables.push(variable(GIT_URL_VARIABLE, settings.git_url.clone()));
    }
    variables.push(variable(BOOTSTRAP_SECS_VARIABLE, text!("{}", settings.bootstrap_secs)));
    variables.push(variable(BEARER_VARIABLE, Str::from_owned(bearer.hex())));
    let [home, _, _] = shelves(settings, session)?;
    let mut labelled = labels(settings, session)?;
    labelled.push(Label { key: Str::from_static(BOOTSTRAP_LABEL), value: text!("{run}") });

    Ok(ContainerSpec {
        name: bootstrap_name(settings, session, run),
        image: settings.image.clone(),
        user: settings.user.clone(),
        working_dir: Str::from_static(HOME),
        command: vec![Str::from_static(START)],
        env: variables,
        binds: Vec::new(),
        volumes: vec![Volume { name: home.name, target: Str::from_static(home.target) }],
        network: Network::Bridge,
        millicpus: settings.millicpus,
        memory_bytes: settings.memory_bytes,
        labels: labelled,
        stdin: Stdin::Closed,
    })
}

/// The spec of the Claude Code container `made` describes, as `settings` say every session's is made.
///
/// # Errors
///
/// As [`Unmade`] says.
pub fn spec(settings: &SessionsSettings, made: Made<'_>) -> Result<ContainerSpec, Unmade> {
    let Made { session, run, conversation, effort, env, bearer, drop_box } = made;
    let places = [("HOME", HOME), ("CARGO_HOME", CARGO), ("CARGO_TARGET_DIR", TARGET)];
    let mut variables: Vec<Variable> =
        places.map(|(name, value)| Variable { name: Str::from_static(name), value: Str::from_static(value) }).to_vec();
    variables.extend(env);
    // The hub's own variables go after the credential's, so a line of its file never stands in for one.
    variables.push(variable(SESSION_VARIABLE, text!("{session}")));
    if !settings.git_url.is_empty() {
        variables.push(variable(GIT_URL_VARIABLE, settings.git_url.clone()));
    }
    variables.push(variable(BEARER_VARIABLE, Str::from_owned(bearer.hex())));
    if !settings.sccache_url.is_empty() {
        variables.push(variable("RUSTC_WRAPPER", Str::from_static(SCCACHE)));
        variables.push(variable("SCCACHE_WEBDAV_ENDPOINT", settings.sccache_url.clone()));
        variables.push(variable("SCCACHE_WEBDAV_DISABLE_CREATE_DIR", text!("true")));
        variables.push(variable("CARGO_INCREMENTAL", text!("0")));
    }
    let volumes =
        shelves(settings, session)?.map(|shelf| Volume { name: shelf.name, target: Str::from_static(shelf.target) });

    Ok(ContainerSpec {
        name: name(settings, session, run),
        image: settings.image.clone(),
        user: settings.user.clone(),
        working_dir: Str::from_static(HOME),
        command: command(settings, conversation, effort),
        env: variables,
        // Claude Code is in the image, so nothing of the machine is bound in but the session's drop box, which the
        // store reads only what the session puts in, never following a link.
        binds: vec![Bind { source: drop_box, target: Str::from_static(DROP_BOX), access: Access::ReadWrite }],
        volumes: Vec::from(volumes),
        // A network of its own: the container reaches the hub's tools only by its route, never the owner's port on the
        // loopback.
        network: Network::Bridge,
        millicpus: settings.millicpus,
        memory_bytes: settings.memory_bytes,
        labels: labels(settings, session)?,
        stdin: Stdin::Kept,
    })
}

/// The name of the Claude Code container of the session numbered `session` for its run `run`,
/// `aethereal-session-<label>-<n>-<run>`: named for the hub's label, so two hubs on one daemon never share one, and
/// known before Docker makes it, so a record written before names it.
#[must_use]
pub fn name(settings: &SessionsSettings, session: u32, run: u32) -> Str {
    text!("aethereal-session-{}-{session}-{run}", settings.label)
}

/// The name of the bootstrap container of the session numbered `session` for its run `run`,
/// `aethereal-session-<label>-<n>-<run>-bootstrap`: its Claude Code container's, which ends in the run's number, so
/// never one of them, with `-bootstrap` after it, and known before Docker makes it, as that one is.
#[must_use]
pub fn bootstrap_name(settings: &SessionsSettings, session: u32, run: u32) -> Str {
    text!("{}-bootstrap", name(settings, session, run))
}

/// The variable `name`, holding `value`.
fn variable(name: &'static str, value: Str) -> Variable {
    Variable { name: Str::from_static(name), value }
}

/// Claude Code in print mode, reading and writing stream-json, on the settings' model, its permissions skipped as the
/// container is the sandbox, told where it is by the settings' prompt, spending the session's `effort`, or the
/// settings' when the session was opened with none, and Claude Code's own default when neither names one, resuming
/// the conversation Claude named, and reaching the hub's tools when the settings name them. Its work tree was readied
/// by the run's bootstrap container.
fn command(settings: &SessionsSettings, conversation: &Conversation, effort: Option<Effort>) -> Vec<Str> {
    let mut command = vec![
        Str::from_static(CLAUDE),
        text!("-p"),
        text!("--input-format"),
        text!("stream-json"),
        text!("--output-format"),
        text!("stream-json"),
        text!("--verbose"),
        text!("--model"),
        settings.model.clone(),
        text!("--dangerously-skip-permissions"),
        text!("--append-system-prompt"),
        settings.prompt.clone(),
    ];
    if let Some(effort) = effort.or(settings.effort) {
        command.extend([text!("--effort"), Str::from_static(effort.as_str())]);
    }
    if let Conversation::Begun(id) = conversation {
        command.extend([text!("--resume"), id.clone()]);
    }
    let reaches_hub = !settings.hub_url.is_empty();
    if reaches_hub {
        command.extend([text!("--mcp-config"), Str::from_owned(mcp_config(&settings.hub_url))]);
    }

    command
}

/// The MCP config that names the hub's tools at `url`, as Claude Code reads one inline: each call bears the session's
/// bearer, which Claude Code reads from the container's environment as it expands `${…}` in a header, so the config
/// names the variable and never the bearer.
fn mcp_config(url: &str) -> String {
    let mut config = String::from(r#"{"mcpServers":{"aethereal":{"type":"http","url":"#);
    write_json_string(url, &mut config);
    config.push_str(r#","headers":{"Authorization":"#);
    write_json_string(&format!("Bearer ${{{BEARER_VARIABLE}}}"), &mut config);
    config.push_str("}}}}");

    config
}
