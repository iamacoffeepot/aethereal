//! Docker's replies read as typed answers (ADR-0057): a success as what it carries, and an error status as a named
//! case, with the message Docker gave.

#[cfg(test)]
mod tests;

use super::{
    Acted, ContainerId, ContainerState, Created, DockerError, Inspected, Label, Listed, Listing, Phase, Variable,
    VariableRead, VolumeCreated,
};
use aethereal_data::{Budget, JsonView, Str, read_json};
use core::str;

/// What an error status Docker answered with says: not found, a conflict, or another, each with Docker's message.
pub(super) fn error(status: u16, body: &[u8]) -> DockerError {
    let message = message(body);
    match status {
        404 => DockerError::NotFound { message },
        409 => DockerError::Conflict { message },
        _ => DockerError::Refused { status, message },
    }
}

/// The message of an error Docker answered with: its body's `message`, or, when the body is not Docker's JSON, its
/// text as it came.
fn message(body: &[u8]) -> Str {
    let written = String::from_utf8_lossy(body);
    let read = read_json(&written, &mut Budget::for_json(&written)).ok();
    let said = read.as_ref().and_then(|read| JsonView::root(read).field("message")?.text());

    Str::copy_str(said.unwrap_or_else(|| written.trim()))
}

/// What a create came to: `201` with the new container's id.
pub(super) fn created(status: u16, body: &[u8]) -> Created {
    if status != 201 {
        return Created::Failed(error(status, body));
    }
    let id = read(body, |root| root.field("Id")?.text().and_then(ContainerId::read));

    id.map_or(Created::Failed(DockerError::Malformed), Created::Made)
}

/// What a start, a stop, a kill, or a remove came to: `204` done, and `304` when there was nothing to do.
pub(super) fn acted(status: u16, body: &[u8]) -> Acted {
    match status {
        204 => Acted::Done,
        304 => Acted::Unchanged,
        _ => Acted::Failed(error(status, body)),
    }
}

/// What an inspect came to: `200` with the container's `State`.
pub(super) fn inspected(status: u16, body: &[u8]) -> Inspected {
    if status != 200 {
        return Inspected::Failed(error(status, body));
    }
    let state = read(body, |root| root.field("State").and_then(container_state));

    state.map_or(Inspected::Failed(DockerError::Malformed), Inspected::State)
}

/// What a read of the variable `name` came to: `200` with the container's `Config.Env`, each `NAME=value`, which sets
/// it when one of them is named `name`. An environment Docker writes as `null` sets nothing. No other variable is
/// read, so nothing else of the environment, which holds secrets, is kept.
pub(super) fn variable_read(status: u16, body: &[u8], name: &str) -> VariableRead {
    if status != 200 {
        return VariableRead::Failed(error(status, body));
    }
    let read = read(body, |root| {
        let env = root.field("Config")?.field("Env")?;
        let variables = match env.elements() {
            None if env.is_null() => Vec::new(),
            elements => elements?.map(|variable| variable.text()).collect::<Option<Vec<_>>>()?,
        };
        let value = variables.into_iter().find_map(|variable| value_of(variable, name));
        let set = value.map(|value| Variable { name: Str::copy_str(name), value: Str::copy_str(value) });

        Some(set.map_or(VariableRead::Unset, VariableRead::Set))
    });

    read.unwrap_or(VariableRead::Failed(DockerError::Malformed))
}

/// The value `variable`, a `NAME=value` of an environment, sets `name` to: none when it names another.
fn value_of<'v>(variable: &'v str, name: &str) -> Option<&'v str> {
    let (named, value) = variable.split_once('=')?;

    (named == name).then_some(value)
}

/// What a volume's create came to: `201`, whether Docker made it or had it already.
pub(super) fn volume_created(status: u16, body: &[u8]) -> VolumeCreated {
    if status != 201 {
        return VolumeCreated::Failed(error(status, body));
    }

    VolumeCreated::Made
}

/// What a list came to: `200` with an array of the containers found.
pub(super) fn listed(status: u16, body: &[u8]) -> Listed {
    if status != 200 {
        return Listed::Failed(error(status, body));
    }
    let listings = read(body, |root| root.elements()?.map(listing).collect::<Option<Vec<_>>>());

    listings.map_or(Listed::Failed(DockerError::Malformed), Listed::Containers)
}

/// What `reading` reads from the root of `body` as JSON: none when it is not JSON, or `reading` finds none.
fn read<T>(body: &[u8], reading: impl FnOnce(JsonView<'_, '_>) -> Option<T>) -> Option<T> {
    let written = str::from_utf8(body).ok()?;
    let read = read_json(written, &mut Budget::for_json(written)).ok()?;

    reading(JsonView::root(&read))
}

/// A container's `State`, as an inspect writes it.
fn container_state(state: JsonView<'_, '_>) -> Option<ContainerState> {
    let status = state.field("Status")?.text()?;
    let code = state.field("ExitCode")?.i64()?;
    let oom_killed = state.field("OOMKilled")?.boolean()?;
    let read = match phase(status)? {
        Phase::Created => ContainerState::Created,
        Phase::Running => ContainerState::Running,
        Phase::Paused => ContainerState::Paused,
        Phase::Restarting => ContainerState::Restarting,
        Phase::Removing => ContainerState::Removing,
        Phase::Exited => ContainerState::Exited { code, oom_killed },
        Phase::Dead => ContainerState::Dead { code, oom_killed },
    };

    Some(read)
}

/// One container of a list.
fn listing(container: JsonView<'_, '_>) -> Option<Listing> {
    let id = container.field("Id")?.text().and_then(ContainerId::read)?;
    let name = container.field("Names")?.elements()?.next()?.text()?;
    let phase = container.field("State")?.text().and_then(phase)?;
    let labels = container
        .field("Labels")?
        .members()?
        .map(|(key, value)| Some(Label { key: Str::copy_str(key), value: value.str()? }))
        .collect::<Option<Vec<_>>>()?;

    Some(Listing { id, name: Str::copy_str(name.trim_start_matches('/')), phase, labels })
}

/// The phase Docker's name for a container's state names: none for a name it has not used.
fn phase(status: &str) -> Option<Phase> {
    let phase = match status {
        "created" => Phase::Created,
        "running" => Phase::Running,
        "paused" => Phase::Paused,
        "restarting" => Phase::Restarting,
        "removing" => Phase::Removing,
        "exited" => Phase::Exited,
        "dead" => Phase::Dead,
        _ => return None,
    };

    Some(phase)
}
