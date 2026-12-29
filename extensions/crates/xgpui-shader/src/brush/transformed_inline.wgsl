fn freeform_color(uv: vec2<f32>, p: Parameters) -> vec4<f32> {
    let a = shaped_distance(uv - p.stops.xy, p.gradient.z);
    let b = shaped_distance(uv - p.stops.zw, p.gradient.w);
    if (a == 0.) { return straight(associated(p.first)); }
    if (b == 0.) { return straight(associated(p.second)); }
    var nearest = min(a, b);
    var wc = 0.;
    if (p.options.x != -2.) {
        let c = shaped_distance(uv - p.gradient.xy, -p.options.x - 6.);
        if (c == 0.) { return straight(associated(p.third)); }
        nearest = min(nearest, c);
        wc = nearest / c;
    }
    let wa = nearest / a;
    let wb = nearest / b;
    return straight((associated(p.first)*wa + associated(p.second)*wb + associated(p.third)*wc)/(wa+wb+wc));
}
