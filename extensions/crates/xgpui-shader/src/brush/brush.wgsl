struct Parameters {
    first: vec4<f32>, second: vec4<f32>, third: vec4<f32>,
    stops: vec4<f32>, gradient: vec4<f32>, radii: vec4<f32>,
    widths: vec4<f32>, options: vec4<f32>,
}
fn associated(c: vec4<f32>) -> vec4<f32> { return vec4(c.rgb * c.a, c.a); }
fn interpolate(a: vec4<f32>, b: vec4<f32>, start: f32, end: f32, t: f32) -> vec4<f32> {
    let fraction = clamp((t-start) / (end-start), 0., 1.);
    return mix(associated(a), associated(b), fraction);
}
fn straight(color: vec4<f32>) -> vec4<f32> {
    if (color.a <= 0.) { return vec4(0.); }
    return vec4(color.rgb / color.a, color.a);
}
fn base_color(input: ShaderInput, p: Parameters) -> vec4<f32> {
    if (p.options.x == -4.) { return mesh_color(input,p); }
    if (p.options.x < 0.) { return freeform_color(input.uv,p); }
    if (p.stops.w == 0.) { return p.first; }
    var t = 0.;
    if (p.stops.w == 1.) {
        let direction = p.gradient.xy;
        let extent = dot(abs(direction), input.size);
        t = 0.5 + dot(input.position-input.size*0.5, direction) / max(extent, 0.000001);
    } else {
        t = length((input.uv-p.gradient.xy) / p.gradient.zw);
    }
    var color = associated(p.first);
    if (t >= p.stops.x) {
        color = associated(p.second);
        if (t < p.stops.y) { color = interpolate(p.first, p.second, p.stops.x, p.stops.y, t); }
        if (p.options.x == 3. && t >= p.stops.y) {
            color = associated(p.third);
            if (t < p.stops.z) { color = interpolate(p.second, p.third, p.stops.y, p.stops.z, t); }
        }
    }
    // A transparent result has canonical zero RGB; no arbitrary alpha cutoff.
    if (color.a <= 0.) { return vec4(0.); }
    return vec4(color.rgb / color.a, color.a);
}
