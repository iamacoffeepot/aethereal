//! Rust-semantic floating-point math helpers backed directly by `std` on `wasm32-unknown-unknown` (ADR-0066).

/// Rust `f32::round` (ties away from zero, unlike WASM `f32.nearest` ties-to-even).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_round(x: f32) -> f32 {
    x.round()
}

/// Rust `f64::round` (ties away from zero).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_round(x: f64) -> f64 {
    x.round()
}

/// Rust `f32::min` (prefers non-NaN, unlike WASM `f32.min` NaN propagation).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_min(a: f32, b: f32) -> f32 {
    a.min(b)
}

/// Rust `f32::max` (prefers non-NaN).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_max(a: f32, b: f32) -> f32 {
    a.max(b)
}

/// Rust `f64::min` (prefers non-NaN).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_min(a: f64, b: f64) -> f64 {
    a.min(b)
}

/// Rust `f64::max` (prefers non-NaN).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_max(a: f64, b: f64) -> f64 {
    a.max(b)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_sin(x: f32) -> f32 {
    x.sin()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_cos(x: f32) -> f32 {
    x.cos()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_hypot(x: f32, y: f32) -> f32 {
    x.hypot(y)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_exp(x: f32) -> f32 {
    x.exp()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_log2(x: f32) -> f32 {
    x.log2()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_mul_add(a: f32, b: f32, c: f32) -> f32 {
    a.mul_add(b, c)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_sin(x: f64) -> f64 {
    x.sin()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_cos(x: f64) -> f64 {
    x.cos()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_hypot(x: f64, y: f64) -> f64 {
    x.hypot(y)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_exp(x: f64) -> f64 {
    x.exp()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_log2(x: f64) -> f64 {
    x.log2()
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_mul_add(a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}
