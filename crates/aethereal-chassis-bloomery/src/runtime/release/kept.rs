//! What a launch keeps of the guests a user deployed over the ones this binary bundles (Bloomery ADR-0003, §2.3).
//!
//! [`BUNDLED_GUESTS`] points at what a binary last installed under each key it ships. A key that stands at anything else
//! was deployed by the user, and is kept: across a relaunch, and across an upgrade that ships another version of it,
//! which [`KeptGuests`] then tells. A kept guest not built for this binary is the one exception, and the shipped one
//! stands in for it.

use aethereal_bloomery_journal::{Blob, Head, KindSchema, Ref, Seq, Symbol};
use aethereal_bloomery_program::{ProgramName, read_manifest};
use aethereal_bloomery_reactor::{
    ReactorName, ReactorRef, ReactorSet, ViewName, ViewRef, read_reactor_manifest, read_view_manifest,
};
use aethereal_data::{FixedStr, KindId, Plain, Str, text};
use std::collections::{BTreeMap, BTreeSet};

/// The head pointing at the [`BundledGuests`] the last binary to install any recorded.
pub const BUNDLED_GUESTS: Head<BundledGuests> = Head::new(Symbol::new("bloomery/bundled"));

/// The module under each key of a set of guest bundles.
pub type Bundles = BTreeMap<FixedStr<64>, Ref<Blob>>;

/// The guests of each set a launch installs into, by key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.guest_sets")]
pub struct GuestSets {
    pub programs: Bundles,
    pub screens: Bundles,
    pub stages: Bundles,
    pub agents: Bundles,
    pub reactors: ReactorSet,
}

/// What a binary last installed of the guests it bundles, and since when.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundled_guests")]
pub struct BundledGuests {
    /// Every guest it ships, those whose place the user's kept among them.
    pub guests: GuestSets,
    /// The journal's head as a binary that ships these first launched over it: whatever was built before was built for
    /// another. What a guest is built from besides its own source, the kinds of its mail among it, changes its module.
    pub since: Seq,
}

/// The kinds one view or program is asked and answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.guest_form")]
pub struct GuestForm {
    asked: KindId,
    answers: KindId,
}

impl GuestForm {
    const fn of(asked: &KindSchema, answers: &KindSchema) -> Self {
        Self { asked: asked.kind_id, answers: answers.kind_id }
    }
}

/// What a bundle of programs, views, or reactors says of itself that decides whether this binary can ask it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.guest_facts")]
pub struct GuestFacts {
    pub programs: BTreeMap<ProgramName, GuestForm>,
    pub views: BTreeMap<ViewName, GuestForm>,
    /// The views each of its reactors reads.
    pub reactors: BTreeMap<ReactorName, Vec<ViewName>>,
}

impl GuestFacts {
    /// What the module `wasm` says of itself: nothing of a section it lacks, or that does not read here.
    #[must_use]
    pub fn of(wasm: &[u8]) -> Self {
        let programs = read_manifest(wasm).map(|manifest| manifest.programs).unwrap_or_default();
        let views = read_view_manifest(wasm).map(|manifest| manifest.views).unwrap_or_default();
        let reactors = read_reactor_manifest(wasm).map(|manifest| manifest.reactors).unwrap_or_default();

        Self {
            programs: programs.iter().map(|it| (it.name, GuestForm::of(&it.input, &it.result))).collect(),
            views: views.iter().map(|it| (it.name, GuestForm::of(&it.query, &it.answer))).collect(),
            reactors: reactors.into_iter().map(|it| (it.name, it.reads)).collect(),
        }
    }
}

/// What each guest module read for a launch says of itself.
pub type Facts = BTreeMap<Ref<Blob>, GuestFacts>;

/// A module a build linked, and the position the build was requested at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.linked_module")]
pub struct LinkedModule {
    pub module: Ref<Blob>,
    pub built: Seq,
}

/// Where a module built from the user's source stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.built_module")]
pub enum BuiltModule {
    /// A deploy of it stands, and this is the last build of its crate and tree.
    Deployed(LinkedModule),
    /// No deploy of it stands: each was rolled back, though a set may still name it.
    Withdrawn,
}

/// A stage or an agent of the user's that was not built for this binary.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.stale_guest")]
pub struct StaleGuest {
    pub name: Str,
    pub module: Ref<Blob>,
    pub meanwhile: Meanwhile,
}

/// What runs under a stale guest's key until it is rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.stale_guest_meanwhile")]
pub enum Meanwhile {
    /// The one this binary ships.
    Shipped,
    /// The stale one, as this binary ships none.
    Stale,
}

/// What a launch did with the guests the user deployed over bundled ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.kept_guests")]
pub struct KeptGuests {
    /// Each guest of the user's in whose place this binary, launched for the first time, ships another version than the
    /// one before it.
    pub updates: Vec<Str>,
    /// Each view, reactor, and program bundle of the user's this binary cannot run, whose place the shipped one takes.
    pub replaced: Vec<Str>,
    /// The user's stages and agents that were not built for this binary, to be rebuilt.
    pub stale: Vec<StaleGuest>,
}

/// The guests this binary ships, and what their modules say of themselves.
#[derive(Debug, Clone, Default)]
pub struct ShippedGuests {
    pub guests: GuestSets,
    pub facts: Facts,
}

/// What stands live as a launch starts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.live_guests")]
pub struct LiveGuests {
    pub sets: GuestSets,
    /// The module the user last deployed of each crate, by its name: what a stage, an agent, or a screen of the crate is
    /// to run, whatever its set says.
    pub deployed: Bundles,
    /// Where each module built in this journal stands.
    pub built: BTreeMap<Ref<Blob>, BuiltModule>,
    /// The journal's head.
    pub head: Seq,
}

/// What is to stand once the launch has installed what it ships.
#[derive(Debug, Clone)]
pub struct NextGuests {
    pub sets: GuestSets,
    /// What this binary has now installed, for the next launch to tell the user's guests by.
    pub installed: BundledGuests,
    pub kept: KeptGuests,
}

/// The crate each bundled screen is built from, by its key in the release.
const SCREEN_CRATES: [(&str, &str); 5] = [
    (super::DEFAULT_SHELL_SCREEN, "aethereal-bloomery-desk"),
    (super::BACKDROP_SCREEN, "aethereal-bloomery-backdrop"),
    (super::COLONY_PANEL_SCREEN, "aethereal-bloomery-colony"),
    (super::HISTORY_PANEL_SCREEN, "aethereal-bloomery-history"),
    (super::SETTINGS_PANEL_SCREEN, "aethereal-bloomery-settings"),
];

/// Nothing, installed in a journal from its start.
impl Default for BundledGuests {
    fn default() -> Self {
        Self { guests: GuestSets::default(), since: Seq::ZERO }
    }
}

/// None, in a journal that holds nothing.
impl Default for LiveGuests {
    fn default() -> Self {
        Self { sets: GuestSets::default(), deployed: Bundles::new(), built: BTreeMap::new(), head: Seq::ZERO }
    }
}

impl LiveGuests {
    /// The live sets, each stage, agent, and screen as the user last deployed its crate, or as that was rebuilt since:
    /// where the one standing was rolled back, what was last `installed` there.
    fn as_deployed(&self, installed: &GuestSets) -> GuestSets {
        let stands = |name: &str, live: Ref<Blob>, installed: Option<&Ref<Blob>>| {
            let deployed = FixedStr::try_from(name).ok().and_then(|name| self.deployed.get(&name));
            let module = deployed.copied().unwrap_or(live);
            match self.built.get(&module) {
                Some(BuiltModule::Deployed(last)) => last.module,
                Some(BuiltModule::Withdrawn) => installed.copied().unwrap_or(live),
                None => module,
            }
        };

        let mut sets = self.sets.clone();
        for (key, module) in &mut sets.screens {
            *module = stands(screen_crate(key), *module, installed.screens.get(key));
        }
        for (key, module) in &mut sets.stages {
            *module = stands(key.as_str(), *module, installed.stages.get(key));
        }
        for (key, module) in &mut sets.agents {
            *module = stands(key.as_str(), *module, installed.agents.get(key));
        }

        sets
    }

    /// Whether `module` was not built for a binary that first launched at `since`, as far as the journal tells.
    fn is_stale(&self, module: &Ref<Blob>, since: Seq) -> bool {
        match self.built.get(module) {
            Some(BuiltModule::Deployed(last)) => last.built <= since,
            Some(BuiltModule::Withdrawn) => false,
            None => true,
        }
    }
}

fn screen_crate(key: &FixedStr<64>) -> &str {
    SCREEN_CRATES.iter().find(|(screen, _)| *screen == key.as_str()).map_or(key.as_str(), |(_, name)| name)
}

/// A bundle's name without the prefix every crate of the workspace shares.
fn short_name(key: &str) -> Str {
    Str::copy_str(key.strip_prefix("aethereal-bloomery-").unwrap_or(key))
}

/// The guests of one set as a binary last installed them, and as this one ships them.
struct Shipment<'a, K, V> {
    installed: &'a BTreeMap<K, V>,
    shipped: &'a BTreeMap<K, V>,
}

/// The keys of a set where the user's guest met a shipped one.
struct Met<K> {
    /// The user's stays, and another version is shipped than was last installed.
    updates: Vec<K>,
    /// The user's does not run here, and the shipped one takes its place.
    gave_way: Vec<K>,
}

impl<K: Ord + Copy, V: Copy + PartialEq> Shipment<'_, K, V> {
    /// Whether `guest`, standing under `key`, is the user's: neither what was last installed there nor what is shipped.
    fn is_users(&self, key: &K, guest: &V) -> bool {
        let was_installed = self.installed.get(key) == Some(guest);
        let is_shipped = self.shipped.get(key) == Some(guest);

        !(was_installed || is_shipped)
    }

    /// Whether another version is shipped for `key` than was last installed there. Where none is, what the user deployed
    /// there was deployed beside guests that ask it as this binary's do.
    fn is_update(&self, key: &K) -> bool {
        self.installed.get(key) != self.shipped.get(key)
    }

    /// Puts each guest shipped in its place in `live`, unless the user's stands there and `fits` this binary.
    fn install(&self, live: &mut BTreeMap<K, V>, fits: impl Fn(&K, &V) -> bool) -> Met<K> {
        let mut met = Met { updates: Vec::new(), gave_way: Vec::new() };
        for (&key, &guest) in self.shipped {
            let users = live.get(&key).copied().filter(|stands| self.is_users(&key, stands));
            match users {
                Some(users) if fits(&key, &users) => {
                    met.updates.extend(self.is_update(&key).then_some(key));
                    continue;
                }
                Some(_) => met.gave_way.push(key),
                None => {}
            }
            live.insert(key, guest);
        }

        met
    }
}

impl KeptGuests {
    /// Tells of each guest `met` holds the key of, by its `name`.
    fn tell<K>(&mut self, met: &Met<K>, name: impl Fn(&K) -> Str) {
        self.updates.extend(met.updates.iter().map(&name));
        self.replaced.extend(met.gave_way.iter().map(&name));
    }
}

/// Every bundle in `live` whose own word decides what becomes of it: a program bundle that is not what was `installed`
/// under its key, and once a view or a reactor is the user's, every module of their set, as a reactor is told by the
/// views it was deployed beside.
#[must_use]
pub fn undecided(live: &GuestSets, installed: &GuestSets) -> BTreeSet<Ref<Blob>> {
    let programs = live.programs.iter().filter(|(key, module)| installed.programs.get(*key) != Some(*module));
    let mut modules: BTreeSet<Ref<Blob>> = programs.map(|(_, &module)| module).collect();

    if live.reactors != installed.reactors {
        modules.extend(live.reactors.views.values().map(|view| view.bundle));
        modules.extend(live.reactors.reactors.values().map(|reactor| reactor.bundle));
    }

    modules
}

/// What is to stand in place of `live`, of which `installed` was last installed by a binary, on one that ships
/// `shipped`. `facts` holds what each module [`undecided`] named says of itself, and nothing of one that did not read.
///
/// An update is told by the first launch of the binary that ships it, which then counts as installed.
#[must_use]
pub fn settle(live: &LiveGuests, installed: &BundledGuests, shipped: &ShippedGuests, facts: &Facts) -> NextGuests {
    let BundledGuests { guests: before, since } = installed;
    let ships = &shipped.guests;
    let is_same_binary = before == ships;
    let since = if is_same_binary {
        *since
    } else {
        live.head
    };
    let (mut sets, mut kept) = (live.as_deployed(before), KeptGuests::default());

    settle_programs(&mut sets, before, shipped, facts, &mut kept);
    settle_reactor_set(&mut sets, before, shipped, facts, &mut kept);
    // No set holds a screen of the user's: it is published over the release's, as it was deployed.
    let screens = Shipment { installed: &before.screens, shipped: &ships.screens };
    kept.tell(&screens.install(&mut sets.screens, |_, _| true), |key| short_name(screen_crate(key)));
    let is_stale = |module: &Ref<Blob>| live.is_stale(module, since);
    let stages = Shipment { installed: &before.stages, shipped: &ships.stages };
    settle_actors(&mut sets.stages, &stages, is_stale, &mut kept);
    let agents = Shipment { installed: &before.agents, shipped: &ships.agents };
    settle_actors(&mut sets.agents, &agents, is_stale, &mut kept);

    NextGuests { sets, installed: BundledGuests { guests: ships.clone(), since }, kept }
}

/// The programs: one of the user's runs here when each program it and the shipped bundle both hold takes and makes the
/// same kinds in both, as those are what asks for it was compiled with.
fn settle_programs(
    sets: &mut GuestSets,
    before: &GuestSets,
    shipped: &ShippedGuests,
    facts: &Facts,
    kept: &mut KeptGuests,
) {
    let programs = Shipment { installed: &before.programs, shipped: &shipped.guests.programs };
    let asked_alike = |key: &FixedStr<64>, module: &Ref<Blob>| {
        let users = facts.get(module).map(|facts| &facts.programs).filter(|programs| !programs.is_empty());
        let ships = programs.shipped.get(key).and_then(|module| shipped.facts.get(module));
        let is_alike = users.zip(ships).is_some_and(|(users, ships)| {
            users.iter().all(|(name, form)| ships.programs.get(name).is_none_or(|ships| ships == form))
        });

        !programs.is_update(key) || is_alike
    };

    kept.tell(&programs.install(&mut sets.programs, asked_alike), |key| text!("{key} programs"));
}

/// The stages, or the agents, standing as `live`: one of the user's stays unless it `is_stale`.
///
/// One built for another binary is not left live, though the engine may well run it: a kind of mail whose layout changed
/// since has another id, so the guest would never hear it, and nothing would say so. It is rebuilt, and what this binary
/// ships stands in until then. Under a key it ships none for, the stale one does.
fn settle_actors(
    live: &mut Bundles,
    shipment: &Shipment<'_, FixedStr<64>, Ref<Blob>>,
    is_stale: impl Fn(&Ref<Blob>) -> bool,
    kept: &mut KeptGuests,
) {
    let deployed = live.clone();
    let Met { updates, gave_way } = shipment.install(live, |_, module| !is_stale(module));
    let to_come = gave_way.iter().filter(|key| shipment.is_update(key));
    kept.updates.extend(updates.iter().chain(to_come).map(|key| short_name(key.as_str())));

    let stale = |key: &FixedStr<64>, meanwhile| {
        let (name, module) = (short_name(key.as_str()), deployed[key]);
        StaleGuest { name, module, meanwhile }
    };
    kept.stale.extend(gave_way.iter().map(|key| stale(key, Meanwhile::Shipped)));
    let own = deployed.iter().filter(|(key, module)| !shipment.shipped.contains_key(*key) && is_stale(module));
    kept.stale.extend(own.map(|(key, _)| stale(key, Meanwhile::Stale)));
}

/// The views, then the reactors that read them.
///
/// A view of the user's runs here when it is asked and answers in the kinds the shipped one is, which is how this
/// binary asks it. A reactor of the user's does when each view it reads is still asked and answers as the one it was
/// deployed beside. One this binary no longer ships, and the user never changed, goes; its views stay while a reactor
/// of the user's may read them, as a set with a reactor that reads a view it lacks is refused whole (ADR-0065).
fn settle_reactor_set(
    sets: &mut GuestSets,
    before: &GuestSets,
    shipped: &ShippedGuests,
    facts: &Facts,
    kept: &mut KeptGuests,
) {
    let ships = &shipped.guests.reactors;
    let deployed_beside = sets.reactors.views.clone();
    let ReactorSet { views: live_views, reactors: live_reactors, .. } = &mut sets.reactors;
    let form = |view: Option<&ViewRef>| {
        let view = view?;
        let module = shipped.facts.get(&view.bundle).or_else(|| facts.get(&view.bundle))?;
        module.views.get(&view.name).copied()
    };

    let views = Shipment { installed: &before.reactors.views, shipped: &ships.views };
    let asked_alike = |name: &ViewName, view: &ViewRef| {
        let form_here = form(Some(view));
        let is_alike = form_here.is_some() && form_here == form(ships.views.get(name));

        !views.is_update(name) || is_alike
    };
    kept.tell(&views.install(live_views, asked_alike), |name| Str::copy_str(name.as_str()));

    let reactors = Shipment { installed: &before.reactors.reactors, shipped: &ships.reactors };
    let reads_alike = |name: &ReactorName, reactor: &ReactorRef| {
        let reads = facts.get(&reactor.bundle).and_then(|facts| facts.reactors.get(&reactor.name));
        let is_alike = reads.is_some_and(|reads| {
            reads.iter().all(|view| form(deployed_beside.get(view)) == form(live_views.get(view)))
        });

        !reactors.is_update(name) || is_alike
    };
    kept.tell(&reactors.install(live_reactors, reads_alike), |name| Str::copy_str(name.as_str()));

    live_reactors.retain(|name, reactor| ships.reactors.contains_key(name) || reactors.is_users(name, reactor));
    let may_read = live_reactors.iter().any(|(name, reactor)| reactors.is_users(name, reactor));
    live_views.retain(|name, view| may_read || ships.views.contains_key(name) || views.is_users(name, view));
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::Batch;
    use aethereal_data::KindName;

    fn blob(name: &str) -> Ref<Blob> {
        Batch::new().stage(&Blob(name.as_bytes().to_vec())).expect("a blob stages")
    }

    fn key(name: &str) -> FixedStr<64> {
        FixedStr::try_from(name).expect("a key")
    }

    fn bundles(entries: &[(&str, &str)]) -> Bundles {
        entries.iter().map(|(name, module)| (key(name), blob(module))).collect()
    }

    /// The stage set of Pong and Sandbox at the modules named.
    fn stages(pong: &str, sandbox: &str) -> GuestSets {
        GuestSets { stages: bundles(&[("pong", pong), ("sandbox", sandbox)]), ..GuestSets::default() }
    }

    /// What a binary that bundles `guests` ships.
    fn ships(guests: GuestSets) -> ShippedGuests {
        ShippedGuests { guests, facts: Facts::new() }
    }

    /// What `shipped`'s binary recorded as it first launched over a journal whose head was `since`.
    fn recorded(shipped: &ShippedGuests, since: u64) -> BundledGuests {
        BundledGuests { guests: shipped.guests.clone(), since: Seq::new(since) }
    }

    /// The module `name`, last built at `built` from a tree whose deploy stands.
    fn built(name: &str, built: u64) -> (Ref<Blob>, BuiltModule) {
        let last = LinkedModule { module: blob(name), built: Seq::new(built) };
        (last.module, BuiltModule::Deployed(last))
    }

    /// What a module of the views `named` says of itself, each answering in the kind beside it.
    fn views(named: &[(ViewName, &'static str)]) -> GuestFacts {
        let schema = KindSchema::of::<Blob>();
        let id = |name| KindId::from_description(&KindName::new(name), &schema.schema);
        let form = |answers| GuestForm { asked: id("test.query"), answers: id(answers) };
        let views = named.iter().map(|(name, answers)| (*name, form(*answers))).collect();

        GuestFacts { views, ..GuestFacts::default() }
    }

    fn view(name: ViewName, module: &str) -> (ViewName, ViewRef) {
        (name, ViewRef { bundle: blob(module), name })
    }

    fn reactor(name: ReactorName, module: &str) -> (ReactorName, ReactorRef) {
        (name, ReactorRef { bundle: blob(module), name, config: None })
    }

    /// The next launch's journal, its head at `head`: what this one left live and installed, and where the modules built
    /// in it stand.
    fn relaunch(next: NextGuests, head: u64, built: &[(Ref<Blob>, BuiltModule)]) -> (LiveGuests, BundledGuests) {
        let built = built.iter().copied().collect();
        (LiveGuests { sets: next.sets, built, head: Seq::new(head), ..LiveGuests::default() }, next.installed)
    }

    #[test]
    fn a_user_s_stage_stays_over_relaunches_and_is_rebuilt_over_an_upgrade() {
        // Catches a deployed stage taken for a stale bundled one, by the same binary or by the next; one kept over an
        // upgrade as it was built, deaf to mail whose kind has changed; one left out for good though it was rebuilt; an
        // update of it gone untold, or told at every launch; and a stage never deployed over left behind by an upgrade.
        let (first, second) = (ships(stages("pong 1", "sandbox 1")), ships(stages("pong 2", "sandbox 2")));
        let live = LiveGuests {
            sets: stages("mine", "sandbox 1"),
            deployed: bundles(&[("pong", "mine")]),
            built: BTreeMap::from([built("mine", 5)]),
            head: Seq::new(10),
        };

        let next = settle(&live, &recorded(&first, 0), &first, &Facts::new());
        assert_eq!(next.sets, live.sets);
        assert_eq!((next.installed.clone(), next.kept.clone()), (recorded(&first, 0), KeptGuests::default()));

        let (live, installed) = relaunch(next, 20, &[built("mine", 5)]);
        let next = settle(&live, &installed, &second, &Facts::new());
        assert_eq!(next.sets, second.guests, "the shipped one stands in");
        assert_eq!(next.installed, recorded(&second, 20));
        let stale = StaleGuest { name: text!("pong"), module: blob("mine"), meanwhile: Meanwhile::Shipped };
        let kept = KeptGuests { updates: vec![text!("pong")], stale: vec![stale], ..KeptGuests::default() };
        assert_eq!(next.kept, kept);

        // Rebuilt, whether or not that came to another module.
        for rebuilt in ["mine", "mine again"] {
            let (_, last) = built(rebuilt, 25);
            let (live, installed) = relaunch(next.clone(), 30, &[(blob("mine"), last), (blob(rebuilt), last)]);
            let live = LiveGuests { deployed: bundles(&[("pong", "mine")]), ..live };
            let next = settle(&live, &installed, &second, &Facts::new());
            assert_eq!(next.sets, stages(rebuilt, "sandbox 2"));
            assert_eq!((&next.installed, &next.kept), (&installed, &KeptGuests::default()), "told once");

            let (live, installed) = relaunch(next, 40, &[(blob(rebuilt), BuiltModule::Withdrawn)]);
            let next = settle(&live, &installed, &second, &Facts::new());
            assert_eq!((next.sets, next.kept), (second.guests.clone(), KeptGuests::default()), "rolled back");
        }
    }

    #[test]
    fn a_stage_of_the_user_s_own_is_rebuilt_over_an_upgrade_and_stands_until_then() {
        // Catches a stage the binary does not ship dropped by an upgrade, or kept as it was built with nothing said.
        let (first, second) = (ships(stages("pong 1", "sandbox 1")), ships(stages("pong 2", "sandbox 1")));
        let mut sets = first.guests.clone();
        sets.stages.insert(key("arcade"), blob("arcade"));
        let built_before = BTreeMap::from([built("arcade", 5)]);
        let live = LiveGuests { sets, built: built_before, head: Seq::new(10), ..LiveGuests::default() };

        let next = settle(&live, &recorded(&first, 0), &second, &Facts::new());
        assert_eq!(next.sets.stages.get(&key("arcade")), Some(&blob("arcade")));
        let stale = StaleGuest { name: text!("arcade"), module: blob("arcade"), meanwhile: Meanwhile::Stale };
        assert_eq!(next.kept, KeptGuests { stale: vec![stale], ..KeptGuests::default() });

        let (live, installed) = relaunch(next, 20, &[built("arcade", 15)]);
        let next = settle(&live, &installed, &second, &Facts::new());
        assert_eq!((next.sets, next.kept), (live.sets, KeptGuests::default()));
    }

    #[test]
    fn a_set_keeps_the_user_s_views_and_reactors_while_this_binary_can_ask_them() {
        // Catches the set replaced whole, which drops what the binary does not ship; a view kept that answers in a
        // layout this binary does not read; a reactor kept beside a view that no longer answers as it reads; and a view
        // or a reactor the binary no longer ships running on beside what replaced it.
        let (sessions, builds, gone, own) =
            (ViewName::new("sessions"), ViewName::new("builds"), ViewName::new("gone"), ViewName::new("own"));
        let (desk, medic, old, mine) =
            (ReactorName::new("desk"), ReactorName::new("medic"), ReactorName::new("old"), ReactorName::new("mine"));
        let set = |views: &[_], reactors: &[_]| GuestSets {
            reactors: ReactorSet {
                views: views.iter().copied().collect(),
                reactors: reactors.iter().copied().collect(),
                ..ReactorSet::default()
            },
            ..GuestSets::default()
        };
        let installed = set(
            &[view(sessions, "views 1"), view(builds, "views 1"), view(gone, "views 1")],
            &[reactor(desk, "reactors 1"), reactor(medic, "reactors 1"), reactor(old, "reactors 1")],
        );
        let installed = BundledGuests { guests: installed, since: Seq::ZERO };
        let shipped = ShippedGuests {
            guests: set(
                &[view(sessions, "views 2"), view(builds, "views 2")],
                &[reactor(desk, "reactors 2"), reactor(medic, "reactors 2")],
            ),
            facts: Facts::from([(
                blob("views 2"),
                views(&[(sessions, "test.sessions"), (builds, "test.builds_changed")]),
            )]),
        };

        let mut live = LiveGuests { sets: installed.guests.clone(), ..LiveGuests::default() };
        let next = settle(&live, &installed, &shipped, &Facts::new());
        assert_eq!(next.sets, shipped.guests, "nothing is the user's");

        let set = &mut live.sets.reactors;
        set.views.extend([view(sessions, "my views"), view(builds, "my views"), view(own, "my views")]);
        set.reactors.extend([
            reactor(desk, "my reactors"),
            reactor(medic, "my reactors"),
            reactor(mine, "my reactors"),
        ]);
        let reads = BTreeMap::from([(desk, vec![sessions]), (medic, vec![builds]), (mine, vec![own])]);
        let facts = Facts::from([
            (blob("views 1"), views(&[(sessions, "test.sessions"), (builds, "test.builds"), (gone, "test.gone")])),
            (blob("my views"), views(&[(sessions, "test.sessions"), (builds, "test.builds"), (own, "test.own")])),
            (blob("my reactors"), GuestFacts { reactors: reads, ..GuestFacts::default() }),
        ]);
        let next = settle(&live, &installed, &shipped, &facts);
        let ReactorSet { views, reactors, .. } = &next.sets.reactors;
        let kept = BTreeMap::from([
            view(sessions, "my views"),
            view(builds, "views 2"),
            view(gone, "views 1"),
            view(own, "my views"),
        ]);
        assert_eq!(*views, kept, "`gone` stays, as a reactor of the user's may read it");
        let kept =
            BTreeMap::from([reactor(desk, "my reactors"), reactor(medic, "reactors 2"), reactor(mine, "my reactors")]);
        assert_eq!(*reactors, kept);
        assert_eq!(next.kept.updates, [text!("sessions"), text!("desk")]);
        assert_eq!(next.kept.replaced, [text!("builds"), text!("medic")]);

        let (live, installed) = relaunch(next, 20, &[]);
        let again = settle(&live, &installed, &shipped, &facts);
        assert_eq!(
            (again.sets, again.kept),
            (live.sets, KeptGuests::default()),
            "the same binary changes nothing more"
        );
    }
}
