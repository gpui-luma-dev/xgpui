fn mesh_color(input: ShaderInput, p: Parameters) -> vec4<f32> {
    let t = clamp(input.uv,vec2(0.),vec2(1.));
    // Hermite endpoint weights (the color derivatives are zero), shared with
    // the existing mesh evaluator. A regular position patch maps u,v to x,y.
    let h = t*t*(3.-2.*t);
    let top = mix(associated(p.first),associated(p.second),h.x);
    let bottom = mix(associated(p.third),associated(p.stops),h.x);
    return straight(mix(top,bottom,h.y));
}
