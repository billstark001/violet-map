// A clear afternoon with pale winter grass, cool shade and a little aerial
// perspective. Use with --sun. Inputs and output are display-space RGB.
fn shade(s: Surface) -> vec3f {
    // Keep tinted glass and water in the native transmission pass. Applying
    // haze to every pane would count the same atmospheric path repeatedly.
    if (s.translucent || s.sun.y <= 0.0) { return s.daylight; }
    let n = s.normal;
    let up = max(n.y, 0.0);
    let cosine = max(dot(n, s.sun), 0.0);
    let direct = cosine * s.visibility;
    let sky = s.light.x;
    let block = s.light.y;

    // Remove the standard Minecraft axis factors, retaining AO. Identify
    // biome-tinted greens before applying the texture, not by world position.
    let axis = dot(n*n, vec3f(0.60, select(0.50, 1.0, n.y > 0.0), 0.80));
    let tint = min(s.tint / axis, vec3f(1.0));
    let green = smoothstep(0.09, 0.20, (tint.g - tint.r) / max(tint.g, 0.001));
    let leaves = select(0.0, green, s.cutout);
    let straw = (green - leaves) * up;
    let canopy = tint * (0.68 + 0.28 / max(0.10, tint.g));
    var albedo = mix(tint, canopy, leaves) * s.texel.rgb;
    albedo = mix(albedo, albedo.g * vec3f(0.975, 1.0, 0.58), straw);
    let gray = dot(albedo, vec3f(0.213, 0.715, 0.072));
    albedo = mix(albedo, vec3f(gray), 0.20);

    // Diffuse sky + ground bounce, warm direct beam, lit windows and lanterns.
    let hemi = mix(vec3f(0.227, 0.247, 0.332), vec3f(0.036, 0.065, 0.17), up);
    let fill = hemi * mix(0.22, 1.0, sky) + vec3f(0.47, 0.36, 0.24) * block * block;
    let irradiance = fill + vec3f(1.28, 1.12, 0.90) * direct;
    let exposure = 1.11 + 0.42 * straw * direct + 0.35 * leaves;
    let color = albedo * sqrt(irradiance) * exposure;
    let shoulder = max(color - 0.80, vec3f(0.0));
    let compressed = min(color, vec3f(0.80)) + 0.20 * shoulder / (0.20 + shoulder);
    let haze = 1.0 - exp(-0.00078 * max(s.depth, 0.0));
    return mix(compressed + vec3f(0.012, 0.018, 0.045), vec3f(0.70, 0.79, 0.94), haze);
}
