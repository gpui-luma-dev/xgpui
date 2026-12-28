// SDR, opaque Paint Lab palette. Use the same normalized receiver axes as Brush.
struct Point {
    center_axis: vec4f,
    color_stretch: vec4f,
}
struct Field {
    size: vec2f,
    count: u32,
    exponential: u32,
    points: array<Point, 16>,
}
@group(0) @binding(0) var<uniform> field: Field;

@vertex fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let triangle = array(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.));
    return vec4f(triangle[index], 0., 1.);
}

@fragment fn fragment(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let uv = pixel.xy / field.size;
    var sum = vec4f(0.);
    for (var i = 0u; i < field.count; i++) {
        let point = field.points[i];
        let delta = uv - point.center_axis.xy;
        let axis = point.center_axis.zw;
        let x = dot(delta, axis);
        let y = dot(delta, vec2f(-axis.y, axis.x));
        let s = point.color_stretch.w;
        let d2 = x*x/s + y*y*s;
        // Normalized RGB with radius and softness 1, no background weight.
        var weight = exp(-5. * d2);
        if field.exponential == 0u {
            if d2 == 0. { return vec4f(point.color_stretch.rgb, 1.); }
            weight = 1. / d2;
        }
        sum += vec4f(point.color_stretch.rgb, 1.) * weight;
    }
    return vec4f(sum.rgb / max(sum.a, 1e-30), 1.);
}
