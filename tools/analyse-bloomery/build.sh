#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SABI="${SABI_ROOT:-}"
SABI_COST="${SABI_COST_ROOT:-}"
SABI_ATTENTION="${SABI_ATTENTION_ROOT:-}"
TOOLCHAIN="${SABI_TOOLCHAIN:-1.100.1}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
MODE="wasm"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --sabi)
            SABI="$2"
            shift 2
            ;;
        --sabi-cost)
            SABI_COST="$2"
            shift 2
            ;;
        --sabi-attention)
            SABI_ATTENTION="$2"
            shift 2
            ;;
        --check)
            MODE="check"
            shift
            ;;
        -h|--help)
            echo "Usage: ./tools/analyse-bloomery/build.sh --sabi <path> --sabi-cost <path> --sabi-attention <path> [--check]"
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

for var in SABI SABI_COST SABI_ATTENTION; do
    if [[ -z "${!var}" ]]; then
        echo "Missing required checkout path for $var (pass --sabi, --sabi-cost, and --sabi-attention)." >&2
        exit 1
    fi
done

SABI="$(cd "$SABI" && pwd)"
SABI_COST="$(cd "$SABI_COST" && pwd)"
SABI_ATTENTION="$(cd "$SABI_ATTENTION" && pwd)"

# Generate canonical-path bridge manifests under target/bridge/ so Cargo resolves
# one canonical rustc_* tree across sabi, sabi-cost, and sabi-attention without
# mutating any upstream checkout.
BRIDGE="$TARGET_DIR/bridge"
rm -rf "$BRIDGE"
mkdir -p "$BRIDGE/sabi-cost-rustc" "$BRIDGE/sabi-attention-pass" "$BRIDGE/bin"

python3 - "$SABI" "$SABI_COST" "$SABI_ATTENTION" "$ROOT" "$BRIDGE" << "PYEOF"
import re
import sys
from pathlib import Path

sabi, sabi_cost, sabi_attention, root, bridge = map(Path, sys.argv[1:6])

def rewrite_manifest(src_toml: Path, crate_dir: Path, dst_dir: Path, sabi_root: Path):
    text = src_toml.read_text()
    def repl(match):
        rel = match.group(1)
        if rel.startswith("../sabi/"):
            resolved = sabi_root / rel[len("../sabi/"):]
        else:
            resolved = (crate_dir / rel).resolve()
        return f"path = \"{resolved}\""
    text = re.sub(r"path\s*=\s*\"([^\"]+)\"", repl, text)
    if "[lib]" not in text:
        lib_rs = (crate_dir / "src/lib.rs").resolve()
        text += f"\n[lib]\npath = \"{lib_rs}\"\n"
    (dst_dir / "Cargo.toml").write_text(text)

rewrite_manifest(
    sabi_cost / "driver/sabi-cost-rustc/Cargo.toml",
    sabi_cost / "driver/sabi-cost-rustc",
    bridge / "sabi-cost-rustc",
    sabi,
)
rewrite_manifest(
    sabi_attention / "driver/sabi-attention-pass/Cargo.toml",
    sabi_attention / "driver/sabi-attention-pass",
    bridge / "sabi-attention-pass",
    sabi,
)

main_rs = (root / "src/main.rs").resolve()
driver_dir = sabi / "programs/analyse/driver"
program_dir = sabi / "crates/sabi-program"
rustc_middle = sabi / "factory/rust/compiler/rustc_middle"
rustc_session = sabi / "factory/rust/compiler/rustc_session"
patched = sabi / "factory/rust/patched-crates"

manifest = "\n".join([
    "[package]",
    "name = \"analyse-bloomery\"",
    "version = \"0.1.0\"",
    "edition = \"2024\"",
    "publish = false",
    "",
    "[[bin]]",
    "name = \"analyse\"",
    f"path = \"{main_rs}\"",
    "",
    "[dependencies]",
    f"sabi-analyse-driver = {{ path = \"{driver_dir}\" }}",
    f"sabi-program = {{ path = \"{program_dir}\" }}",
    "sabi-cost-rustc = { path = \"../sabi-cost-rustc\" }",
    "sabi-attention-pass = { path = \"../sabi-attention-pass\" }",
    f"rustc_middle = {{ path = \"{rustc_middle}\" }}",
    f"rustc_session = {{ path = \"{rustc_session}\" }}",
    "",
    "[workspace]",
    "resolver = \"2\"",
    "",
    "[profile.release]",
    "debug = false",
    "",
    "[patch.crates-io]",
    f"rustc-hash = {{ path = \"{patched}/rustc-hash\" }}",
    f"hashbrown = {{ path = \"{patched}/hashbrown\" }}",
    f"hashbrown-0-16 = {{ package = \"hashbrown\", path = \"{patched}/hashbrown-0-16\" }}",
    f"wasmi_core = {{ path = \"{patched}/wasmi_core\" }}",
    "",
])
(bridge / "bin/Cargo.toml").write_text(manifest)
PYEOF

if [[ -f "$SABI/factory/Cargo.lock" ]]; then
    cp "$SABI/factory/Cargo.lock" "$BRIDGE/bin/Cargo.lock"
fi

VERBOSE="$(rustc "+$TOOLCHAIN" -vV)"
RELEASE="$(echo "$VERBOSE" | awk "/^release: /{print \$2}")"
COMMIT="$(echo "$VERBOSE" | awk "/^commit-hash: /{print \$2}")"
DATE="$(echo "$VERBOSE" | awk "/^commit-date: /{print \$2}")"
HOST_TRIPLE="$(echo "$VERBOSE" | awk "/^host: /{print \$2}")"
VERSION_LINE="$(rustc "+$TOOLCHAIN" -V)"
CFG_VERSION="${VERSION_LINE#rustc }"

export RUSTC_BOOTSTRAP=1
export RUSTC_INSTALL_BINDIR="bin"
export CFG_RELEASE="$RELEASE"
export CFG_RELEASE_CHANNEL="stable"
export CFG_VERSION="$CFG_VERSION"
export CFG_VER_HASH="$COMMIT"
export CFG_VER_DATE="$DATE"
export CFG_VIRTUAL_RUST_SOURCE_BASE_DIR="/rustc/$COMMIT"
export CFG_VIRTUAL_RUSTC_DEV_SOURCE_BASE_DIR="/rustc-dev/$COMMIT"
export CARGO_TARGET_DIR="$TARGET_DIR"

if [[ "$MODE" == "check" ]]; then
    echo "==> checking analyse-bloomery (rustc $RELEASE, $HOST_TRIPLE)"
    CFG_COMPILER_HOST_TRIPLE="$HOST_TRIPLE" \
        cargo "+$TOOLCHAIN" check --manifest-path "$BRIDGE/bin/Cargo.toml" --bin analyse
    exit 0
fi

UNWIND_SYSROOT="$SABI/build/sysroots/wasm32-wasip1-compiler"
if [[ ! -d "$UNWIND_SYSROOT" ]]; then
    echo "Missing Sabi wasm32-wasip1 unwinding sysroot at $UNWIND_SYSROOT (build Sabi first)." >&2
    exit 1
fi

echo "==> building analyse.wasm (rustc $RELEASE, wasm32-wasip1)"
CFG_COMPILER_HOST_TRIPLE="wasm32-wasip1" \
    RUSTC_WRAPPER="$SABI/factory/rustc-any-directory" \
    RP_FACTORY_REPOSITORY="$SABI" \
    CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS="--sysroot=$UNWIND_SYSROOT -Cpanic=unwind -Clink-arg=-zstack-size=67108864 -Clink-arg=--export=__stack_pointer -Cllvm-args=-phi-elim-split-all-critical-edges -Ctarget-feature=+simd128,+relaxed-simd,+nontrapping-fptoint,+sign-ext,+bulk-memory,+mutable-globals,+exception-handling -Ccodegen-units=16 -Cmetadata=sabi-bloomery-1" \
    cargo "+$TOOLCHAIN" build --release --target wasm32-wasip1 --manifest-path "$BRIDGE/bin/Cargo.toml" --bin analyse

echo "built: $TARGET_DIR/wasm32-wasip1/release/analyse.wasm"
