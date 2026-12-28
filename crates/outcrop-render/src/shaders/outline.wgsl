// The edges of one box as twelve thin bars, and a cross in the middle of the picture.
// `frame.wgsl` is put in front of this file.

struct Outline {
    // The block that the box is counted from.
    block: vec3<i32>,
    // Pixels per pixel of the cross.
    scale: f32,
    min: vec3<f32>,
    size: vec3<f32>,
    // Of the target, in pixels.
    target_size: vec2<f32>,
}

@group(1) @binding(0) var<uniform> outline: Outline;

// Half the width of a bar one block away. It grows with the distance, so that all look alike.
const HALF_WIDTH: f32 = 0.0018;

@vertex
fn vs_bar(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) instance: u32,
) -> @builtin(position) vec4<f32> {
    // A cube, made as in `boxes.wgsl`.
    let face = index / 6u;
    let positive = (face & 1u) == 1u;
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    var uv = uvs[index % 6u];
    if !positive {
        uv = uv.yx;
    }
    let side = f32(face & 1u);
    var corner: vec3<f32>;
    switch face / 2u {
        case 0u: { corner = vec3<f32>(uv.y, side, uv.x); }
        case 1u: { corner = vec3<f32>(uv.x, uv.y, side); }
        default: { corner = vec3<f32>(side, uv.x, uv.y); }
    }
    // Four bars along each axis, one for each pair of sides on the other two.
    let a = f32(instance & 1u);
    let b = f32((instance >> 1u) & 1u);
    var end: vec3<f32>;
    switch instance / 4u {
        case 0u: { end = vec3<f32>(corner.x, a, b); }
        case 1u: { end = vec3<f32>(a, corner.y, b); }
        default: { end = vec3<f32>(a, b, corner.z); }
    }
    let middle = camera_relative(outline.block, outline.min + end * outline.size);
    let half = HALF_WIDTH * length(middle);
    return frame.view_projection * vec4<f32>(middle + (corner * 2.0 - 1.0) * half, 1.0);
}

@fragment
fn fs_bar() -> @location(0) vec4<f32> {
    return vec4<f32>(0.01, 0.01, 0.012, 0.85);
}

struct Cross {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) colour: vec4<f32>,
}

@vertex
fn vs_cross(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Cross {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    // Two dark bars, and two bright ones on them, so that it shows on anything.
    let bright = instance >= 2u;
    var half = select(vec2<f32>(8.0, 2.0), vec2<f32>(7.0, 1.0), bright);
    if (instance & 1u) == 1u {
        half = half.yx;
    }
    var out: Cross;
    let place = corners[index] * half * outline.scale * 2.0 / outline.target_size;
    // Nearer than everything.
    out.position = vec4<f32>(place, 1.0, 1.0);
    out.colour = select(vec4<f32>(0.0, 0.0, 0.0, 0.5), vec4<f32>(0.9, 0.9, 0.9, 1.0), bright);
    return out;
}

@fragment
fn fs_cross(in: Cross) -> @location(0) vec4<f32> {
    return in.colour;
}
