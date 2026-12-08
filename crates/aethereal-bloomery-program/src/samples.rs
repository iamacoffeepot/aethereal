//! Kinds, programs, and values the tests share.

use crate::{ClockNow, ClockUntil, Env, FaultError, Program, ProgramName, ProgramRef, Pure, Sampled};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Citations, Entry, ErasedRef, Journaled, Ref, Seq};
use aethereal_data::{Budget, Encode, Kind, KindId, Plain, Writer, from_bytes, text, to_bytes};
use alloc::vec;
use alloc::vec::Vec;
use core::future::pending;

/// A program's input: one number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.number")]
pub struct Number {
    pub value: u32,
}

/// A program's result: a number doubled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.doubled")]
pub struct Doubled {
    pub value: u32,
}

/// A program's input that names other numbers to read.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program.numbers")]
pub struct Numbers {
    pub numbers: Vec<Ref<Number>>,
}

/// A program's result that cites what it was summed from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program.sum")]
pub struct Sum {
    pub total: u32,
    pub parts: Vec<Ref<Number>>,
}

/// A result that cites a sum, which cites its parts: a chain of citations.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.program.report")]
pub struct Report {
    pub sum: Ref<Sum>,
    pub extra: Option<Ref<Number>>,
}

/// Doubles its number, reading nothing.
#[derive(Default)]
pub struct Double;

impl Program for Double {
    const NAME: ProgramName = ProgramName::new("double");
    const DOC: &'static str = "Doubles a number.";

    type Mode = Pure;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, input: &Number, _: &mut Env) -> Result<Doubled, FaultError> {
        let value = input.value.checked_mul(2).ok_or_else(|| FaultError::new(text!("the number doubled overflows")))?;
        Ok(Doubled { value })
    }
}

/// Reads its numbers in one round, then the first again, sums them, and stages a copy of each it read for its result
/// to cite.
#[derive(Default)]
pub struct SumAll;

impl Program for SumAll {
    const NAME: ProgramName = ProgramName::new("sum-all");

    type Mode = Sampled;
    type Input = Numbers;
    type Result = Sum;

    async fn run(&self, input: &Numbers, env: &mut Env<Sampled>) -> Result<Sum, FaultError> {
        let mut total = 0_u32;
        let mut parts = Vec::new();
        for read in env.read_all(&input.numbers).await {
            let number = read?;
            total = total.saturating_add(number.value);
            parts.push(env.stage(&number)?);
        }
        if let Some(&first) = input.numbers.first() {
            let again = env.read(first).await?;
            total = total.saturating_add(again.value);
        }

        Ok(Sum { total, parts })
    }
}

/// What a [`Clocked`] run read of the clock: the time it asked, and the time it woke at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.program.waited")]
pub struct Waited {
    pub asked: u64,
    pub woke: u64,
}

/// Reads the clock, then sleeps until as many milliseconds past it as its number says.
#[derive(Default)]
pub struct Clocked;

impl Program for Clocked {
    const NAME: ProgramName = ProgramName::new("clocked");

    type Mode = Sampled<(ClockNow, ClockUntil)>;
    type Input = Number;
    type Result = Waited;

    async fn run(&self, input: &Number, env: &mut Env<Self::Mode>) -> Result<Waited, FaultError> {
        let asked = env.now().await?;
        let woke = env.sleep_until(asked.saturating_add(u64::from(input.value))).await?;

        Ok(Waited { asked, woke })
    }
}

/// Awaits what nothing ever answers: a future its environment did not make.
#[derive(Default)]
pub struct Stall;

impl Program for Stall {
    const NAME: ProgramName = ProgramName::new("stall");

    type Mode = Sampled;
    type Input = Number;
    type Result = Doubled;

    async fn run(&self, _: &Number, _: &mut Env<Sampled>) -> Result<Doubled, FaultError> {
        pending().await
    }
}

/// The plain bytes of the number `value`, as the journal hands an artifact in.
pub fn plain(value: u32) -> Vec<u8> {
    let Ok(plain) = to_bytes(&Number { value }) else {
        panic!("a number encodes");
    };
    plain
}

/// The artifact `result` that `batch` staged, read as a `K`.
pub fn staged_value<K: Kind + Plain>(batch: &Batch, result: ErasedRef) -> Option<K> {
    let artifact = batch.artifacts().iter().find(|artifact| artifact.reference() == result)?;
    from_bytes(artifact.payload(), &mut Budget::new(1 << 16)).ok()
}

/// `value` in unsigned LEB128, padded to `bytes` bytes: the tests' own writer of what a module's reader reads.
pub fn leb(value: u32, bytes: usize) -> Vec<u8> {
    (0..bytes)
        .map(|group| {
            let low = u8::try_from((value >> (7 * group)) & 0x7f).unwrap_or(0);
            let more = if group + 1 < bytes {
                0x80
            } else {
                0
            };
            low | more
        })
        .collect()
}

/// A module section of id `id` holding `contents`, its size padded to `size_bytes` bytes.
pub fn section(id: u8, contents: &[u8], size_bytes: usize) -> Vec<u8> {
    let size = u32::try_from(contents.len()).unwrap_or(u32::MAX);
    [vec![id], leb(size, size_bytes), contents.to_vec()].concat()
}

/// A custom section named `name` holding `payload`, its size in the 5 bytes a section of any size fits.
pub fn custom(name: &str, payload: &[u8]) -> Vec<u8> {
    let length = u32::try_from(name.len()).unwrap_or(u32::MAX);
    section(0, &[leb(length, 1), name.as_bytes().to_vec(), payload.to_vec()].concat(), 5)
}

/// A module of version 1 holding `sections`.
pub fn module(sections: &[Vec<u8>]) -> Vec<u8> {
    [b"\0asm\x01\0\0\0".to_vec(), sections.concat()].concat()
}

/// The reference to a `value` as a batch stages it.
pub fn staged<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
    let Ok(reference) = Batch::new().stage(value) else {
        panic!("a sample stages");
    };
    reference
}

/// The erased reference to the number `value`.
pub fn number(value: u32) -> ErasedRef {
    staged(&Number { value }).erase()
}

/// The program `name` of a bundle whose bytes are its name's.
pub fn program(name: &'static str) -> ProgramRef {
    ProgramRef { bundle: staged(&Blob(name.as_bytes().to_vec())), name: ProgramName::new(name) }
}

/// The entry at `seq` of `event`, caused by `cause`, as the journal records it.
pub fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K, cause: Cause) -> Entry {
    let mut citations = Vec::new();
    let mut out = Writer::<Journaled>::new(Citations::new(&mut citations));
    assert_eq!(event.encode(&mut out), Ok(()));
    Entry {
        seq: Seq::new(seq),
        kind_key: K::KEY,
        kind_id: KindId::of::<K>(),
        cause,
        recorded_at_millis: 0,
        payload: out.into_bytes(),
        citations,
    }
}
