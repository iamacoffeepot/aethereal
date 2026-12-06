//! What a program is started with: its path, its arguments, the directory it runs in, its environment, whether its
//! stdin and its stdout are connected to a pipe its starter reads and writes, and whether its stderr is kept or
//! streamed (ADR-0040).

use aethereal_data::{Plain, Str};

/// A program to start, as the root hands it to the host's launcher.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.invocation")]
pub struct Invocation {
    /// Where the program is on the host's machine.
    pub program: Str,
    pub args: Vec<Str>,
    /// The directory the program runs in, or the engine's own when none is named.
    pub working_dir: Option<Str>,
    pub environment: Environment,
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stderr,
}

/// The environment a program is started with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.environment")]
pub enum Environment {
    /// The host's own, as the engine's process has it.
    Inherited,
    /// The host's own, without each variable named in `remove`, and with each in `set` set, over the host's when it
    /// has one of that name.
    InheritedWith { set: Vec<Variable>, remove: Vec<Str> },
    /// Exactly these variables: nothing of the host's is passed on.
    Only(Vec<Variable>),
}

/// One variable of an environment.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.variable")]
pub struct Variable {
    pub name: Str,
    pub value: Str,
}

/// What a program's stdin or its stdout is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.stdio")]
pub enum Stdio {
    /// Nothing: its stdin reads to its end at once, and what it writes to its stdout is discarded.
    Closed,
    /// A pipe of its own, whose other end a [`Pipe`](crate::Pipe) serves to its starter.
    Connected,
}

/// What becomes of what a program writes to its stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.process.stderr")]
pub enum Stderr {
    /// The launcher keeps its head and its tail, each bounded, and they are told in [`Exited`](crate::Exited).
    Captured,
    /// A pipe of its own, whose other end a read-only [`Pipe`](crate::Pipe) streams to its starter as the program
    /// runs; [`Exited`](crate::Exited) then tells an empty stderr.
    Connected,
}
