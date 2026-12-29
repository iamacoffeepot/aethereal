// The word `Census` writes for a pixel: whose the nearest surface there is, in the high 16 bits, which of its materials,
// in the next 8, whether it can glow, in the next, and in the last 7 how much ink an edge of it takes (ICDR-0001).
// 0 is where nothing is drawn.

const GLOWS: u32 = 0x80u;
const INK: u32 = 0x7fu;

public fn whose(entity: u32, material: u32, glows: bool, line: f32) -> u32 {
    let ink = u32(round(clamp(line, 0.0, 1.0) * f32(INK)));
    return (entity << 16u) | ((1u + material % 255u) << 8u) | select(0u, GLOWS, glows) | ink;
}

public fn line_of(word: u32) -> f32 {
    return f32(word & INK) / f32(INK);
}

// Whether what is there is the hand's own paint, and all of it: thinned paint shows the sheet, which gives off nothing.
public fn is_glowing(word: u32) -> bool {
    return (word & GLOWS) != 0u;
}
