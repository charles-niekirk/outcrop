// Boxes from the vertex index alone: six faces of two triangles, one instance per box.
// `frame.wgsl` is put in front of this file.

struct Box {
    min: vec3<i32>,
    size: vec3<f32>,
    colour: vec3<f32>,
}

@group(1) @binding(0) var<storage, read> boxes: array<Box>;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) relative: vec3<f32>,
    @location(1) @interpolate(flat) colour: vec3<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Varyings {
    // Faces are numbered like `Direction`: down, up, north, south, west, east.
    let face = index / 6u;
    let positive = (face & 1u) == 1u;
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    // Mirror one of each pair of opposite faces, so that both wind counter-clockwise.
    var uv = uvs[index % 6u];
    if !positive {
        uv = uv.yx;
    }
    let side = f32(face & 1u);
    var corner: vec3<f32>;
    var shade: f32;
    switch face / 2u {
        case 0u: {
            corner = vec3<f32>(uv.y, side, uv.x);
            shade = select(0.4, 1.0, positive);
        }
        case 1u: {
            corner = vec3<f32>(uv.x, uv.y, side);
            shade = 0.8;
        }
        default: {
            corner = vec3<f32>(side, uv.x, uv.y);
            shade = 0.6;
        }
    }
    let shape = boxes[instance];
    var out: Varyings;
    out.relative = camera_relative(shape.min, corner * shape.size);
    out.position = frame.view_projection * vec4<f32>(out.relative, 1.0);
    out.colour = shape.colour * shade;
    return out;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    return vec4<f32>(apply_fog(in.colour, in.relative), 1.0);
}
