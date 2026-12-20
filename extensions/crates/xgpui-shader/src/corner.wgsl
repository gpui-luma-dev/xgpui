// G² corner from xgpui_curve::shape::Squircle. The result is signed
// distance (negative inside) and the absolute components of the unit normal.
// In the transition region this is the distance to the local tangent plane.
fn corner_distance(local: vec2<f32>, half_size: vec2<f32>, radius: f32, smoothing: f32) -> vec3<f32> {
    let budget = min(half_size.x, half_size.y);
    let r = clamp(radius, 0., budget);
    let q = half_size - abs(local);
    let u = max(q.x, q.y);
    let v = min(q.x, q.y);
    let reach = min((1. + smoothing) * r, budget);
    if (r == 0. || u >= reach || v >= r) {
        return vec3(-v, select(vec2(1.,0.), vec2(0.,1.), q.x > q.y));
    }

    // Fold the two transitions about the diagonal. Lines parallel to
    // (1,1) intersect the contour once, even at the edge and arc joints.
    let beta = 0.7853981634 * max(0., reach / r - 1.);
    let cs = cos(beta);
    let sn = sin(beta);
    let arc = r * (cs - sn);
    let delta = u - v;
    if (delta <= arc || beta < 0.0001) {
        let radial = vec2(r) - q;
        let len = length(radial);
        // The exact center exits above. Keep a unit normal even for
        // sub-micropixel distances so a thick border retains its width.
        if (len < 0.000001) { return vec3(len - r, vec2(0.70710678)); }
        return vec3(len - r, radial / len);
    }

    let k = tan(0.5 * beta);
    let c = r * k * cs;
    let d = r * k * sn;
    let free = max(0., reach - arc - c - d);
    let b = min(1.5 * r * k * k / sn, free);
    let a = free - b;
    // Solve for t on the cubic whose control point increments are
    // (-a,0), (-b,0), (-c,d). Projecting onto u-v gives a monotone cubic.
    let coeff = vec3(3.*a, 3.*(b-a), a-2.*b+c+d);
    let target_delta = reach - delta;
    var t = clamp(target_delta / (reach - arc), 0., 1.);
    for (var i = 0; i < 4; i++) {
        let value = t * (coeff.x + t * (coeff.y + t * coeff.z));
        let deriv = coeff.x + t * (2.*coeff.y + 3.*t*coeff.z);
        t = clamp(t - (value-target_delta) / max(deriv, 0.000001), 0., 1.);
    }
    // Refine along the tangent for samples away from the outline (thick
    // inner borders and blur). The diagonal intersection alone biases
    // widths near the point where the curve leaves a straight edge.
    var n = vec2(0.,1.);
    var distance = 0.;
    for (var step = 0; step < 3; step++) {
        let h = 1. - t;
        let slope = vec2(d*t*t, a*h*h + 2.*b*h*t + c*t*t);
        let tangent = 3. * vec2(-slope.y, slope.x);
        let y = d*t*t*t;
        let x = reach - t*(coeff.x + t*(coeff.y + t*coeff.z)) + y;
        let residual = vec2(x-u, y-v);
        n = normalize(slope);
        distance = dot(residual, n);
        t = clamp(t - dot(residual, tangent) / max(dot(tangent,tangent),0.000001), 0., 1.);
    }
    return vec3(distance, select(n.yx, n, q.x > q.y));
}

fn corner_radius(local: vec2<f32>, radii: vec4<f32>) -> f32 {
    return select(select(radii.z, radii.w, local.x < 0.),
                  select(radii.y, radii.x, local.x < 0.), local.y < 0.);
}
