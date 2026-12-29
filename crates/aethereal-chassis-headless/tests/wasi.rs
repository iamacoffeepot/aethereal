//! WASI modules on the native host (ADR-0071): the WASI root, its runs executed by the native executor, asked to run
//! modules written here as text, each reaching its world through `wasi_snapshot_preview1` alone.
#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{Answered, Bytes, Uncancellable};
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{Headless, WasmWasiExecutor};
use aethereal_data::{Digest, Str, text};
use aethereal_substrate::harness::{Asked, Harness, Unheard};
use aethereal_substrate::{CancelToken, EngineSettings, Host};
use aethereal_wasi::{
    Exited, RunWasi, SharedBytes, StoreEntry, StoreFile, Variable, Wasi, WasiExecutor, WasiFaultReason, WasiLimits,
    WasiOutcome, WasiRan, WasiRun, WasiSettings,
};
use std::fmt::Write;
use std::path::Path;
use std::sync::Barrier;
use std::thread::{self, ScopedJoinHandle};
use std::{env, fs, process};

/// Where the prelude's helpers keep their scratch: an iovec at 0, the count a call answers at 8, and the descriptor an
/// open answers at 16. Paths and text a module names lie from 64, and what it reads from 4096.
const PRELUDE: &str = r#"
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_renumber" (func $fd_renumber (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "clock_time_get" (func $clock_time_get (param i32 i64 i32) (result i32)))
  (import "wasi_snapshot_preview1" "random_get" (func $random_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (import "wasi_snapshot_preview1" "args_sizes_get" (func $args_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "args_get" (func $args_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_sizes_get" (func $environ_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_get" (func $environ_get (param i32 i32) (result i32)))
  (memory (export "memory") 1)

  ;; Opens `len` bytes of path at `path` under the preopened `/`, descriptor 3, with `oflags` and `rights`, and answers
  ;; with the descriptor it lands on; traps when the open fails.
  (func $open (param $path i32) (param $len i32) (param $oflags i32) (param $rights i64) (result i32)
    (if (call $path_open (i32.const 3) (i32.const 0) (local.get $path) (local.get $len) (local.get $oflags)
          (local.get $rights) (i64.const 0) (i32.const 0) (i32.const 16))
      (then unreachable))
    (i32.load (i32.const 16)))
  ;; Opens a file under `/` to read.
  (func $reading (param $path i32) (param $len i32) (result i32)
    (call $open (local.get $path) (local.get $len) (i32.const 0) (i64.const 2)))
  ;; Creates a file under `/` to write.
  (func $creating (param $path i32) (param $len i32) (result i32)
    (call $open (local.get $path) (local.get $len) (i32.const 1) (i64.const 64)))
  ;; Reads at most `len` bytes from `fd` into `buffer`, and answers how many it read; traps when the read fails.
  (func $read (param $fd i32) (param $buffer i32) (param $len i32) (result i32)
    (i32.store (i32.const 0) (local.get $buffer))
    (i32.store (i32.const 4) (local.get $len))
    (if (call $fd_read (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)) (then unreachable))
    (i32.load (i32.const 8)))
  ;; Writes `len` bytes at `buffer` to `fd`; traps when the write fails.
  (func $write (param $fd i32) (param $buffer i32) (param $len i32)
    (i32.store (i32.const 0) (local.get $buffer))
    (i32.store (i32.const 4) (local.get $len))
    (if (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)) (then unreachable)))
"#;

/// A module of the prelude, `data` laid in its memory at each address, and `start` as its `_start`'s body.
fn module(data: &[(u32, &[u8])], start: &str) -> Vec<u8> {
    let mut text = String::from("(module");
    text.push_str(PRELUDE);
    for (at, bytes) in data {
        let _ = write!(text, "  (data (i32.const {at}) \"");
        for byte in *bytes {
            let _ = write!(text, "\\{byte:02x}");
        }
        text.push_str("\")\n");
    }
    let _ = writeln!(text, "  (func (export \"_start\") {start}))");

    wat(&text)
}

/// The module `text` writes.
fn wat(text: &str) -> Vec<u8> {
    match wat::parse_str(text) {
        Ok(wasm) => wasm,
        Err(error) => panic!("the module's text parses: {error}"),
    }
}

/// The path of a store entry of `digest`, relative to `/`, as a run sees it.
fn store_path(digest: Digest) -> String {
    let hex = digest.to_string();
    format!("store/{}/{hex}", &hex[..2])
}

/// The length of `bytes`, as the module's `i32` takes it.
fn len(bytes: &[u8]) -> usize {
    bytes.len()
}

/// A program of the WASI root alone, with `settings`, built and started.
fn engine(settings: WasiSettings) -> Result<Harness<Headless>, Unheard> {
    Harness::of(Headless::program().with_engine(EngineSettings::default()).root_with::<Wasi>(settings))
}

/// The settings every test runs within, unless it bounds a run tighter.
fn settings() -> WasiSettings {
    WasiSettings { memory_limit_bytes: 16 << 20, ..WasiSettings::default() }
}

/// A request to run `module` on `input` and `store`, handed `args` and `env`, within `limits`.
struct Run<'a> {
    module: &'a [u8],
    input: &'a [u8],
    store: &'a [&'a [u8]],
    args: Vec<Str>,
    env: Vec<Variable>,
    limits: Option<WasiLimits>,
}

impl<'a> Run<'a> {
    /// `module` on no input, with no store, no arguments, and no environment, within the root's limits.
    const fn of(module: &'a [u8]) -> Self {
        Self { module, input: b"", store: &[], args: Vec::new(), env: Vec::new(), limits: None }
    }

    /// Asks the root in `harness` for it.
    fn ask(&self, harness: &mut Harness<Headless>) -> Result<Asked<WasiRan>, Unheard> {
        let root = harness.root::<Wasi>();
        let mut store = Vec::new();
        for bytes in self.store {
            store.push(StoreEntry { digest: Digest::of(bytes), bytes: harness.put(bytes.to_vec())? });
        }
        let run = RunWasi {
            module: harness.put(self.module.to_vec())?,
            input: harness.put(self.input.to_vec())?,
            store,
            args: self.args.clone(),
            env: self.env.clone(),
            limits: self.limits,
        };

        harness.ask(root, &run)
    }

    /// What the root answers it in `harness`.
    fn ran(&self, harness: &mut Harness<Headless>) -> Result<WasiRan, Unheard> {
        let asked = self.ask(harness)?;

        answered(harness, asked)
    }
}

/// What the root answered `asked`, which it answers.
fn answered(harness: &mut Harness<Headless>, asked: Asked<WasiRan>) -> Result<WasiRan, Unheard> {
    let Answered::Yes(ran) = harness.answer(asked)? else {
        panic!("the root answers every run");
    };

    Ok(ran)
}

/// What a finished run left, its blobs read: its exit code, result, staged files by name, and streams.
#[derive(Debug, PartialEq, Eq)]
struct Left {
    exit_code: u32,
    result: Option<Vec<u8>>,
    staged: Vec<(String, Vec<u8>)>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// What the finished run that came to `ran` left.
fn left(harness: &mut Harness<Headless>, ran: WasiRan) -> Left {
    let WasiRan::Done { exit_code, result, staged, stdout, stderr } = ran else {
        panic!("the run finishes, not {ran:?}");
    };
    let mut read = |blob: &Bytes| harness.read(blob).map(<[u8]>::to_vec).unwrap_or_default();

    Left {
        exit_code,
        result: result.as_ref().map(&mut read),
        staged: staged.iter().map(|file| (file.name.to_string(), read(&file.bytes))).collect(),
        stdout: read(&stdout),
        stderr: read(&stderr),
    }
}

/// Why the run that came to `ran` failed, which it did.
fn reason(ran: &WasiRan) -> WasiFaultReason {
    let WasiRan::Fault { reason, .. } = ran else {
        panic!("the run fails, not {ran:?}");
    };
    *reason
}

#[test]
fn a_run_reads_its_input_and_store_and_leaves_its_result_staged_files_and_streams() -> Result<(), Unheard> {
    // Catches the input or a store entry laid out anywhere but where the contract names it, a store directory not
    // sharded by the digest's first two digits, `/out` not writable, staged files lost or not ordered by name, and the
    // standard streams swapped or lost.
    let entry: &[u8] = b"from the store";
    let path = store_path(Digest::of(entry));
    let paths: [&[u8]; 5] = [b"in/input", path.as_bytes(), b"out/result", b"out/staged/b", b"out/staged/a"];
    let (stdout, stderr): (&[u8], &[u8]) = (b"to stdout", b"to stderr");
    let mut data = Vec::new();
    let mut at = 64;
    let mut placed = Vec::new();
    for bytes in paths.iter().chain([&stdout, &stderr]) {
        data.push((at, *bytes));
        placed.push((at, len(bytes)));
        at += 256;
    }
    let [input, stored, result, staged_b, staged_a, out, error] = placed.as_slice() else {
        panic!("seven pieces are placed");
    };
    let start = format!(
        r"(local $input i32) (local $stored i32) (local $fd i32)
        (local.set $input (call $read (call $reading (i32.const {}) (i32.const {})) (i32.const 4096) (i32.const 1024)))
        (local.set $stored (call $read (call $reading (i32.const {}) (i32.const {})) (i32.const 8192) (i32.const 1024)))
        (call $write (call $creating (i32.const {}) (i32.const {})) (i32.const 4096) (local.get $input))
        (call $write (call $creating (i32.const {}) (i32.const {})) (i32.const 8192) (local.get $stored))
        (call $write (call $creating (i32.const {}) (i32.const {})) (i32.const 4096) (local.get $input))
        (call $write (i32.const 1) (i32.const {}) (i32.const {}))
        (call $write (i32.const 2) (i32.const {}) (i32.const {}))",
        input.0,
        input.1,
        stored.0,
        stored.1,
        result.0,
        result.1,
        staged_b.0,
        staged_b.1,
        staged_a.0,
        staged_a.1,
        out.0,
        out.1,
        error.0,
        error.1,
    );
    let wasm = module(&data, &start);
    let mut harness = engine(settings())?;

    let ran = Run { input: b"the input", store: &[entry, entry], ..Run::of(&wasm) }.ran(&mut harness)?;
    assert_eq!(
        left(&mut harness, ran),
        Left {
            exit_code: 0,
            result: Some(b"the input".to_vec()),
            staged: vec![(String::from("a"), b"the input".to_vec()), (String::from("b"), entry.to_vec())],
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    );

    Ok(())
}

#[test]
fn two_runs_that_read_the_clock_and_random_bytes_leave_the_same_result() -> Result<(), Unheard> {
    // Catches the host's clock or its randomness reaching a run, or a clock or random sequence kept between runs: a
    // memoized build step would answer differently for the same module and input.
    let path: &[u8] = b"out/result";
    let start = format!(
        r"(if (call $clock_time_get (i32.const 1) (i64.const 0) (i32.const 4096)) (then unreachable))
        (if (call $clock_time_get (i32.const 0) (i64.const 0) (i32.const 4104)) (then unreachable))
        (if (call $random_get (i32.const 4112) (i32.const 32)) (then unreachable))
        (call $write (call $creating (i32.const 64) (i32.const {})) (i32.const 4096) (i32.const 48))",
        len(path),
    );
    let wasm = module(&[(64, path)], &start);
    let mut harness = engine(settings())?;

    let first = Run::of(&wasm).ran(&mut harness)?;
    let first = left(&mut harness, first);
    let second = Run::of(&wasm).ran(&mut harness)?;
    assert_eq!(left(&mut harness, second), first);
    assert_eq!(first.result.map(|result| result.len()), Some(48));

    Ok(())
}

#[test]
fn standard_output_moved_aside_lets_a_file_take_its_number_and_comes_back() -> Result<(), Unheard> {
    // Catches `fd_renumber` refusing a standard stream, or an open landing on any number but the lowest free one: a
    // compiler's standard output gathered this way would go to the run's stream, and its result be empty.
    let (aside, result, after): (&[u8], &[u8], &[u8]) = (b"out", b"out/result", b"after");
    let captured: &[u8] = b"captured";
    let start = format!(
        r"(local $aside i32)
        (local.set $aside (call $open (i32.const 64) (i32.const {}) (i32.const 2) (i64.const 0)))
        (if (call $fd_renumber (i32.const 1) (local.get $aside)) (then unreachable))
        (if (i32.ne (call $creating (i32.const 128) (i32.const {})) (i32.const 1)) (then unreachable))
        (call $write (i32.const 1) (i32.const 192) (i32.const {}))
        (if (call $fd_renumber (local.get $aside) (i32.const 1)) (then unreachable))
        (call $write (i32.const 1) (i32.const 256) (i32.const {}))",
        len(aside),
        len(result),
        len(captured),
        len(after),
    );
    let wasm = module(&[(64, aside), (128, result), (192, captured), (256, after)], &start);
    let mut harness = engine(settings())?;

    let ran = Run::of(&wasm).ran(&mut harness)?;
    let left = left(&mut harness, ran);
    assert_eq!((left.result, left.stdout), (Some(captured.to_vec()), after.to_vec()));

    Ok(())
}

#[test]
fn proc_exit_ends_a_run_with_its_code_and_keeps_what_it_left() -> Result<(), Unheard> {
    // Catches `proc_exit` read as a trap, its code lost or read as 0, and what a run left before it exited dropped.
    let path: &[u8] = b"out/result";
    let exiting = |code: u32| {
        let start = format!(
            r"(call $write (call $creating (i32.const 64) (i32.const {})) (i32.const 64) (i32.const {}))
            (call $proc_exit (i32.const {code}))",
            len(path),
            len(path),
        );
        module(&[(64, path)], &start)
    };
    let (zero, answer) = (exiting(0), exiting(42));
    let mut harness = engine(settings())?;

    for (wasm, code) in [(zero, 0), (answer, 42)] {
        let ran = Run::of(&wasm).ran(&mut harness)?;
        let left = left(&mut harness, ran);
        assert_eq!((left.exit_code, left.result), (code, Some(path.to_vec())));
    }

    Ok(())
}

#[test]
fn a_run_past_its_fuel_or_memory_and_one_that_traps_each_fault_for_their_own_reason() -> Result<(), Unheard> {
    // Catches fuel or a memory limit not applied to a run, and either told apart from a trap of the module's own.
    let spinning = module(&[], "(loop $spin (br $spin))");
    let growing = module(&[], "(if (i32.eq (memory.grow (i32.const 64)) (i32.const -1)) (then unreachable))");
    let trapping = module(&[], "unreachable");
    let limits = WasiLimits {
        fuel: Some(100_000),
        memory_limit_bytes: 1 << 20,
        max_wasm_stack_bytes: 1 << 16,
        most_output_bytes: None,
    };
    let mut harness = engine(settings())?;

    let spun = Run { limits: Some(limits), ..Run::of(&spinning) }.ran(&mut harness)?;
    assert_eq!(reason(&spun), WasiFaultReason::FuelExhausted);
    let grown = Run { limits: Some(limits), ..Run::of(&growing) }.ran(&mut harness)?;
    assert_eq!(reason(&grown), WasiFaultReason::MemoryLimitExceeded);
    let trapped = Run::of(&trapping).ran(&mut harness)?;
    assert_eq!(reason(&trapped), WasiFaultReason::Trapped);
    // The same growth within the root's own limit grows.
    let roomy = Run::of(&growing).ran(&mut harness)?;
    assert_eq!(left(&mut harness, roomy).exit_code, 0);

    Ok(())
}

#[test]
fn an_unmetered_root_runs_past_what_fuel_would_bound_and_a_metered_one_stops_it() -> Result<(), Unheard> {
    // Catches an unmetered root whose executor still compiles fuel checks, so its stores, given no fuel, trap at once,
    // a request naming fuel run unbounded by an unmetered root, and a metered root no longer stopping a long run.
    let counting = module(
        &[],
        "(local $i i32) (loop $again (local.set $i (i32.add (local.get $i) (i32.const 1))) \
         (br_if $again (i32.lt_u (local.get $i) (i32.const 1000000))))",
    );
    let fueled = WasiLimits {
        fuel: Some(100_000),
        memory_limit_bytes: 1 << 20,
        max_wasm_stack_bytes: 1 << 16,
        most_output_bytes: None,
    };
    let mut unmetered = engine(WasiSettings { most_fuel: 0, ..settings() })?;
    let mut metered = engine(WasiSettings { most_fuel: 100_000, ..settings() })?;

    let counted = Run::of(&counting).ran(&mut unmetered)?;
    assert_eq!(left(&mut unmetered, counted).exit_code, 0);
    let refused = Run { limits: Some(fueled), ..Run::of(&counting) }.ran(&mut unmetered)?;
    assert_eq!(reason(&refused), WasiFaultReason::LimitsRefused);
    let spent = Run::of(&counting).ran(&mut metered)?;
    assert_eq!(reason(&spent), WasiFaultReason::FuelExhausted);

    Ok(())
}

#[test]
fn a_module_that_imports_outside_preview_1_or_lacks_its_exports_is_refused() -> Result<(), Unheard> {
    // Catches a module handed anything of the host's beside preview 1, an import of a name preview 1 does not have
    // left to fail as it instantiates, and a module run with no `_start` or no memory to answer its calls in.
    let refused = [
        r#"(module (import "env" "f" (func)) (memory (export "memory") 1) (func (export "_start")))"#,
        r#"(module (import "wasi_snapshot_preview1" "memory" (memory 1)) (func (export "_start")))"#,
        r#"(module (import "wasi_snapshot_preview1" "fd_teleport" (func)) (memory (export "memory") 1)
          (func (export "_start")))"#,
        r#"(module (memory (export "memory") 1))"#,
        r#"(module (func (export "_start")))"#,
        r#"(module (memory (export "memory") 1) (func (export "_start") (param i32)))"#,
    ];
    let mut harness = engine(settings())?;

    for text in refused {
        let wasm = wat(text);
        let ran = Run::of(&wasm).ran(&mut harness)?;
        assert_eq!(reason(&ran), WasiFaultReason::InvalidModule, "{text}");
    }
    let ran = Run::of(b"not a module").ran(&mut harness)?;
    assert_eq!(reason(&ran), WasiFaultReason::InvalidModule);

    Ok(())
}

#[test]
fn runs_in_flight_together_each_answer_their_own_asker() -> Result<(), Unheard> {
    // Catches runs past the bound lost from the queue, and a run's outputs crossed with another's as they run on the
    // host's threads at once.
    let (input, result): (&[u8], &[u8]) = (b"in/input", b"out/result");
    let start = format!(
        r"(local $read i32)
        (local.set $read (call $read (call $reading (i32.const 64) (i32.const {})) (i32.const 4096) (i32.const 1024)))
        (call $write (call $creating (i32.const 128) (i32.const {})) (i32.const 4096) (local.get $read))",
        len(input),
        len(result),
    );
    let wasm = module(&[(64, input), (128, result)], &start);
    let inputs: Vec<Vec<u8>> = (0..6).map(|number| format!("run {number}").into_bytes()).collect();
    let mut harness = engine(WasiSettings { most_concurrent_runs: 2, ..settings() })?;

    let mut asked = Vec::new();
    for input in &inputs {
        asked.push(Run { input, ..Run::of(&wasm) }.ask(&mut harness)?);
    }
    let answers = harness.answers(asked)?;
    let results: Vec<Option<Vec<u8>>> = answers
        .into_iter()
        .map(|answered| {
            let Answered::Yes(ran) = answered else {
                panic!("the root answers every run");
            };
            left(&mut harness, ran).result
        })
        .collect();
    assert_eq!(results, inputs.into_iter().map(Some).collect::<Vec<_>>());

    Ok(())
}

#[test]
fn a_run_recurses_as_deep_as_its_settings_allow_on_the_host_s_crew() -> Result<(), Unheard> {
    // Catches a bootstrap that does not ask the host for threads deep enough for the WebAssembly stack the settings
    // allow, so the worker's turn runs on a thread far shallower: a compiler's deep recursion would run into the
    // thread's guard page before Wasmtime could trap.
    let recursing = wat(r#"(module
          (memory (export "memory") 1)
          (func $deep (param $depth i32) (result i32)
            (if (result i32) (i32.eqz (local.get $depth))
              (then (i32.const 0))
              (else (i32.add (call $deep (i32.sub (local.get $depth) (i32.const 1))) (i32.const 1)))))
          (func (export "_start") (drop (call $deep (i32.const 400000)))))"#);
    let mut harness = engine(settings())?;

    let ran = Run::of(&recursing).ran(&mut harness)?;
    assert_eq!(left(&mut harness, ran).exit_code, 0);

    Ok(())
}

#[test]
fn a_write_past_the_run_s_output_bound_is_refused_whole_with_nospc() -> Result<(), Unheard> {
    // Catches `/out` left unbounded, so a module grows the host's memory with what it writes until the run ends, a
    // write past the bound cut to what fits rather than refused whole, and a bound a request names not reaching the
    // executor.
    let (first, second): (&[u8], &[u8]) = (b"out/staged/a", b"out/staged/b");
    let start = format!(
        r"(local $fd i32)
        (call $write (call $creating (i32.const 64) (i32.const {})) (i32.const 4096) (i32.const 1024))
        (local.set $fd (call $creating (i32.const 128) (i32.const {})))
        (i32.store (i32.const 0) (i32.const 4096))
        (i32.store (i32.const 4) (i32.const 1024))
        (call $proc_exit (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)))",
        len(first),
        len(second),
    );
    let wasm = module(&[(64, first), (128, second)], &start);
    let limits = WasiLimits {
        fuel: None,
        memory_limit_bytes: 1 << 20,
        max_wasm_stack_bytes: 1 << 16,
        most_output_bytes: Some(1_500),
    };
    let mut harness = engine(settings())?;

    let ran = Run { limits: Some(limits), ..Run::of(&wasm) }.ran(&mut harness)?;
    let left = left(&mut harness, ran);
    // Tripwire: preview 1's `NOSPC` is error number 51.
    assert_eq!(left.exit_code, 51);
    let staged: Vec<(&str, usize)> = left.staged.iter().map(|(name, bytes)| (name.as_str(), bytes.len())).collect();
    assert_eq!(staged, [("a", 1024), ("b", 0)]);

    Ok(())
}

#[test]
fn a_run_reads_exactly_the_arguments_and_environment_it_was_handed() -> Result<(), Unheard> {
    // Catches arguments or variables lost on their way to the module, a name the contract adds of its own, such as an
    // `argv[0]` the request did not name, and variables reordered or not laid out as `name=value`.
    let start = r"
        (if (call $args_sizes_get (i32.const 4000) (i32.const 4004)) (then unreachable))
        (if (call $args_get (i32.const 5000) (i32.const 6000)) (then unreachable))
        (call $write (i32.const 1) (i32.const 6000) (i32.load (i32.const 4004)))
        (if (call $environ_sizes_get (i32.const 4008) (i32.const 4012)) (then unreachable))
        (if (call $environ_get (i32.const 5000) (i32.const 7000)) (then unreachable))
        (call $write (i32.const 2) (i32.const 7000) (i32.load (i32.const 4012)))
        (call $proc_exit (i32.add (i32.mul (i32.load (i32.const 4000)) (i32.const 100)) (i32.load (i32.const 4008))))";
    let wasm = module(&[], start);
    let mut harness = engine(settings())?;

    let bare = Run::of(&wasm).ran(&mut harness)?;
    let bare = left(&mut harness, bare);
    assert_eq!((bare.exit_code, bare.stdout, bare.stderr), (0, Vec::new(), Vec::new()));

    let handed = Run {
        args: vec![text!("rustfmt"), text!("--edition=2024")],
        env: vec![
            Variable { name: text!("RUST_LOG"), value: text!("a=b") },
            Variable { name: text!("EMPTY"), value: text!("") },
        ],
        ..Run::of(&wasm)
    }
    .ran(&mut harness)?;
    let handed = left(&mut harness, handed);
    assert_eq!(handed.exit_code, 202);
    assert_eq!(handed.stdout, b"rustfmt\0--edition=2024\0");
    assert_eq!(handed.stderr, b"RUST_LOG=a=b\0EMPTY=\0");

    Ok(())
}

/// The run of `wasm` on `input`, with no store, no arguments, and no environment, within the root's own bounds as
/// `settings` hold them.
fn run_of(settings: &WasiSettings, wasm: &[u8], input: &[u8]) -> WasiRun {
    let bounds = match settings.bounds().map(|bounds| bounds.resolve(None)) {
        Ok(Ok(bounds)) => bounds,
        unfit => panic!("the settings fit: {unfit:?}"),
    };

    WasiRun {
        module_digest: Digest::of(wasm),
        module: SharedBytes::from(wasm),
        input: SharedBytes::from(input),
        store: Vec::new(),
        args: Vec::new(),
        env: Vec::new(),
        bounds,
    }
}

/// What an executor kept compiled in `dir` runs `wasm` to, as the root's own bounds hold it.
fn ran_cached(dir: &Path, wasm: &[u8]) -> WasiOutcome {
    let settings = settings();
    let executor = match WasmWasiExecutor::with_cache_dir(&settings, dir.to_path_buf()) {
        Ok(executor) => executor,
        Err(unstarted) => panic!("{unstarted}"),
    };

    executor.run(run_of(&settings, wasm, b""), &Uncancellable)
}

/// The paths of the `.cwasm` files in `dir`.
#[allow(clippy::disallowed_methods, reason = "a test reads the cache directory it handed the executor")]
fn cached(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "cwasm"))
                .map(|path| path.display().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
#[allow(clippy::disallowed_methods, reason = "a test makes and removes the cache directory it hands the executor")]
fn an_executor_runs_a_module_another_kept_compiled_in_its_cache_directory_the_same() {
    // Catches an executor with a cache directory that writes nothing to it, or one whose module, loaded back by a
    // fresh executor, is not linked and vetted as a compiled one is, or runs to anything else.
    let dir = env::temp_dir().join(format!("aethereal-wasi-executor-cache-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    let wasm = module(&[(64, b"cached")], "(call $write (i32.const 1) (i32.const 64) (i32.const 6))");

    let compiled = ran_cached(&dir, &wasm);
    let written = cached(&dir);
    let loaded = ran_cached(&dir, &wasm);
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(written.len(), 1, "one module is kept: {written:?}");
    assert!(matches!(&compiled, WasiOutcome::Exited(Exited { exit_code: 0, stdout, .. }) if stdout == b"cached"));
    assert_eq!(loaded, compiled);
}

/// A chunk of what a run's macro host answered one invocation, as Sabi's `/macro-host` frames it: a tag byte, the
/// payload's length as a little-endian `u32`, and the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Chunk {
    /// What the proc-macro program wrote to its standard output.
    Stdout(Vec<u8>),
    /// The program exited with status 0.
    ExitedOk,
    /// The invocation failed, saying why.
    Fault(String),
}

/// The chunks `framed` holds, in order.
fn chunks(mut framed: &[u8]) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    while let [tag, a, b, c, d, rest @ ..] = framed {
        let length = usize::try_from(u32::from_le_bytes([*a, *b, *c, *d])).unwrap_or(usize::MAX).min(rest.len());
        let (payload, after) = rest.split_at(length);
        chunks.push(match tag {
            0 => Chunk::Stdout(payload.to_vec()),
            1 => Chunk::ExitedOk,
            2 => Chunk::Fault(String::from_utf8_lossy(payload).into_owned()),
            other => panic!("no chunk is tagged {other}"),
        });
        framed = after;
    }
    assert!(framed.is_empty(), "a chunk is cut short: {framed:?}");

    chunks
}

/// A proc-macro program, as `/macro-host` runs one: it reads one read's worth of its standard input, and writes
/// `macro:` and what it read to its standard output.
fn echoing_macro() -> Vec<u8> {
    let prefix: &[u8] = b"macro:";
    let start = format!(
        r"(local $read i32)
        (local.set $read (call $read (i32.const 0) (i32.const 4096) (i32.const 1024)))
        (call $write (i32.const 1) (i32.const 64) (i32.const {}))
        (call $write (i32.const 1) (i32.const 4096) (local.get $read))",
        len(prefix),
    );

    module(&[(64, prefix)], &start)
}

/// A module that asks its macro host for the program `digest` names `invocations` times in turn, each with no
/// environment and `stdin`, and leaves every chunk it read back, one invocation after another, as its result.
fn invoking_macro(digest: Digest, stdin: &[u8], invocations: u32) -> Vec<u8> {
    let (device, result): (&[u8], &[u8]) = (b"macro-host", b"out/result");
    let mut request = b"SMH1".to_vec();
    request.extend_from_slice(&digest.bytes());
    request.extend_from_slice(&0_u32.to_le_bytes());
    request.extend_from_slice(stdin);
    // Each invocation opens the device to read and write, writes its request, and reads until the host ends it.
    let start = format!(
        r"(local $fd i32) (local $read i32) (local $at i32) (local $left i32)
        (local.set $at (i32.const 8192))
        (local.set $left (i32.const {invocations}))
        (block $invoked (loop $invoke
          (br_if $invoked (i32.eqz (local.get $left)))
          (local.set $fd (call $open (i32.const 64) (i32.const {}) (i32.const 0) (i64.const 66)))
          (call $write (local.get $fd) (i32.const 256) (i32.const {}))
          (block $ended (loop $more
            (local.set $read (call $read (local.get $fd) (local.get $at) (i32.const 1024)))
            (br_if $ended (i32.eqz (local.get $read)))
            (local.set $at (i32.add (local.get $at) (local.get $read)))
            (br $more)))
          (local.set $left (i32.sub (local.get $left) (i32.const 1)))
          (br $invoke)))
        (call $write (call $creating (i32.const 128) (i32.const {})) (i32.const 8192)
          (i32.sub (local.get $at) (i32.const 8192)))",
        len(device),
        len(&request),
        len(result),
    );

    module(&[(64, device), (128, result), (256, &request)], &start)
}

/// The run of `wasm` within `settings`, its store holding each of `store`, named by its digest.
fn run_with_store(settings: &WasiSettings, wasm: &[u8], store: &[&[u8]]) -> WasiRun {
    let mut store: Vec<StoreFile> =
        store.iter().map(|bytes| StoreFile { digest: Digest::of(bytes), bytes: SharedBytes::from(*bytes) }).collect();
    store.sort_by_key(|file| file.digest);

    WasiRun { store, ..run_of(settings, wasm, b"") }
}

/// The chunks the run of `wasm` with `store` left as its result, on `executor`, which runs within `settings`.
fn macro_chunks(executor: &WasmWasiExecutor, settings: &WasiSettings, wasm: &[u8], store: &[&[u8]]) -> Vec<Chunk> {
    match executor.run(run_with_store(settings, wasm, store), &Uncancellable) {
        WasiOutcome::Exited(Exited { exit_code: 0, result: Some(result), .. }) => chunks(&result),
        other => panic!("the run exits with a result: {other:?}"),
    }
}

/// A Sabi module artifact framing `wasm`, as a build's store holds a proc-macro program.
fn framed_module(wasm: Vec<u8>) -> Vec<u8> {
    match sabi_contracts::frame(&sabi_contracts::Module(wasm)) {
        Ok(framed) => framed,
        Err(error) => panic!("the module frames: {error:?}"),
    }
}

#[test]
#[allow(clippy::disallowed_methods, reason = "a test makes and removes the cache directory it hands the executor")]
fn a_run_s_macro_host_runs_a_program_of_its_store_natively_each_time_it_is_asked() {
    // Catches `/macro-host` not mounted at the root, a program loaded from anything but its framed module in the
    // run's store, its standard input or output lost between the run and the program, a program compiled once that
    // does not run again, and a macro host whose programs, on the sibling engine they run on, the executor's disk
    // cache never keeps.
    let dir = env::temp_dir().join(format!("aethereal-wasi-macro-host-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    let settings = settings();
    let executor = match WasmWasiExecutor::with_cache_dir(&settings, dir.clone()) {
        Ok(executor) => executor,
        Err(unstarted) => panic!("{unstarted}"),
    };
    let program = framed_module(echoing_macro());
    let wasm = invoking_macro(Digest::of(&program), b"tokens", 2);

    let first = macro_chunks(&executor, &settings, &wasm, &[&program, b"another file"]);
    let again = macro_chunks(&executor, &settings, &wasm, &[&program]);
    let written = cached(&dir);
    let _ = fs::remove_dir_all(&dir);

    let invocation = [Chunk::Stdout(b"macro:".to_vec()), Chunk::Stdout(b"tokens".to_vec()), Chunk::ExitedOk];
    let expected = [&invocation[..], &invocation[..]].concat();
    assert_eq!(first, expected);
    assert_eq!(again, expected);
    assert_eq!(written.len(), 2, "the run's module and its macro program are kept compiled: {written:?}");
}

#[test]
fn a_run_s_macro_host_refuses_a_program_outside_its_store() {
    // Catches a macro host that runs any program it can find, kept compiled by another run or named by a digest the
    // run was never handed, rather than only one of the run's own store, and a refusal that ends the run rather than
    // answering the invocation.
    let settings = settings();
    let executor = match WasmWasiExecutor::new(&settings) {
        Ok(executor) => executor,
        Err(unstarted) => panic!("{unstarted}"),
    };
    let program = framed_module(echoing_macro());
    let wasm = invoking_macro(Digest::of(&program), b"tokens", 1);
    let ran = macro_chunks(&executor, &settings, &wasm, &[&program]);
    assert_eq!(ran.last(), Some(&Chunk::ExitedOk), "the program runs when the store holds it: {ran:?}");

    let refused = macro_chunks(&executor, &settings, &wasm, &[b"another file"]);

    let message = format!("macro program {} is not in this run's input closure", Digest::of(&program));
    assert_eq!(refused, [Chunk::Fault(message)]);
}

/// A module that loops forever, burning no fuel when its root is unmetered: what only a cancel ends.
fn looping() -> Vec<u8> {
    module(&[], "(loop $forever (br $forever))")
}

/// A module that counts to `n` in a loop and writes the count it reached, as decimal digits, to its result.
fn counting(n: u32) -> Vec<u8> {
    let result: &[u8] = b"out/result";
    let start = format!(
        r"(local $i i32) (local $at i32) (local $digits i32)
        (block $done (loop $again
          (br_if $done (i32.ge_u (local.get $i) (i32.const {n})))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $again)))
        (local.set $at (i32.const 4096))
        (block $written (loop $digit
          (local.set $at (i32.sub (local.get $at) (i32.const 1)))
          (i32.store8 (local.get $at) (i32.add (i32.const 48) (i32.rem_u (local.get $i) (i32.const 10))))
          (local.set $digits (i32.add (local.get $digits) (i32.const 1)))
          (local.set $i (i32.div_u (local.get $i) (i32.const 10)))
          (br_if $written (i32.eqz (local.get $i)))
          (br $digit)))
        (call $write (call $creating (i32.const 128) (i32.const {})) (local.get $at) (local.get $digits))",
        len(result),
    );

    module(&[(128, result)], &start)
}

/// An unmetered executor, within the settings every test runs within otherwise.
fn unmetered() -> (WasiSettings, WasmWasiExecutor) {
    let settings = WasiSettings { most_fuel: 0, ..settings() };
    match WasmWasiExecutor::new(&settings) {
        Ok(executor) => (settings, executor),
        Err(unstarted) => panic!("{unstarted}"),
    }
}

/// What the thread `running` came to, once it ends within the test's budget of real time: none when it did not, as a
/// thread whose run no cancel ended would not.
fn ended<T>(running: ScopedJoinHandle<'_, T>) -> Option<T> {
    waiting::until(BUDGET, || running.is_finished());
    if !running.is_finished() {
        return None;
    }

    running.join().ok()
}

/// The result a run that exited left, as text.
fn result_text(outcome: Option<WasiOutcome>) -> Option<String> {
    match outcome {
        Some(WasiOutcome::Exited(Exited { exit_code: 0, result: Some(result), .. })) => String::from_utf8(result).ok(),
        other => panic!("the run exits with a result: {other:?}"),
    }
}

#[test]
fn a_run_asked_to_stop_unwinds_and_hands_its_thread_to_the_next() {
    // Catches a run whose turn is asked to stop, as its worker's parent or deadline asks, running on unbounded on its
    // thread, so the turn never answers and the run after it on that thread never begins. Whether the stop lands
    // before the looping run is begun, as its hook is registered, or while it loops, the next run must reach its end.
    let (settings, executor) = unmetered();
    let token = CancelToken::new();
    thread::scope(|scope| {
        let running = scope.spawn(|| {
            let forever = executor.run(run_of(&settings, &looping(), b""), &token);
            let next = executor.run(run_of(&settings, &counting(1_000), b""), &Uncancellable);
            (forever, next)
        });
        token.cancel();

        let Some((forever, next)) = ended(running) else {
            panic!("the looping run unwinds as it is asked to stop");
        };
        assert!(matches!(forever, WasiOutcome::Fault { reason: WasiFaultReason::ExecutionFailed, .. }), "{forever:?}");
        assert_eq!(result_text(Some(next)).as_deref(), Some("1000"));
    });
}

#[test]
fn a_run_asked_to_stop_before_it_begins_is_never_begun() {
    // Catches a stop that came before the run registered its hook lost, so a run whose worker was already
    // interrupted loops on, holding its thread, for no one.
    let (settings, executor) = unmetered();
    let token = CancelToken::new();
    token.cancel();

    let outcome = executor.run(run_of(&settings, &looping(), b""), &token);

    assert!(matches!(outcome, WasiOutcome::Fault { reason: WasiFaultReason::ExecutionFailed, .. }), "{outcome:?}");
}

#[test]
fn cancelling_one_run_leaves_its_sibling_running_to_its_answer() {
    // Catches a cancel that interrupts every store of the engine, as a callback that ignores its own run's flag, or
    // an engine-wide deadline would, so a healthy run beside the cancelled one faults rather than answering.
    let (settings, executor) = unmetered();
    let token = CancelToken::new();
    thread::scope(|scope| {
        let forever = scope.spawn(|| executor.run(run_of(&settings, &looping(), b""), &token));
        let sibling = scope.spawn(|| executor.run(run_of(&settings, &counting(50_000_000), b""), &Uncancellable));
        token.cancel();

        assert!(ended(forever).is_some(), "the looping run unwinds as it is asked to stop");
        assert_eq!(result_text(ended(sibling)).as_deref(), Some("50000000"));
    });
}

#[test]
fn runs_after_a_cancel_run_to_their_end_and_their_macro_hosts_with_them() {
    // Catches a store made after a cancel moved the epoch whose deadline was left at its default, which traps at its
    // first check, and a macro host whose programs run on the runs' engine, where Sabi's own unarmed stores would
    // trap once any cancel has moved its epoch.
    let (settings, executor) = unmetered();
    let token = CancelToken::new();
    token.cancel();
    executor.run(run_of(&settings, &looping(), b""), &token);
    let program = framed_module(echoing_macro());
    let wasm = invoking_macro(Digest::of(&program), b"tokens", 1);

    let after = executor.run(run_of(&settings, &counting(1_000), b""), &Uncancellable);
    assert_eq!(result_text(Some(after)).as_deref(), Some("1000"));
    let invoked = macro_chunks(&executor, &settings, &wasm, &[&program]);

    assert_eq!(invoked, [Chunk::Stdout(b"macro:".to_vec()), Chunk::Stdout(b"tokens".to_vec()), Chunk::ExitedOk]);
}

/// Encodes `value` as an unsigned LEB128 byte sequence for hand-assembled WebAssembly sections.
fn leb(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let mut byte = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        bytes.push(byte);
        if value == 0 {
            break;
        }
    }

    bytes
}

/// Wraps `payload` as a WebAssembly section with id `id`.
fn wasm_section(id: u8, payload: &[u8]) -> Vec<u8> {
    let mut section = vec![id];
    section.extend(leb(payload.len()));
    section.extend_from_slice(payload);

    section
}

/// Encodes `items` as a WebAssembly vector.
fn wasm_vec(items: &[Vec<u8>]) -> Vec<u8> {
    [leb(items.len()), items.concat()].concat()
}

/// Encodes `text` as a WebAssembly UTF-8 name.
fn wasm_name(text: &str) -> Vec<u8> {
    [leb(text.len()), text.as_bytes().to_vec()].concat()
}

/// A minimal preview-1 WASI module that exports a 1-page linear `memory` and `_start`, throws and catches a
/// WebAssembly exception (allocating the store's lazy GC heap out of the pooling `MemoryPool`), and spins briefly so
/// sibling concurrent runs overlap while holding both memories.
fn throwing_wasi_module(iterations: u32) -> Vec<u8> {
    let types = wasm_vec(&[vec![0x60, 1, 0x7f, 0], vec![0x60, 0, 0]]);
    let functions = wasm_vec(&[vec![1]]);
    let memories = wasm_vec(&[vec![0x00, 0x01]]);
    let tags = wasm_vec(&[vec![0x00, 0x00]]);
    let exports = wasm_vec(&[[wasm_name("memory"), vec![2, 0]].concat(), [wasm_name("_start"), vec![0, 0]].concat()]);
    let mut body = vec![
        1, 1, 0x7f, // 1 local i32 (index 0)
        0x02, 0x7f, // block (result i32)
        0x1f, 0x40, 0x01, 0x00, 0x00, 0x00, // try_table (catch 0 0)
        0x41, 42, // i32.const 42
        0x08, 0x00, // throw 0
        0x0b, // end try_table
        0x41, 0,    // i32.const 0
        0x0b, // end block
        0x1a, // drop caught value
        0x41, // i32.const iterations (signed LEB128 via unsigned loop below)
    ];
    let mut signed = i64::from(iterations);
    loop {
        let byte = u8::try_from(signed & 0x7f).unwrap_or(0);
        signed >>= 7;
        let done = (signed == 0 && (byte & 0x40) == 0) || (signed == -1 && (byte & 0x40) != 0);
        body.push(if done {
            byte
        } else {
            byte | 0x80
        });
        if done {
            break;
        }
    }
    body.extend([
        0x21, 0, // local.set 0
        0x03, 0x40, // loop
        0x20, 0, // local.get 0
        0x41, 1,    // i32.const 1
        0x6b, // i32.sub
        0x22, 0, // local.tee 0
        0x0d, 0,    // br_if 0
        0x0b, // end loop
        0x0b, // end func
    ]);
    let bodies = wasm_vec(&[[leb(body.len()), body].concat()]);

    [
        b"\0asm\x01\0\0\0".to_vec(),
        wasm_section(1, &types),
        wasm_section(3, &functions),
        wasm_section(5, &memories),
        wasm_section(13, &tags),
        wasm_section(7, &exports),
        wasm_section(10, &bodies),
    ]
    .concat()
}

#[test]
fn concurrent_pooled_wasi_runs_with_exceptions_do_not_exhaust_memory_stripe() {
    // Catches `WasmWasiExecutor`'s pooled `throughput_engine` exhausting memory stripe 0 (`maximum concurrent limit
    // of 4 for memory stripe 0 reached`) when `most_concurrent_runs` parallel Sabi steps each hold a linear memory
    // and allocate a lazy GC heap for WebAssembly exceptions simultaneously.
    let settings = WasiSettings { most_concurrent_runs: 4, most_fuel: 0, ..settings() };
    let executor = WasmWasiExecutor::new(&settings).unwrap_or_else(|unstarted| panic!("{unstarted}"));
    let wasm = throwing_wasi_module(2_000_000);
    let barrier = Barrier::new(4);

    thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    executor.run(run_of(&settings, &wasm, b""), &Uncancellable)
                })
            })
            .collect();
        for (index, handle) in handles.into_iter().enumerate() {
            let outcome = handle.join().unwrap_or_else(|_| panic!("worker {index} panicked"));
            assert!(
                matches!(outcome, WasiOutcome::Exited(ref exited) if exited.exit_code == 0),
                "concurrent run {index} failed: {outcome:?}"
            );
        }
    });
}
