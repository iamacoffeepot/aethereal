//! The workspace's Rust sources, read one way by every check and command that reads them: the files a directory holds
//! ([`walk`]), what a byte scan of one skips ([`literals`]), its code and doc text apart ([`text`]), and the items of a
//! crate's module tree ([`modules`]).

pub mod literals;
#[cfg(test)]
pub mod modules;
#[cfg(test)]
pub mod text;
pub mod walk;
