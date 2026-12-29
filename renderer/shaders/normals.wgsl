// Standalone example. Top faces are light green, +X is pink and +Z is blue.
fn shade(s: Surface) -> vec3f {
    return 0.5 + 0.5 * s.normal;
}
