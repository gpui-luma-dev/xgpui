// The metric has eigenvalues 1/stretch and stretch. Its determinant is one,
// so the two traceless coefficients determine the remaining diagonal term.
fn shaped_distance(d: vec2<f32>, code: f32) -> f32 {
    let hi = floor(code / 4096.);
    let v = (vec2(code - hi * 4096., hi) - vec2(2048.)) / 450.;
    let mean = sqrt(1. + dot(v, v));
    return mean * dot(d, d) + dot(v, vec2(d.x*d.x - d.y*d.y, 2.*d.x*d.y));
}
