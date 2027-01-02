// The GPU tests print which adapter ran, or why a local machine skipped them.
#![allow(clippy::print_stderr)]

//! Opening a real GPU adapter for the tests that draw on one.
//!
//! Locally, a machine without a GPU adapter skips the GPU tests and prints why. In CI, the `Test` job installs
//! Mesa's software Vulkan driver (lavapipe) and sets `AETHEREAL_REQUIRE_GPU=1` so a missing or broken driver fails
//! those tests instead of silently passing by skipping them.

use std::env;
use std::ffi::OsStr;

/// Environment variable CI sets to forbid GPU tests from skipping when no adapter opens.
const REQUIRE_GPU: &str = "AETHEREAL_REQUIRE_GPU";

/// Whether `value` enables `AETHEREAL_REQUIRE_GPU` (any non-empty value other than `"0"`).
fn required_from(value: Option<&OsStr>) -> bool {
    value.is_some_and(|raw| !raw.is_empty() && raw != "0")
}

/// Whether this run forbids GPU tests from skipping when no adapter opens.
///
/// Reads `AETHEREAL_REQUIRE_GPU` directly because test binaries do not pass host settings through `Bootstrap`; CI
/// sets it alongside Mesa's lavapipe driver so GPU tests fail rather than silently skip on a headless runner.
fn required() -> bool {
    required_from(env::var_os(REQUIRE_GPU).as_deref())
}

/// Opens a device and queue on a primary backend adapter, returning its name, or skips locally when none is available.
///
/// # Panics
///
/// Panics if `AETHEREAL_REQUIRE_GPU` is set and no adapter opens.
#[must_use]
pub fn primary(purpose: &str) -> Option<(wgpu::Device, wgpu::Queue, String)> {
    let mut described = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    described.backends &= wgpu::Backends::PRIMARY;
    open(described, purpose)
}

/// Opens a device and queue on a Vulkan adapter, returning its name, or skips locally when none is available.
///
/// Only Vulkan is requested so wgpu's noop device is never mistaken for a real GPU.
///
/// # Panics
///
/// Panics if `AETHEREAL_REQUIRE_GPU` is set and no Vulkan adapter opens.
#[must_use]
pub fn vulkan(purpose: &str) -> Option<(wgpu::Device, wgpu::Queue, String)> {
    let described = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    open(described, purpose)
}

/// A device that draws nothing and its queue, for a test that looks at no pixels: what it is asked to make is checked as
/// a GPU checks it.
#[must_use]
pub fn noop() -> (wgpu::Device, wgpu::Queue) {
    wgpu::Device::noop(&wgpu::DeviceDescriptor::default())
}

fn open(described: wgpu::InstanceDescriptor, purpose: &str) -> Option<(wgpu::Device, wgpu::Queue, String)> {
    match try_open(described) {
        Ok((device, queue, adapter)) => {
            eprintln!("ran adapter={adapter:?}");
            Some((device, queue, adapter))
        }
        Err(why) => {
            assert!(!required(), "{REQUIRE_GPU} is set, but no GPU adapter opened ({purpose}): {why}");
            eprintln!("skipped: no GPU adapter ({purpose}): {why}");
            None
        }
    }
}

fn try_open(described: wgpu::InstanceDescriptor) -> Result<(wgpu::Device, wgpu::Queue, String), String> {
    let instance = wgpu::Instance::new(described);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .map_err(|error| error.to_string())?;
    let name = adapter.get_info().name;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .map_err(|error| error.to_string())?;

    Ok((device, queue, name))
}

#[test]
fn require_gpu_env_value_parses_presence_and_zero() {
    assert!(!required_from(None));
    assert!(!required_from(Some(OsStr::new(""))));
    assert!(!required_from(Some(OsStr::new("0"))));
    assert!(required_from(Some(OsStr::new("1"))));
    assert!(required_from(Some(OsStr::new("true"))));
}
