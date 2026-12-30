struct Parameters { shape: vec4<f32>, metrics: vec4<f32>, track: vec4<f32>, first: vec4<f32>, second: vec4<f32>, radii: vec4<f32> }
fn distance_to_box(p: vec2<f32>, half_size: vec2<f32>, radius: f32) -> f32 {
    let r = clamp(radius, 0., min(half_size.x, half_size.y));
    let q = abs(p) - half_size + vec2(r);
    return min(max(q.x,q.y),0.) + length(max(q,vec2(0.))) - r;
}
// Clockwise fraction of the stroke centerline, starting at right center.
// Fold into the bottom-right quadrant. Each quadrant consists of a vertical
// run, a quarter circle and a horizontal run. Project the glow onto the
// same contour so the trail has a fixed length through the tangencies.
fn perimeter_phase(local: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>, width: f32) -> f32 {
    let inset = min(0.5 * width, min(half_size.x, half_size.y));
    let extent = half_size - vec2(inset);
    let r = clamp(radii - vec4(inset), vec4(0.), vec4(min(extent.x, extent.y)));
    // Quadrant lengths in TL, TR, BR, BL order.
    let lengths = vec4(extent.x + extent.y) + (1.57079632679 - 2.) * r;
    let total = max(dot(lengths, vec4(1.)), 0.000001);
    let radius = corner_radius(local, r);
    let straight = extent - vec2(radius);
    let pos = abs(local);
    let q = pos - straight;
    var along = min(pos.y, straight.y);
    if (q.x > 0. && q.y > 0.) {
        along = straight.y + radius * atan2(q.y, q.x);
    } else if (q.y > q.x) {
        along = corner_radius(local, lengths) - min(pos.x, straight.x);
    }
    let bottom = lengths.z + lengths.w;
    if (local.y < 0.) {
        return select(total - along, bottom + along, local.x < 0.) / total;
    }
    return select(along, bottom - along, local.x < 0.) / total;
}

fn premultiply(c: vec4<f32>) -> vec4<f32> { return vec4(c.rgb * c.a,c.a); }
fn shade(input: ShaderInput, p: Parameters) -> vec4<f32> {
    if (p.metrics.y <= 0.) { return vec4(0.); }
    let half_size = p.shape.xy * 0.5;
    let local = input.uv * input.size - vec2(3. * p.shape.w) - half_size;
    let radius = corner_radius(local, p.radii);
    var d = distance_to_box(local,half_size,radius);
    if (p.shape.z > 0.) { d = corner_distance(local, half_size, p.metrics.x, p.shape.z).x; }
    let aa = 0.5 / input.scale_factor;
    let coverage = (1.-smoothstep(-aa,aa,d)) * smoothstep(-p.metrics.y-aa,-p.metrics.y+aa,d);
    let phase = fract(perimeter_phase(local, half_size, p.radii, p.metrics.y) - p.metrics.z);
    // Wrap both Gaussian lobes across the start of the perimeter.
    let da = min(phase,1.-phase);
    let opposite = fract(phase+0.5);
    let db = min(opposite,1.-opposite);
    let sigma = max(p.metrics.w * 0.25,0.001);
    let a = exp(-0.5 * da * da / (sigma*sigma));
    let b = exp(-0.5 * db * db / (sigma*sigma));
    let radial = (d + p.metrics.y * 0.5) / max(p.shape.w,aa);
    let halo = exp(-0.5 * radial * radial);
    let soft_coverage = select(coverage,halo,p.shape.w > 0.);
    let base = premultiply(p.track) * coverage;
    let highlights = premultiply(p.first) * a + premultiply(p.second) * b;
    let color = base * (1.-max(a,b)) + highlights * soft_coverage;
    return vec4(color.rgb / max(color.a,0.000001),clamp(color.a,0.,1.));
}
