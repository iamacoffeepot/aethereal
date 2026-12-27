//! Two-stage GPU shaders and semantic word bank for [`VoidBackdrop`](super::VoidBackdrop).
//!
//! Stage 1 (`FIELD_WGSL`) renders a 6-layer parallax Ukiyo-e ocean swell field into a quarter-resolution
//! `Rgba16Float` offscreen texture encoding `(density, contour, angle, semantic_layer)`.
//! Stage 2 (`MAPPER_WGSL`) reads that field texture, a standalone `CreateGlyphAtlas` MSDF texture + `Storage` slot
//! table, and the semantic `WORD_BANK` texture to render monochrome typography on warm washi paper in 2 triangles.

/// Width in texels of the semantic [`word_bank_pixels`] texture (`128` characters per repeating row).
pub const WORD_BANK_WIDTH: u32 = 128;

/// Height in texels of the semantic [`word_bank_pixels`] texture (`6` semantic ocean layers).
pub const WORD_BANK_HEIGHT: u32 = 6;

/// Size in bytes of the `Params` uniform block shared by both stages (`16` × `f32` = `64` bytes).
pub const PARAMS_BYTES: u32 = 64;

/// Size in bytes of one `GlyphSlot` record in Stage 2's read-only storage buffer (`uv_rect` + `cell_rect` = `32` bytes).
pub const GLYPH_SLOT_BYTES: u32 = 32;

/// Stage 1 fragment shader: generates the 6-layer parallax Ukiyo-e ocean swell field into `Target::End`
/// (`Rgba16Float`). Knows nothing about characters, fonts, or paper colours.
pub const FIELD_WGSL: &str = r"
struct Params {
    resolution: vec2<f32>,
    time: f32,
    scale: f32,
    cell_height: f32,
    mapper: f32,
    focus: f32,
    edge_strokes: f32,
    variable_weight: f32,
    contrast: f32,
    weight_bias: f32,
    range_per_cell: f32,
    dark_mode: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}

@group(1) @binding(0) var<uniform> params: Params;

fn hash21(p_in: vec2<f32>) -> f32 {
    var p = fract(p_in * vec2<f32>(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var sum = 0.0;
    var amp = 0.52;
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    for (var i = 0; i < 4; i = i + 1) {
        sum += amp * vnoise(p);
        p = rot * p * 2.03 + vec2<f32>(17.1, 31.7);
        amp *= 0.5;
    }
    return sum;
}

fn trochoid(x: f32) -> f32 {
    let s = sin(x);
    return sin(x + 0.68 * s + 0.16 * sin(2.0 * x));
}

fn wave_height(wx: f32, phase: f32, kx: f32, sr: f32, sl: f32, seed: f32) -> f32 {
    let r = trochoid(wx * kx - phase * sr + seed);
    let l = trochoid(wx * (kx * 0.76) + phase * sl - seed * 0.6);
    let b = 0.58 + 0.42 * sin(wx * 0.29 + phase * 0.22 + seed);
    return (0.64 * r + 0.36 * l) * b;
}

fn eval_ukiyo_layer(
    v: f32,
    wx: f32,
    phase: f32,
    base_v: f32,
    amp: f32,
    depth: f32,
    kx: f32,
    sr: f32,
    sl: f32,
    seed: f32,
    strength: f32,
    foam_scale: f32,
) -> vec4<f32> {
    let spray_reach = 0.045 * foam_scale;
    if (v < base_v - amp - 0.020 - spray_reach) {
        return vec4<f32>(-1.0, 0.0, 0.0, 0.0);
    }

    let h0 = wave_height(wx, phase, kx, sr, sl, seed);
    let approx_dy = v - (base_v - amp * h0);
    let spray_band = select(0.0, spray_reach, h0 > 0.35);
    if (approx_dy < -0.020 - spray_band) {
        return vec4<f32>(-1.0, 0.0, 0.0, 0.0);
    }

    let detail = 0.014 * sin(wx * kx * 2.3 + phase * (sr + 0.15) + seed * 2.0)
               + 0.008 * (fbm(vec2<f32>(wx * 1.4 - phase * 0.22, seed)) - 0.5);
    let dy = approx_dy + detail;

    if (dy < 0.0) {
        if (dy > -spray_reach && h0 > 0.35) {
            let spray_n = fbm(vec2<f32>(wx * 8.5 - phase * 1.2, dy * 45.0 + seed));
            let falloff = 1.0 - smoothstep(0.0, spray_reach, -dy);
            if (spray_n * falloff > 0.56) {
                return vec4<f32>(0.22, 0.0, 0.0, 0.25);
            }
        }
        return vec4<f32>(-1.0, 0.0, 0.0, 0.0);
    }

    let eps = 0.04;
    let h1 = wave_height(wx + eps, phase, kx, sr, sl, seed);
    let slope = -amp * ((h1 - h0) / eps);

    let angle = fract(atan2(slope * 2.2, 1.0) / 3.14159265 + 1.0);
    let foam_noise = fbm(vec2<f32>(wx * 4.2 - phase * 0.75 + seed, dy * 18.0));
    let crest_energy = clamp(0.45 + 0.65 * h0, 0.2, 1.15);
    let foam_thick = (0.020 + 0.026 * foam_noise * crest_energy) * foam_scale;

    if (dy < foam_thick) {
        let top_lip = 1.0 - smoothstep(0.0, 0.005, dy);
        let curl_fleck = smoothstep(0.70, 0.86, foam_noise);
        let density = mix(0.0, 0.14, curl_fleck);
        let contour = clamp(top_lip * 0.92, 0.0, 1.0);
        return vec4<f32>(density, contour, angle, 0.25);
    }

    let body = (dy - foam_thick) / depth;
    let under_crest_shadow = exp(-body * 2.4);
    let rib_phase = dy * 82.0 - h0 * 5.6 - sin(wx * 2.1 - phase * 0.45 + seed) * 2.6;
    let ribs = 0.5 + 0.5 * sin(rib_phase);
    let rib_pattern = 0.42 + 0.58 * pow(ribs, 1.3);

    let curl_hollow = smoothstep(-0.20, 0.50, -slope) * exp(-body * 1.5) * 0.35;
    let density = clamp((strength * (0.12 + 0.88 * under_crest_shadow) * rib_pattern) + curl_hollow, 0.06, 1.0);

    let rib_contour = smoothstep(0.88, 0.97, ribs) * under_crest_shadow * 0.55;
    // Semantic rows 0..5 packed into Field.a:
    //   0.08 -> 0: sky / mist
    //   0.25 -> 1: breaking foam / spray
    //   0.42 -> 2: surface ripple / shallow current
    //   0.58 -> 3: rolling wave body / woodblock swell
    //   0.75 -> 4: curling eddy / tide
    //   0.92 -> 5: deep trough / shadowed underside
    let semantic = select(
        select(0.42, 0.58, density > 0.34),
        select(0.75, 0.92, density > 0.72),
        density > 0.56,
    );
    return vec4<f32>(density, rib_contour, angle, semantic);
}

@fragment
fn field_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let wave_unit = 230.0 * params.scale;
    let wx = (uv.x * params.resolution.x) / wave_unit;
    let wy = (uv.y * params.resolution.y) / wave_unit;
    let v = uv.y;
    let phase = params.time * 0.62;

    var hit = eval_ukiyo_layer(v, wx, phase, 0.89, 0.068, 0.19, 1.38, 0.42, 0.28, 0.4, 1.00, 1.25);
    if (hit.x < 0.0) { hit = eval_ukiyo_layer(v, wx + 0.9, phase * 0.90, 0.77, 0.082, 0.20, 1.12, 0.35, 0.23, 2.1, 0.92, 1.15); }
    if (hit.x < 0.0) { hit = eval_ukiyo_layer(v, wx + 2.1, phase * 0.78, 0.64, 0.088, 0.21, 0.90, 0.28, 0.19, 4.3, 0.82, 1.05); }
    if (hit.x < 0.0) { hit = eval_ukiyo_layer(v, wx + 3.4, phase * 0.64, 0.51, 0.072, 0.20, 0.72, 0.22, 0.15, 1.5, 0.68, 0.90); }
    if (hit.x < 0.0) { hit = eval_ukiyo_layer(v, wx + 4.8, phase * 0.50, 0.40, 0.048, 0.18, 0.56, 0.16, 0.11, 5.7, 0.50, 0.70); }
    if (hit.x < 0.0) { hit = eval_ukiyo_layer(v, wx + 6.2, phase * 0.36, 0.31, 0.026, 0.15, 0.44, 0.11, 0.08, 3.2, 0.34, 0.50); }

    if (hit.x >= 0.0) {
        return hit;
    }

    let mist = fbm(vec2<f32>(wx * 0.42 - phase * 0.08, wy * 1.1 + 1.2));
    let horizon_fade = smoothstep(0.05, 0.30, v);
    let cloud_band = smoothstep(0.56, 0.76, mist) * (0.45 + 0.55 * horizon_fade);
    return vec4<f32>(cloud_band * 0.20, 0.0, 0.0, 0.08);
}
";

/// Stage 2 draw program in the window's `Interface` pass (`PinLayer::Back`): maps Stage 1's field texture onto
/// `IBM Plex Mono` MSDF typography from a standalone `CreateGlyphAtlas` using 2 triangles.
pub const MAPPER_WGSL: &str = r"
struct Params {
    resolution: vec2<f32>,
    time: f32,
    scale: f32,
    cell_height: f32,
    mapper: f32,
    focus: f32,
    edge_strokes: f32,
    variable_weight: f32,
    contrast: f32,
    weight_bias: f32,
    range_per_cell: f32,
    dark_mode: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}

struct GlyphSlot {
    uv_rect: vec4<f32>,
    cell_rect: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var field_tex: texture_2d<f32>;
@group(0) @binding(2) var msdf_atlas: texture_2d<f32>;
@group(0) @binding(3) var word_bank: texture_2d<f32>;
@group(0) @binding(4) var linear_sampler: sampler;
@group(0) @binding(5) var<storage, read> glyph_slots: array<GlyphSlot>;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>) -> Between {
    let clip = vec2<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0);
    return Between(vec4<f32>(clip, 0.0, 1.0), corner);
}

fn hash21(p_in: vec2<f32>) -> f32 {
    var p = fract(p_in * vec2<f32>(127.1, 311.7));
    p += dot(p, p + 34.12);
    return fract(p.x * p.y);
}

fn paper_grain(pos: vec2<f32>) -> f32 {
    let g1 = hash21(floor(pos * 0.75));
    let g2 = hash21(floor(pos * 0.25 + vec2<f32>(13.0, 29.0)));
    return (g1 * 0.65 + g2 * 0.35) - 0.5;
}

fn median3(r: f32, g: f32, b: f32) -> f32 {
    return max(min(r, g), min(max(r, g), b));
}

fn sample_msdf_ascii(code: u32, local_uv: vec2<f32>, cell_h: f32, optical_bias: f32) -> f32 {
    if (code <= 32u || code > 126u) {
        return 0.0;
    }
    let slot = glyph_slots[code - 32u];
    if (slot.uv_rect.z <= 0.0 || slot.cell_rect.z <= 0.0 || slot.cell_rect.w <= 0.0) {
        return 0.0;
    }
    let rel = (local_uv - slot.cell_rect.xy) / slot.cell_rect.zw;
    if (rel.x < 0.0 || rel.x > 1.0 || rel.y < 0.0 || rel.y > 1.0) {
        return 0.0;
    }
    let uv = slot.uv_rect.xy + clamp(rel, vec2<f32>(0.0), vec2<f32>(1.0)) * slot.uv_rect.zw;
    let m = textureSampleLevel(msdf_atlas, linear_sampler, uv, 0.0).rgb;
    let sd = median3(m.r, m.g, m.b) - 0.5;
    let small_boost = clamp((13.0 - cell_h) * 0.008, 0.0, 0.05);
    let screen_pixel_range = max(cell_h * params.range_per_cell, 1.5);
    return clamp((sd + optical_bias + small_boost) * screen_pixel_range + 0.5, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn directional_stroke_ascii(angle: f32) -> u32 {
    let sector = u32(floor(fract(angle + 0.125) * 4.0)) % 4u;
    if (sector == 0u) { return 45u; }
    if (sector == 1u) { return 47u; }
    if (sector == 2u) { return 124u; }
    return 92u;
}

fn woodblock_ramp_ascii(density: f32) -> u32 {
    let step = u32(clamp(floor(density * 14.5), 0.0, 14.0));
    switch (step) {
        case 0u, 1u: { return 32u; }
        case 2u:     { return 46u; }
        case 3u:     { return 44u; }
        case 4u:     { return 58u; }
        case 5u:     { return 45u; }
        case 6u:     { return 126u; }
        case 7u:     { return 43u; }
        case 8u:     { return 42u; }
        case 9u:     { return 105u; }
        case 10u:    { return 73u; }
        case 11u:    { return 86u; }
        case 12u:    { return 70u; }
        case 13u:    { return 78u; }
        default:     { return 35u; }
    }
}

fn engraving_ascii(density: f32, angle: f32) -> u32 {
    if (density < 0.14) { return 32u; }
    if (density < 0.28) { return 46u; }
    if (density < 0.42) { return 44u; }
    if (density < 0.56) { return 126u; }
    if (density < 0.74) { return directional_stroke_ascii(angle); }
    return 61u;
}

fn word_bank_ascii(semantic_row: i32, cell_idx: vec2<f32>, density: f32) -> u32 {
    let col = i32(cell_idx.x + cell_idx.y * 17.0) & 127;
    let raw = u32(round(textureLoad(word_bank, vec2<i32>(col, clamp(semantic_row, 0, 5)), 0).r * 255.0));
    if (raw <= 32u) {
        if (density > 0.72) { return 58u; }
        if (density > 0.45) { return 46u; }
        return 32u;
    }
    if (density > 0.68 && raw >= 97u && raw <= 122u) {
        return raw - 32u;
    }
    if (density < 0.36 && raw >= 65u && raw <= 90u) {
        return raw + 32u;
    }
    return raw;
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    let pos = between.at.xy;
    let res = max(params.resolution, vec2<f32>(1.0));
    let grain = paper_grain(pos);

    let is_soft = params.focus > 0.5;
    let is_dark = params.dark_mode > 0.5;
    let washi_ground = select(
        vec3<f32>(0.945, 0.932, 0.902) + vec3<f32>(grain * 0.018),
        vec3<f32>(0.948, 0.936, 0.908) + vec3<f32>(grain * 0.014),
        is_soft,
    );
    let sumi_ground = select(
        vec3<f32>(0.086, 0.098, 0.133) + vec3<f32>(grain * 0.010),
        vec3<f32>(0.090, 0.102, 0.138) + vec3<f32>(grain * 0.008),
        is_soft,
    );
    let ground_srgb = select(washi_ground, sumi_ground, is_dark);

    let cell_h = max(params.cell_height * params.scale, 6.0);
    let cell_w = cell_h * 0.54;
    let cell_size = vec2<f32>(cell_w, cell_h);
    let cell_idx = floor(pos / cell_size);
    let local_uv = fract(pos / cell_size);

    let center_uv = clamp(((cell_idx + vec2<f32>(0.5, 0.5)) * cell_size) / res, vec2<f32>(0.0), vec2<f32>(1.0));
    let du = (cell_w * 0.26) / res.x;
    let dv = (cell_h * 0.26) / res.y;
    let s0 = textureSampleLevel(field_tex, linear_sampler, center_uv, 0.0);
    var density = s0.r;
    var contour = s0.g;
    if (center_uv.y + dv >= 0.23) {
        let s1 = textureSampleLevel(field_tex, linear_sampler, clamp(center_uv + vec2<f32>( du,  dv), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
        let s2 = textureSampleLevel(field_tex, linear_sampler, clamp(center_uv + vec2<f32>(-du,  dv), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
        let s3 = textureSampleLevel(field_tex, linear_sampler, clamp(center_uv + vec2<f32>( du, -dv), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
        let s4 = textureSampleLevel(field_tex, linear_sampler, clamp(center_uv + vec2<f32>(-du, -dv), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
        density = (s0.r * 2.0 + s1.r + s2.r + s3.r + s4.r) / 6.0;
        contour = max(s0.g, max(max(s1.g, s2.g), max(s3.g, s4.g)));
    }
    let angle = s0.b;
    let semantic_row = i32(clamp(floor(s0.a * 6.0), 0.0, 5.0));

    var code = 32u;
    var ink_weight = 0.0;

    if (params.mapper < 0.5) {
        let is_contour = params.edge_strokes > 0.5 && contour > 0.45;
        if (is_contour) {
            code = directional_stroke_ascii(angle);
            ink_weight = clamp(0.60 + 0.40 * contour, 0.0, 1.0);
        } else if (density < 0.09) {
            code = 32u;
            ink_weight = 0.0;
        } else {
            code = word_bank_ascii(semantic_row, cell_idx, density);
            ink_weight = clamp(pow(density, 0.65) * 0.96 + 0.12, 0.0, 1.0);
        }
    } else if (params.mapper < 1.5) {
        let is_contour = params.edge_strokes > 0.5 && contour > 0.44;
        if (is_contour) {
            code = directional_stroke_ascii(angle);
            ink_weight = clamp(0.55 + 0.45 * contour, 0.0, 1.0);
        } else {
            code = woodblock_ramp_ascii(density);
            ink_weight = clamp(0.28 + 0.72 * density, 0.0, 1.0);
        }
    } else {
        let is_contour = params.edge_strokes > 0.5 && contour > 0.36;
        if (is_contour) {
            code = directional_stroke_ascii(angle);
            ink_weight = clamp(0.55 + 0.45 * contour, 0.0, 1.0);
        } else {
            code = engraving_ascii(density, angle);
            ink_weight = clamp(0.22 + 0.68 * density, 0.0, 1.0);
        }
    }

    if (code <= 32u || ink_weight <= 0.0) {
        return vec4<f32>(srgb_to_linear(ground_srgb), 1.0);
    }

    let var_bold = select(
        0.0,
        mix(-0.025, 0.115, clamp(max(density, contour * 0.85), 0.0, 1.0)),
        params.variable_weight > 0.5,
    );
    let optical_bias = params.weight_bias + var_bold;
    let cov = sample_msdf_ascii(code, local_uv, cell_h, optical_bias);
    if (cov <= 0.0) {
        return vec4<f32>(srgb_to_linear(ground_srgb), 1.0);
    }

    let washi_ink = select(
        vec3<f32>(0.135, 0.130, 0.122),
        vec3<f32>(0.340, 0.328, 0.308),
        is_soft,
    );
    let sumi_ink = select(
        vec3<f32>(0.480, 0.540, 0.660),
        vec3<f32>(0.350, 0.400, 0.500),
        is_soft,
    );
    let ink_srgb = select(washi_ink, sumi_ink, is_dark);
    let focus_contrast = select(
        select(0.92, 0.68, is_soft),
        select(0.86, 0.64, is_soft),
        is_dark,
    );
    let eff_contrast = clamp(focus_contrast * params.contrast, 0.10, 1.0);
    let blended_srgb = mix(ground_srgb, ink_srgb, cov * ink_weight * eff_contrast);
    return vec4<f32>(srgb_to_linear(blended_srgb), 1.0);
}
";

/// The semantic vocabulary of the ocean swell layers, one line a row of the word bank, from the sky to the deep.
pub const WORD_BANK_ROWS: &str = concat!(
    "   mist    air    horizon    still    void    hush    drift    sky    breath    vapor    open    calm   \n",
    " foam  spray  crest  spume  break  curl  froth  whitecap  splash  lip  feather  mist  foam  crest  spray \n",
    " ripple  current  flow  stream  glide  drift  surface  shimmer  channel  race  run  thread  water  flow  \n",
    " swell  wave  surge  roll  sweep  undulate  curve  tide  crest  heave  billow  rib  grain  woodblock  wave\n",
    " eddy  whirl  vortex  spiral  coil  turn  twist  swirl  wake  curl  gyre  spin  eddy  spiral  whirl  coil\n",
    " DEEP  TROUGH  UNDERTOW  HOLLOW  SHADOW  ABYSS  DARK  SWELL  WEIGHT  DEPTH  SURGE  UNDER  TROUGH  SHADOW ",
);

/// Builds the `128` × `6` `R8` semantic vocabulary texture for the ocean swell layers: each row of [`WORD_BANK_ROWS`]
/// repeated across the texture's width.
#[must_use]
pub fn word_bank_pixels() -> Vec<u8> {
    let mut pixels = vec![b' '; (WORD_BANK_WIDTH * WORD_BANK_HEIGHT) as usize];
    for (row_index, text) in WORD_BANK_ROWS.lines().enumerate() {
        let bytes = text.as_bytes();
        for column in 0..WORD_BANK_WIDTH as usize {
            pixels[row_index * WORD_BANK_WIDTH as usize + column] = bytes[column % bytes.len()];
        }
    }

    pixels
}
