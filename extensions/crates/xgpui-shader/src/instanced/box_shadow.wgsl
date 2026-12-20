struct Parameters {
    receiver: vec4<f32>, radii: vec4<f32>, offset: vec4<f32>,
    metrics: vec4<f32>, color: vec4<f32>,
}

// Normal CDF along the contour normal. Exact for a straight edge, an
// approximation around bends. Fade the opposite edge on narrow receivers.
fn gaussian_cdf(x: f32) -> f32 {
    let t = x * 0.79788456;
    let t2 = t*t;
    let y = t + (0.24295 + (0.03395 + 0.0104*t2)*t2)*t*t2;
    return 0.5 + 0.5 * y * inverseSqrt(1. + y*y);
}

fn shade(input: ShaderInput, p: Parameters) -> vec4<f32> {
    let half_size = p.receiver.zw * 0.5;
    let local = input.position - p.receiver.xy - half_size;
    let inset = p.metrics.y > 0.;
    let spread = select(p.offset.z, -p.offset.z, inset);
    let half_shadow = half_size + vec2(spread);
    let shifted = local - p.offset.xy;
    var alpha = 0.;
    if (all(half_shadow > vec2(0.))) {
        let radius = corner_radius(shifted, p.radii) + select(0., spread, inset);
        let d = corner_distance(shifted, half_shadow, radius, p.metrics.x).x;
        let sigma = p.offset.w;
        if (sigma > 0.) {
            let width = 2. * min(half_shadow.x, half_shadow.y);
            alpha = gaussian_cdf(clamp(-d / sigma, -4., 4.))
                - gaussian_cdf(clamp((-width - d) / sigma, -4., 4.));
        } else {
            alpha = clamp(0.5 - d * input.scale_factor, 0., 1.);
        }
    }
    if (inset) {
        let edge = corner_distance(local, half_size, corner_radius(local, p.radii), p.metrics.x);
        alpha = (1. - alpha) * clamp(0.5 - edge.x * input.scale_factor, 0., 1.);
    }
    return vec4(p.color.rgb, p.color.a * alpha);
}
