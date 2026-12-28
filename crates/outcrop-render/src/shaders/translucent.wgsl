// What an eye in a fluid sees where nothing was drawn: the fluid, up to its surface. `frame.wgsl`
// is put in front of this file.

struct Varyings {
    @builtin(position) position: vec4<f32>,
    // A direction from the eye.
    @location(0) direction: vec3<f32>,
}

@vertex
fn vs_veil(@builtin(vertex_index) index: u32) -> Varyings {
    // One triangle that covers the picture.
    let corner = vec2<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0);
    // The rows of the matrix are right, up and forward, the first two scaled.
    let rows = transpose(frame.view_projection);
    let right = rows[0].xyz;
    let up = rows[1].xyz;
    var out: Varyings;
    out.position = vec4<f32>(corner, 0.0, 1.0);
    out.direction = rows[3].xyz
        + right * (corner.x / dot(right, right))
        + up * (corner.y / dot(up, up));
    return out;
}

@fragment
fn fs_veil(in: Varyings) -> @location(0) vec4<f32> {
    return vec4<f32>(frame.fluid_colour, fluid_fog(in.direction * 1.0e5));
}
