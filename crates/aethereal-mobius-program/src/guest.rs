//! What a program module runs on inside its instance: its one run, the inbox its host writes into, and the outbox it
//! answers from (ADR-0064, §5).
//!
//! [`Guest`] is the module's state, driven by bytes, so it is the same code a test drives natively. With the `guest`
//! feature, one is kept for the module's life, and the exports [`bundle!`](crate::bundle) writes call it.

#[cfg(test)]
use crate::Program;
use crate::section::Declared;
use crate::{ResumeInput, Run, StartRequest, Step};
use aethereal_data::{Budget, Plain, from_bytes, to_bytes};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// A program module's state: its one run, and the buffers its host writes into and reads from (ADR-0064).
pub struct Guest {
    inbox: Vec<u8>,
    outbox: Vec<u8>,
    run: Run,
}

impl Guest {
    /// No run, and empty buffers.
    #[must_use]
    pub const fn new() -> Self {
        Self { inbox: Vec::new(), outbox: Vec::new(), run: Run::new() }
    }

    /// The inbox, made `len` bytes long, for the host to write what it hands in next.
    pub fn inbox(&mut self, len: usize) -> &mut [u8] {
        self.inbox.resize(len, 0);
        &mut self.inbox
    }

    /// Starts the run the [`StartRequest`] in the inbox's first `len` bytes asks for, of one of `programs`, and
    /// answers with the plain bytes of its first [`Step`].
    pub fn start(&mut self, programs: &[&Declared], len: usize) -> &[u8] {
        let step = match self.read::<StartRequest>(len) {
            Ok(request) => match programs.iter().find(|program| program.name() == request.name) {
                Some(program) => program.start(&mut self.run, request.input_ref, &request.input_bytes),
                None => Step::Fault(format!("the bundle has no program {}", request.name)),
            },
            Err(detail) => Step::Fault(detail),
        };

        self.answer(&step)
    }

    /// Resumes the run with the [`ResumeInput`] in the inbox's first `len` bytes, and answers with the plain bytes of
    /// its next [`Step`].
    pub fn resume(&mut self, len: usize) -> &[u8] {
        let step = match self.read::<ResumeInput>(len) {
            Ok(input) => self.run.resume(input),
            Err(detail) => Step::Fault(detail),
        };

        self.answer(&step)
    }

    /// The `T` the inbox's first `len` bytes hold, or why they do not.
    fn read<T: Plain>(&self, len: usize) -> Result<T, String> {
        let bytes = self.inbox.get(..len).ok_or_else(|| format!("the inbox holds fewer than {len} bytes"))?;

        from_bytes(bytes, &mut Budget::new(len.saturating_mul(BYTES_PER_WRITTEN)))
            .map_err(|error| format!("what was handed in does not read: {error}"))
    }

    /// The outbox, holding `step`'s plain bytes: empty when they do not encode, which its host refuses.
    fn answer(&mut self, step: &Step) -> &[u8] {
        self.outbox = to_bytes(step).unwrap_or_default();
        &self.outbox
    }
}

impl Default for Guest {
    fn default() -> Self {
        Self::new()
    }
}

/// Where `bytes` lie in the module's memory, which is 32-bit: an address past it reads as `u32::MAX`, which no host
/// takes.
#[must_use]
pub fn address(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.as_ptr().addr()).unwrap_or(u32::MAX)
}

/// Where `bytes` lie and how many there are, for the host: the address in the high 32 bits, the length in the low.
#[must_use]
pub fn packed(bytes: &[u8]) -> u64 {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);

    (u64::from(address(bytes)) << 32) | u64::from(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Double, Doubled, Number, SumAll, plain, staged, staged_value};
    use aethereal_data::Plain;

    /// What the host hands a guest: the inbox made the length of `value`'s bytes, and those written in.
    fn hand_in<T: Plain>(guest: &mut Guest, value: &T) -> usize {
        let Ok(bytes) = to_bytes(value) else {
            panic!("what is handed in encodes")
        };
        guest.inbox(bytes.len()).copy_from_slice(&bytes);
        bytes.len()
    }

    /// The step `bytes` hold.
    fn step(bytes: &[u8]) -> Step {
        let Ok(step) = from_bytes(bytes, &mut Budget::new(1 << 16)) else {
            panic!("a step reads back")
        };
        step
    }

    #[test]
    fn a_start_runs_the_program_it_names_and_a_resume_continues_it() {
        // Catches a start that runs the first program listed whatever it names, and a resume that reads another
        // length of the inbox than the host wrote.
        const PROGRAMS: &[&Declared] = &[&Declared::of::<SumAll>(), &Declared::of::<Double>()];
        let mut guest = Guest::new();
        let two = staged(&Number { value: 2 }).erase();
        let len = hand_in(&mut guest, &StartRequest { name: Double::NAME, input_ref: two, input_bytes: plain(2) });
        let Step::Done { result, batch } = step(guest.start(PROGRAMS, len)) else {
            panic!("the program named runs, and finishes");
        };
        assert_eq!(staged_value::<Doubled>(&batch, result), Some(Doubled { value: 4 }));
        let len = hand_in(&mut guest, &ResumeInput::Artifacts(Vec::new()));
        assert!(matches!(step(guest.resume(len)), Step::Fault(_)));
    }

    #[test]
    fn a_start_of_a_program_the_bundle_lacks_or_past_the_inbox_is_a_fault() {
        // Catches a guest that traps, or reads past what the host wrote, rather than answering with a fault.
        const PROGRAMS: &[&Declared] = &[&Declared::of::<Double>()];
        let mut guest = Guest::new();
        let two = staged(&Number { value: 2 }).erase();
        let request = StartRequest { name: SumAll::NAME, input_ref: two, input_bytes: plain(2) };
        let len = hand_in(&mut guest, &request);
        assert!(matches!(step(guest.start(PROGRAMS, len)), Step::Fault(_)));
        assert!(matches!(step(guest.start(PROGRAMS, len + 1)), Step::Fault(_)));
    }

    #[test]
    fn where_an_answer_lies_is_packed_address_high_and_length_low() {
        // Catches the halves swapped, which a host reads as a length of an address's size.
        // Tripwire: the packing `aethereal_start` and `aethereal_resume` answer with (ADR-0064, §5).
        let bytes = [0_u8; 3];
        assert_eq!(packed(&bytes), (u64::from(address(&bytes)) << 32) | 3);
    }
}

#[cfg(feature = "guest")]
mod kept {
    use super::{Guest, address, packed};
    use crate::section::Declared;
    use core::cell::RefCell;

    std::thread_local! {
        /// The module's state, for its life: a module runs on the one thread its host calls it on.
        static GUEST: RefCell<Guest> = const { RefCell::new(Guest::new()) };
    }

    /// `aethereal_alloc`: the inbox, made `len` bytes long, by its address.
    #[must_use]
    pub fn alloc(len: u32) -> u32 {
        GUEST.with_borrow_mut(|guest| address(guest.inbox(len as usize)))
    }

    /// `aethereal_start`: starts a run of one of `programs` from the inbox, and answers with where its first step lies.
    #[must_use]
    pub fn start(programs: &[&Declared], len: u32) -> u64 {
        GUEST.with_borrow_mut(|guest| packed(guest.start(programs, len as usize)))
    }

    /// `aethereal_resume`: resumes the run from the inbox, and answers with where its next step lies.
    #[must_use]
    pub fn resume(len: u32) -> u64 {
        GUEST.with_borrow_mut(|guest| packed(guest.resume(len as usize)))
    }
}

#[cfg(feature = "guest")]
pub use kept::{alloc, resume, start};
