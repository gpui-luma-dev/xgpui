fn shade(input: ShaderInput, p: Parameters) -> vec4<f32> {
    let half_size = input.size * 0.5;
    let local = input.position - half_size;
    let radius = corner_radius(local, p.radii);
    let edge = corner_distance(local, half_size, radius, abs(p.options.y));
    var coverage = clamp(0.5 - edge.x * input.scale_factor, 0., 1.);
    if (p.options.y > 0.) {
        let widths = vec2(select(p.widths.y, p.widths.w, local.x < 0.),
                          select(p.widths.z, p.widths.x, local.y < 0.));
        // A constant normal offset for equal widths. Blend unequal edges
        // by the squared components of the outward unit normal.
        let width = dot(widths, edge.yz * edge.yz);
        coverage -= clamp(0.5 - (edge.x + width) * input.scale_factor, 0., 1.);
    }
    let color = brush_color(input, p);
    return vec4(color.rgb, color.a * coverage);
}
