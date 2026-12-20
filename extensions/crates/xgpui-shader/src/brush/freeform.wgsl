fn freeform_color(uv: vec2<f32>, p: Parameters) -> vec4<f32> {
    if (p.options.x == -1.) { return straight(associated(p.first)); }
    let a = uv-p.stops.xy;
    let b = uv-p.stops.zw;
    let c = uv-p.gradient.xy;
    let distances = vec3(dot(a,a),dot(b,b),dot(c,c));
    if (distances.x == 0.) { return straight(associated(p.first)); }
    if (distances.y == 0.) { return straight(associated(p.second)); }
    if (p.options.x == -3. && distances.z == 0.) { return straight(associated(p.third)); }
    var nearest = min(distances.x,distances.y);
    if (p.options.x == -3.) { nearest = min(nearest,distances.z); }
    // Relative weights avoid overflowing 1/distance at a control point.
    let wa = nearest/distances.x;
    let wb = nearest/distances.y;
    var wc = 0.;
    if (p.options.x == -3.) { wc = nearest/distances.z; }
    return straight((associated(p.first)*wa + associated(p.second)*wb + associated(p.third)*wc)/(wa+wb+wc));
}
