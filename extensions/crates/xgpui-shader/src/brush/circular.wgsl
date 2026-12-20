fn shade(input: ShaderInput, p: Parameters) -> vec4<f32> {
    let half_size = input.size * 0.5;
    let local = input.position - half_size;
    let radius = select(select(p.radii.z, p.radii.w, local.x < 0.), select(p.radii.y, p.radii.x, local.x < 0.), local.y < 0.);
    let corner = abs(local) - half_size;
    let rounded = corner + vec2(radius);
    let outer = length(max(rounded, vec2(0.))) + min(max(rounded.x, rounded.y), 0.) - radius;
    let aa = 0.5 / input.scale_factor;
    var coverage = clamp(0.5-outer*input.scale_factor, 0., 1.);
    if (p.options.y == 1.) {
        if (all(p.widths == vec4(0.))) { return vec4(0.); }
        let border = vec2(select(p.widths.y, p.widths.w, local.x < 0.), select(p.widths.z, p.widths.x, local.y < 0.));
        let reduced = select(border, vec2(-aa), border == vec2(0.));
        let inner_corner = corner + reduced;
        var inner = 0.;
        // Same solid-border geometry as GPUI's native quad, including its
        // nearest-ellipse approximation for unequal adjacent widths.
        if (rounded.x <= 0. || rounded.y <= 0.) {
            inner = -max(inner_corner.x, inner_corner.y);
        } else if (inner_corner.x > 0. || inner_corner.y > 0.) {
            inner = -1. / input.scale_factor;
        } else if (reduced.x == reduced.y) {
            inner = -(outer + reduced.x);
        } else {
            let ellipse = max(vec2(0.000001), vec2(radius)-reduced);
            inner = (length(rounded/ellipse)-1.) * (ellipse.x+ellipse.y) * -0.5;
        }
        // Native quads scale the border alpha by inner-edge coverage once and
        // composite it over the background (GPUI 1.30.2). Match that coverage.
        let inner_coverage = clamp(0.5-inner*input.scale_factor, 0., 1.);
        coverage *= inner_coverage;
    }
    let color = brush_color(input, p);
    return vec4(color.rgb, color.a * coverage);
}
