// A triangle built from the vertex index alone, over a vertical gradient. Phase 0 only.

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec3<f32>,
}

@vertex
fn vs_background(@builtin(vertex_index) index: u32) -> Varyings {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Varyings;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.colour = mix(vec3<f32>(0.55, 0.70, 0.85), vec3<f32>(0.10, 0.25, 0.60), uv.y);
    return out;
}

@vertex
fn vs_triangle(@builtin(vertex_index) index: u32) -> Varyings {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 0.6),
        vec2<f32>(-0.6, -0.5),
        vec2<f32>(0.6, -0.5),
    );
    var out: Varyings;
    out.position = vec4<f32>(corners[index], 0.0, 1.0);
    out.colour = vec3<f32>(0.18, 0.10, 0.05) * (1.0 + f32(index));
    return out;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    return vec4<f32>(in.colour, 1.0);
}
