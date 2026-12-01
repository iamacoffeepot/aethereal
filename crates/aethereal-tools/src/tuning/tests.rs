//! The tuning tool's tests: a root's tuning listed as JSON with what each field does, and the fields a `tune` names
//! set, every other kept, each checked by the tuning's schema and then by the actor.

use super::*;
use crate::{Caller, CommandLine, FlagsFault};
use aethereal_actor::tuning;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use std::num::NonZeroUsize;

/// A dial's tuning.
#[derive(Plain, Debug, Clone, PartialEq)]
#[kind(name = "aether.test.dial_tuning")]
#[settings]
struct DialTuning {
    /// How far the dial is turned: at most 10.
    level: u32,
    /// What the dial is called.
    name: String,
    /// The marks along the dial.
    marks: Vec<u32>,
}

/// A root tuned by a [`DialTuning`], which refuses a level past 10.
#[derive(Plain)]
#[kind(name = "aether.test.dial")]
struct Dial {
    level: u32,
    name: String,
    marks: Vec<u32>,
}

/// What a dial is made from: nothing.
#[derive(Plain, Default)]
#[kind(name = "aether.test.dial_config")]
struct DialConfig;

#[actor]
impl Dial {
    fn begin(_: DialConfig) -> Result<Self, Fault> {
        Ok(Self { level: 3, name: String::from("gain"), marks: vec![0, 5, 10] })
    }

    #[request]
    fn read_tuning(&mut self, _: ReadTuning, turn: &mut Turn<'_, Self>) -> Result<Tuning, Fault> {
        tuning::read(self, turn)
    }

    #[request]
    fn tune(&mut self, tune: Tune, turn: &mut Turn<'_, Self>) -> Result<Tuned, Fault> {
        tuning::tune(self, &tune, turn)
    }
}

impl Tunable for Dial {
    type Tuning = DialTuning;

    fn tuning(&self) -> DialTuning {
        DialTuning { level: self.level, name: self.name.clone(), marks: self.marks.clone() }
    }

    fn tune(&mut self, tuning: DialTuning) -> Result<(), String> {
        if tuning.level > 10 {
            return Err(String::from("`level` is at most 10"));
        }
        (self.level, self.name, self.marks) = (tuning.level, tuning.name, tuning.marks);

        Ok(())
    }

    fn tunes(me: ActorRef<Self>) -> ProtocolRef<Tunes> {
        me.protocol()
    }
}

/// The tool over the one dial.
type Tuner = TuningTool<(Dial,)>;

/// A harness over an engine with the dial, and the tool over it.
fn tuned() -> Result<Harness<Bench>, Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let engine = setup.add_root::<Dial>(&(), DialConfig)?.add_root::<Tuner>(&(), TuningToolConfig)?.ready();

    Harness::bare(engine)
}

/// Calls `tool` with `input`, and answers what it answered, read as an `O`: its value, or why it refused.
fn call<K: Plain, O: Plain>(harness: &mut Harness<Bench>, tool: &str, input: &K) -> Result<Result<O, String>, Unheard> {
    let input = harness.put(to_bytes(input)?)?;
    let worker = Tuner::worker(harness.root::<Tuner>());
    let asked = harness.ask(worker, &Call { tool: String::from(tool), input, caller: Caller::Owner })?;
    let called = match harness.answer(asked)? {
        Answered::Yes(Called::Output(output)) => {
            let bytes = harness.read(&output).map(<[u8]>::to_vec).unwrap_or_default();
            from_bytes::<O>(&bytes, &mut Budget::new(JSON_BYTES))
                .map_err(|_| String::from("not an answer the tool gives"))
        }
        Answered::Yes(Called::Refused(why)) => Err(why),
        Answered::Yes(Called::Image { .. }) | Answered::No(_) => Err(String::from("not an answer the tool gives")),
    };

    Ok(called)
}

/// The dial's tuning as `list_tuning` answers it, the one root listed.
fn listed(harness: &mut Harness<Bench>) -> Result<Result<ActorTuning, String>, Unheard> {
    let list = call::<_, TuningList>(harness, "list_tuning", &ListTuning)?;
    let one = list.and_then(|TuningList { mut actors }| match actors.len() {
        1 => Ok(actors.remove(0)),
        _ => Err(String::from("not one root listed")),
    });

    Ok(one)
}

/// What `tune` answers on the dial: `values`, JSON, the fields it set.
fn set(values: &str) -> FieldsSet {
    let Ok(values) = Json::parse(values, &mut Budget::new(INPUT_BYTES)) else {
        panic!("the test's values are JSON");
    };

    FieldsSet { actor: path::<Dial>(()).names().clone(), values }
}

/// What `tune` is given to set `values`, JSON, on the dial.
fn tune(values: &str) -> TuneFields {
    let Ok(values) = Json::parse(values, &mut Budget::new(INPUT_BYTES)) else {
        panic!("the test's values are JSON");
    };

    TuneFields { actor: path::<Dial>(()).names().clone(), values }
}

/// The dial's tuning as `list_tuning` and `tune` answer it, standing at `tuning`.
fn standing(tuning: &DialTuning) -> ActorTuning {
    let schema = SchemaNodes::of(&DialTuning::SHAPE);
    let mut budget = Budget::new(JSON_BYTES);
    let Ok(bytes) = to_bytes(tuning) else {
        panic!("the dial's tuning is written");
    };
    let (Ok(values), Ok(described)) = (to_json(&schema, &bytes, &mut budget), json_schema(&schema, &mut budget)) else {
        panic!("the dial's tuning and its schema are written as JSON");
    };
    let (Ok(values), Ok(described)) = (Json::parse(values, &mut budget), Json::parse(described, &mut budget)) else {
        panic!("what is written is JSON");
    };
    let fields = vec![
        About { name: String::from("level"), doc: String::from("How far the dial is turned: at most 10.") },
        About { name: String::from("name"), doc: String::from("What the dial is called.") },
        About { name: String::from("marks"), doc: String::from("The marks along the dial.") },
    ];

    ActorTuning { actor: path::<Dial>(()).names().clone(), values, schema: described, fields }
}

#[test]
fn a_listed_root_s_tuning_is_answered_as_json_with_its_schema_and_each_field_s_doc() -> Result<(), Unheard> {
    // Catches a root's tuning read with another schema than its own, its fields' docs left out or out of order, and a
    // list answered before the root has answered.
    let mut harness = tuned()?;
    let gain = DialTuning { level: 3, name: String::from("gain"), marks: vec![0, 5, 10] };
    assert_eq!(listed(&mut harness)?, Ok(standing(&gain)));

    Ok(())
}

#[test]
fn tune_sets_only_the_fields_it_is_given_and_answers_only_those_as_they_then_stand() -> Result<(), Unheard> {
    // Catches the fields left out reset to their defaults or dropped, a field given not replacing what stood, a list
    // given as a value written wrong as it is laid over, the answer read before the tuning was taken, and the answer
    // holding a field it did not set, or the fields in another order than the tuning's.
    let mut harness = tuned()?;
    let answered = call::<_, FieldsSet>(&mut harness, "tune", &tune(r#"{"marks": [1, 2], "level": 7}"#))?;
    assert_eq!(answered, Ok(set(r#"{"level":7,"marks":[1,2]}"#)));
    let tuned = DialTuning { level: 7, name: String::from("gain"), marks: vec![1, 2] };
    assert_eq!(listed(&mut harness)?, Ok(standing(&tuned)));

    Ok(())
}

#[test]
fn a_tune_the_schema_or_the_actor_refuses_leaves_the_tuning_as_it_stood() -> Result<(), Unheard> {
    // Catches a field the tuning has not, a value of the wrong shape, or a value the actor refuses being taken in
    // part, and a tune of an actor the tool does not list being sent anywhere.
    let mut harness = tuned()?;
    let unknown = call::<_, FieldsSet>(&mut harness, "tune", &tune(r#"{"volume": 2}"#))?;
    assert!(unknown.is_err_and(|why| why.contains("volume")));
    let shaped = call::<_, FieldsSet>(&mut harness, "tune", &tune(r#"{"level": "high"}"#))?;
    assert!(shaped.is_err_and(|why| why.contains("level")));
    let past = call::<_, FieldsSet>(&mut harness, "tune", &tune(r#"{"level": 11, "name": "loud"}"#))?;
    assert_eq!(past, Err(String::from("`level` is at most 10")));
    let elsewhere = TuneFields { actor: ActorPath::new("aether.test.knob"), ..tune("{}") };
    let refused = call::<_, FieldsSet>(&mut harness, "tune", &elsewhere)?;
    assert!(refused.is_err_and(|why| why.contains("aether.test.dial")));

    let gain = DialTuning { level: 3, name: String::from("gain"), marks: vec![0, 5, 10] };
    assert_eq!(listed(&mut harness)?, Ok(standing(&gain)));

    Ok(())
}

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from a running engine,
    // and nothing would answer when it is called.
    let sheets = Tuner::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = Tuner::sheets();
    let refused: Vec<(&str, crate::ListBoundFault)> = sheets
        .iter()
        // `list_tuning` is bounded by the tunable roots compiled into the program.
        .filter(|sheet| !&["list_tuning"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| crate::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}
