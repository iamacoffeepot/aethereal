# Starting a Hub and Linking an Engine

An engine exposes its tools to an agent by dialing a running **hub** (`aethereal-hub`) over TCP (ADR-0038, ADR-0040).
The hub holds the MCP server on loopback (`8890` by default) and listens for engines on the link port (`8892` by
default).

## 1. Start the hub

Build and run `aethereal-hub`, giving it a directory for its binary store (`--root`):

```sh
cargo build --release -p aethereal-hub
./target/release/aethereal-hub --link-port 8892 --root store
```

Every setting in `aethereal-hub` can be set by flag, named within its section (`--engines.most-calls`) or by a bare
name the hub gives it (`--link-port`, `--root`), by `--set <section>.<field>=<value>`, or by environment variable
prefixed with `AETHEREAL_HUB_` (for example `AETHEREAL_HUB_LINK_PORT=8892`, `AETHEREAL_HUB_ENGINES_MOST_CALLS=8`). Run `aethereal-hub --help` for the full
flag list.

## 2. Mint a token (or spawn from the store)

Every engine must present a single-use 16-byte token in its `Up::Hello` frame (ADR-0040):

- **Started by hand**: call the hub's `mint_token` MCP tool. It returns the exact `--link.hub`, `--link.port`, and
  `--link.hub-token` arguments to pass to your engine (valid for `engines.token_within_millis`, 10 minutes by default, and consumed on the
  first `Hello`).
- **Spawned by the hub**: check the engine binary into the hub's store with `check_in`, then call `spawn_engine`. The
  hub mints a token internally and passes it to the child process, with `--files.code` naming the engine's `Code`.

An engine started without `--link.hub-token` fails during bootstrap (`NoToken`). When the link drops, `Link` ends the
program: no linked engine outlives its link.

## 3. Limits both sides must share

A link frame travels as a blob inside each engine (`aethereal_link::limits::check`, ADR-0038, ADR-0042). Both the hub
and the engine check their limits at bootstrap and refuse to start if the engine's limits are smaller than the link's
frame limit:

| Setting | Hub flag / key | Engine flag / key | Rule |
| --- | --- | --- | --- |
| Frame limit | `--link-most-bytes` (`engines.most_bytes`, default 1 MiB) | `--link.most-bytes` (`link.most_bytes`, default 1 MiB) | Match both sides. Raise both (e.g. `16777216` for 16 MiB) when returning large PNGs from `capture_frame`. |
| Turn read limit | `--set engine.read_limit=N` | `EngineSettings::read_limit` (`--set engine.read_limit=N`) | Must be `>= most_bytes` on both sides, or bootstrap fails with `ReadLimitTooLow`. |
| Blob budget | `--set engine.blob_bytes=N` | `EngineSettings::blob_bytes` (`--set engine.blob_bytes=N`) | Must be `>= most_bytes` on both sides, or bootstrap fails with `BlobBytesTooLow`. |
| Mail budget | `EngineSettings::mail_bytes` (16 MiB in `aethereal-hub`) | `EngineSettings::mail_bytes` | Large enough for queued mail and frames (e.g. `1 << 24`). |
| Link revision | `aethereal_link::REVISION` | `aethereal_link::REVISION` | Hub and engine must speak the same revision; otherwise the hub replies `Down::Refused(Refusal::Revision { .. })`. |

For example, to link an engine that sends 16 MiB frame captures (`linked_window` uses `16 << 20`), start the hub with:

```sh
./target/release/aethereal-hub \
    --link-port 8892 \
    --root store \
    --link-most-bytes 16777216 \
    --set engine.read_limit=16777216
```

## 4. Wiring a linked engine program

List `Tcp`, `Tools`, `Link` (configured with `LinkSettings`), any sibling roots your tools need (such as `Files`), and
a `Toolbox<(…), Tools>`. Set `EngineSettings::read_limit` and `EngineSettings::blob_bytes` to at least
`link.most_bytes`:

```rust
use aethereal_chassis_headless::Headless;
use aethereal_files::{Files, ReadTool};
use aethereal_link::{Link, LinkSettings};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tcp::Tcp;
use aethereal_tools::{LogsTool, Toolbox, Tools};

/// Builds a linked engine program whose engine limits match `most_bytes`.
fn linked_program(most_bytes: u32, token: Vec<u8>) -> aethereal_substrate::Program<
    Headless,
    (Toolbox<(ReadTool, LogsTool), Tools>, (Files, (Link, (Tools, (Tcp, ()))))),
> {
    let link = LinkSettings { most_bytes, token, ..LinkSettings::default() };
    let engine = EngineSettings {
        read_limit: most_bytes,
        blob_bytes: u64::from(most_bytes).max(16 << 20),
        mail_bytes: 16 << 20,
        ..EngineSettings::default()
    };

    Headless::program()
        .with_engine(engine)
        .root::<Tcp>()
        .root::<Tools>()
        .root_with::<Link>(link)
        .root::<Files>()
        .root::<Toolbox<(ReadTool, LogsTool), Tools>>()
}

fn main() {
    // Valid settings compile with matching limits (in a binary, call `.launch("my_engine")`).
    let _ready = linked_program(16 << 20, vec![0x11; 16]);

    // If `engine.read_limit` is smaller than `link.most_bytes`, bootstrap refuses to start.
    let link = LinkSettings { most_bytes: 2 << 20, token: vec![0x11; 16], ..LinkSettings::default() };
    let too_small = EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() };
    let mismatched = Headless::program()
        .with_engine(too_small)
        .root::<Tcp>()
        .root::<Tools>()
        .root_with::<Link>(link);

    let err = Harness::of(mismatched).err().expect("mismatched read_limit must fail bootstrap");
    match err {
        Unheard::Program(why) => assert!(why.contains("read_limit"), "unexpected error: {why}"),
        other => panic!("expected Unheard::Program, got {other:?}"),
    }
}
```
