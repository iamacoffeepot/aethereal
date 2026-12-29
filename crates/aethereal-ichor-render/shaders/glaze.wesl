// Laying the veils over what is behind them.

// What is seen of `behind` through veils that sum to `veils`, whose alpha was cleared to 1.
public fn glazed(behind: vec3<f32>, veils: vec4<f32>) -> vec3<f32> {
    let depth = max(veils.a - 1.0, 0.0);
    let through = exp(-depth);
    let share = select(1.0, (1.0 - through) / max(depth, 0.000001), depth > 0.0001);
    return veils.rgb * share + behind * through;
}
