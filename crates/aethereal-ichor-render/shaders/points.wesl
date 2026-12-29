// A place, by the space it is in. Brushwork takes a `RestPoint` and light a `WorldPoint`, and neither turns into the
// other, so paint that would swim as its surface moves does not link (ICDR-0001).

// A place on the form as it was baked, which moves with the surface.
public struct RestPoint {
    at: vec3<f32>,
}

// A place in the world, in metres.
public struct WorldPoint {
    at: vec3<f32>,
}
