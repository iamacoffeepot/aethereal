//! The reactors' settings (ADR-0028, ADR-0065).

use super::executor::{ReactorCompiler, ViewCompiler};
use crate::ReactorSet;
use aethereal_actor::Given;
use aethereal_bloomery_journal::{Head, Symbol};
use aethereal_data::{Bound, Plain};
use alloc::string::String;
use core::error::Error;
use core::fmt;

/// The reactors' section, `reactors`: the head their deployment is read from, their bounds, and those of their host's
/// executors (ADR-0065).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.reactor_settings")]
#[settings]
pub struct ReactorSettings {
    /// The symbol of the `Head<ReactorSet>` whose moves deploy views and reactors.
    #[flag]
    pub reactor_set_symbol: String,
    /// The most reactions in flight at once, for one entry.
    #[flag]
    pub most_concurrent_reactions: u32,
    /// The most events one reaction emits.
    #[flag]
    pub most_intents_per_reaction: u32,
    /// The most times one reactor may already appear on an entry's causal chain before reacting again is refused as a
    /// loop.
    #[flag]
    pub most_loop_iterations: u32,
    /// The most causes an entry a reactor reacts to stands behind (acyclic causal DAG ceiling).
    #[flag]
    pub most_causal_depth: u32,
    /// The most entries a view reads, and folds, in one call.
    #[flag]
    pub view_catchup_batch_size: u32,
    /// The fuel a view is given for each call: a fold of a batch, or a round of queries.
    #[flag]
    pub view_fuel_limit: u64,
    /// The most bytes a view's linear memory grows to.
    #[flag]
    pub view_memory_limit_bytes: u64,
    /// The fuel each reaction is given, across all its steps.
    #[flag]
    pub reactor_fuel_limit: u64,
    /// The most bytes a reaction's linear memory grows to.
    #[flag]
    pub reactor_memory_limit_bytes: u64,
    /// The most bytes a view's or reaction's WebAssembly call stack grows to. Its host's alone.
    #[flag]
    pub max_wasm_stack_bytes: u64,
    /// The most elements a pooled reaction's WebAssembly table holds. Its host's alone.
    #[flag]
    pub max_table_elements: u32,
    /// The most bundles the host's executors keep compiled. Its host's alone.
    #[flag]
    pub most_compiled_bundles: u32,
    /// The most bytes a fault's detail keeps: a longer one is cut on a character's boundary.
    #[flag]
    pub most_fault_detail_bytes: u32,
    /// The host-local directory where view snapshots are cached; empty disables disk persistence. Its host's alone.
    #[flag]
    pub view_snapshot_dir: String,
    /// Entries a view folds between snapshot captures; zero disables view snapshotting.
    #[flag]
    pub view_snapshot_every_entries: u32,
    /// The most bytes one view snapshot payload may hold.
    #[flag]
    pub most_view_snapshot_bytes: u64,
    /// The directory the host's executors keep each view and reactor module they compiled in, so another executor, or
    /// the next launch, loads it rather than compiling it again: relative to where the program runs, or absolute; none
    /// when empty, the default. Its host's alone.
    #[flag]
    pub cache_dir: String,
}

impl Default for ReactorSettings {
    fn default() -> Self {
        Self {
            reactor_set_symbol: String::from("reactors/active"),
            most_concurrent_reactions: 8,
            most_intents_per_reaction: 256,
            most_loop_iterations: 16,
            most_causal_depth: 256,
            view_catchup_batch_size: 256,
            view_fuel_limit: 1_000_000_000,
            view_memory_limit_bytes: 64 << 20,
            reactor_fuel_limit: 1_000_000_000,
            reactor_memory_limit_bytes: 64 << 20,
            max_wasm_stack_bytes: 512 << 10,
            max_table_elements: 65_536,
            most_compiled_bundles: 32,
            most_fault_detail_bytes: 4096,
            view_snapshot_dir: String::new(),
            view_snapshot_every_entries: 1024,
            most_view_snapshot_bytes: 16 << 20,
            cache_dir: String::new(),
        }
    }
}

impl ReactorSettings {
    /// What the root is made from: the settings that are its, and not its host's, and no compilers, which its host
    /// hands it with [`ReactorConfig::with_compilers`].
    ///
    /// # Errors
    ///
    /// [`Unfit`] naming the symbol when it is not one, or the first bound that is zero, which nothing could run within.
    pub fn config(&self) -> Result<ReactorConfig, Unfit> {
        Ok(ReactorConfig { bounds: self.bounds()?, views: None, reactors: None })
    }

    /// The bounds the root keeps: the settings that are its, and not its host's.
    ///
    /// # Errors
    ///
    /// [`Unfit`] naming the symbol when it is not one, or the first bound that is zero, which nothing could run within.
    pub fn bounds(&self) -> Result<ReactorBounds, Unfit> {
        let Ok(symbol) = Symbol::parse(&self.reactor_set_symbol) else {
            return Err(Unfit::Symbol);
        };
        let bounds = [
            ("most_concurrent_reactions", u64::from(self.most_concurrent_reactions)),
            ("most_intents_per_reaction", u64::from(self.most_intents_per_reaction)),
            ("view_catchup_batch_size", u64::from(self.view_catchup_batch_size)),
            ("view_fuel_limit", self.view_fuel_limit),
            ("view_memory_limit_bytes", self.view_memory_limit_bytes),
            ("reactor_fuel_limit", self.reactor_fuel_limit),
            ("reactor_memory_limit_bytes", self.reactor_memory_limit_bytes),
            ("max_wasm_stack_bytes", self.max_wasm_stack_bytes),
            ("max_table_elements", u64::from(self.max_table_elements)),
            ("most_compiled_bundles", u64::from(self.most_compiled_bundles)),
        ];
        if let Some((bound, _)) = bounds.iter().find(|(_, value)| *value == 0) {
            return Err(Unfit::Zero(bound));
        }
        let snapshots = if self.view_snapshot_every_entries == 0 {
            ViewSnapshots::Disabled
        } else {
            if self.most_view_snapshot_bytes == 0 {
                return Err(Unfit::Zero("most_view_snapshot_bytes"));
            }
            ViewSnapshots::Enabled {
                every_entries: self.view_snapshot_every_entries,
                most_bytes: self.most_view_snapshot_bytes,
            }
        };

        Ok(ReactorBounds {
            reactor_set_symbol: symbol,
            most_concurrent_reactions: self.most_concurrent_reactions,
            most_intents_per_reaction: self.most_intents_per_reaction,
            most_loop_iterations: self.most_loop_iterations,
            most_causal_depth: self.most_causal_depth,
            view: ViewConfig {
                catchup_batch_size: self.view_catchup_batch_size,
                fuel_limit: self.view_fuel_limit,
                memory_limit_bytes: self.view_memory_limit_bytes,
                most_fault_detail_bytes: self.most_fault_detail_bytes,
                snapshots,
            },
            reactor_fuel_limit: self.reactor_fuel_limit,
            reactor_memory_limit_bytes: self.reactor_memory_limit_bytes,
            most_fault_detail_bytes: self.most_fault_detail_bytes,
        })
    }
}

/// What the reactors' root is made from: its bounds, and the compilers its host hands it, none on a host that compiles
/// no bundle, where every view and every reaction faults that it serves no executor (ADR-0010, ADR-0065).
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactor_config")]
pub struct ReactorConfig {
    pub bounds: ReactorBounds,
    /// What compiles views' bundles, a share of which each view's runner keeps.
    pub views: Option<Given<ViewCompiler>>,
    /// What compiles reactors' bundles.
    pub reactors: Option<Given<ReactorCompiler>>,
}

impl ReactorConfig {
    /// The same config, with `views` to compile views' bundles with and `reactors` to compile reactors' bundles with.
    #[must_use]
    pub fn with_compilers(self, views: Given<ViewCompiler>, reactors: Given<ReactorCompiler>) -> Self {
        Self { views: Some(views), reactors: Some(reactors), ..self }
    }
}

/// The reactors' root's bounds: the head it deploys from, its bounds, and those it runs each reaction and view within.
/// How many bundles its executors keep compiled is its host's.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.reactor_bounds")]
pub struct ReactorBounds {
    /// The symbol of the head whose moves deploy views and reactors.
    pub reactor_set_symbol: Symbol,
    /// The most reactions in flight at once, for one entry.
    pub most_concurrent_reactions: u32,
    /// The most events one reaction emits.
    pub most_intents_per_reaction: u32,
    /// The most times one reactor may already appear on an entry's causal chain.
    pub most_loop_iterations: u32,
    /// The most causes an entry a reactor reacts to stands behind (acyclic causal DAG ceiling).
    pub most_causal_depth: u32,
    /// What each view's runner is made from.
    pub view: ViewConfig,
    /// The fuel each reaction is given.
    pub reactor_fuel_limit: u64,
    /// The most bytes a reaction's linear memory grows to.
    pub reactor_memory_limit_bytes: u64,
    /// The most bytes a fault's detail keeps.
    pub most_fault_detail_bytes: u32,
}

impl ReactorBounds {
    /// The head whose moves deploy views and reactors.
    #[must_use]
    pub const fn reactor_set(&self) -> Head<ReactorSet> {
        Head::new(self.reactor_set_symbol)
    }
}

/// Whether and how a view's runner captures and restores materialized snapshots (ADR-0065).
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.view_snapshots")]
pub enum ViewSnapshots {
    /// Snapshots are disabled; views always fold from `Seq::ZERO`.
    Disabled,
    /// Restores from the latest verified snapshot on open and captures a new snapshot after folding at least
    /// `every_entries` entries (bounded to `most_bytes`).
    Enabled {
        /// Non-zero entry interval between snapshots.
        every_entries: u32,
        /// Non-zero maximum snapshot payload bytes accepted for saving or loading.
        most_bytes: u64,
    },
}

/// What a view's runner runs its view within: its batches, its fuel and memory, its snapshots, and its faults' details.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.view_config")]
pub struct ViewConfig {
    /// The most entries it reads, and folds, in one call.
    pub catchup_batch_size: u32,
    /// The fuel its view is given for each call.
    pub fuel_limit: u64,
    /// The most bytes its view's linear memory grows to.
    pub memory_limit_bytes: u64,
    /// The most bytes a fault's detail keeps.
    pub most_fault_detail_bytes: u32,
    /// Snapshot capture and restore policy.
    pub snapshots: ViewSnapshots,
}

/// Settings no reactors' root runs within (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// `reactor_set_symbol` is not a head's symbol.
    Symbol,
    /// The bound named is zero.
    Zero(&'static str),
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Symbol => f.write_str("the reactors' `reactor_set_symbol` is not a head's symbol"),
            Self::Zero(bound) => write!(f, "the reactors' `{bound}` is zero, which nothing runs within"),
        }
    }
}

impl Error for Unfit {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_bound_or_a_misspelt_symbol_is_refused_and_the_depth_and_detail_may_be_zero() {
        // Catches a check that lets a root begin that can run nothing, one that reads a symbol no head can have, or one
        // that refuses a depth of zero (no reaction to a reaction) or a fault detail kept empty, choices a host may make.
        let changed = |change: fn(&mut ReactorSettings)| {
            let mut settings = ReactorSettings::default();
            change(&mut settings);
            settings.bounds()
        };
        assert_eq!(changed(|settings| settings.reactor_set_symbol = String::from("Not A Symbol")), Err(Unfit::Symbol));
        assert_eq!(
            changed(|settings| settings.most_concurrent_reactions = 0),
            Err(Unfit::Zero("most_concurrent_reactions"))
        );
        assert_eq!(
            changed(|settings| settings.view_catchup_batch_size = 0),
            Err(Unfit::Zero("view_catchup_batch_size"))
        );
        assert_eq!(changed(|settings| settings.reactor_fuel_limit = 0), Err(Unfit::Zero("reactor_fuel_limit")));
        assert_eq!(changed(|settings| settings.max_wasm_stack_bytes = 0), Err(Unfit::Zero("max_wasm_stack_bytes")));
        assert_eq!(changed(|settings| settings.max_table_elements = 0), Err(Unfit::Zero("max_table_elements")));
        assert_eq!(changed(|settings| settings.most_compiled_bundles = 0), Err(Unfit::Zero("most_compiled_bundles")));
        assert!(changed(|settings| settings.most_loop_iterations = 0).is_ok());
        assert!(changed(|settings| settings.most_causal_depth = 0).is_ok());
        assert!(changed(|settings| settings.most_fault_detail_bytes = 0).is_ok());
        assert_eq!(
            changed(|settings| settings.most_view_snapshot_bytes = 0),
            Err(Unfit::Zero("most_view_snapshot_bytes"))
        );
        assert!(
            changed(|settings| {
                settings.view_snapshot_every_entries = 0;
                settings.most_view_snapshot_bytes = 0;
            })
            .is_ok()
        );
    }
}
