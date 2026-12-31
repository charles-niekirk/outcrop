// The interface: rectangles with a part of a texture on each. `frame.wgsl` is put in front of this
// file.

struct View {
    // Of the target, in pixels.
    target_size: vec2<f32>,
    // Pixels per virtual pixel.
    scale: f32,
}

@group(1) @binding(0) var<uniform> view: View;
@group(1) @binding(1) var interface_sheet: texture_2d<f32>;
@group(1) @binding(2) var icon_sheet: texture_2d<f32>;

// `Quad` in `outcrop_ui`. Corners and sizes are in one: x and y, then width and height.
struct Quad {
    @location(0) place: vec4<i32>,
    @location(1) source: vec4<u32>,
    // Two corners.
    @location(2) clip: vec4<i32>,
    // sRGB.
    @location(3) colour: vec4<f32>,
    @location(4) sheet: u32,
}

struct Corner {
    @builtin(position) position: vec4<f32>,
    // In pixels of the texture.
    @location(0) texel: vec2<f32>,
    // Linear.
    @location(1) @interpolate(flat) colour: vec4<f32>,
    @location(2) @interpolate(flat) sheet: u32,
    // The first and the last pixel of the part.
    @location(3) @interpolate(flat) bounds: vec4<i32>,
}

fn linear(colour: vec3<f32>) -> vec3<f32> {
    let low = colour / 12.92;
    let high = pow((colour + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, colour <= vec3<f32>(0.04045));
}

@vertex
fn vs_quad(@builtin(vertex_index) index: u32, quad: Quad) -> Corner {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(1.0, 0.0),
    );
    let min = vec2<f32>(quad.place.xy);
    let size = vec2<f32>(quad.place.zw);
    let clip = vec4<f32>(quad.clip);
    // Cutting here instead of with a scissor keeps everything in one draw call.
    let place = clamp(min + corners[index] * size, clip.xy, clip.zw);
    let share = (place - min) / max(size, vec2<f32>(1.0));

    var out: Corner;
    let at = place * view.scale * 2.0 / view.target_size;
    out.position = vec4<f32>(at.x - 1.0, 1.0 - at.y, 0.0, 1.0);
    out.texel = vec2<f32>(quad.source.xy) + share * vec2<f32>(quad.source.zw);
    out.colour = vec4<f32>(linear(quad.colour.rgb), quad.colour.a);
    out.sheet = quad.sheet;
    let first = vec2<i32>(quad.source.xy);
    out.bounds = vec4<i32>(first, first + max(vec2<i32>(quad.source.zw), vec2<i32>(1)) - 1);
    return out;
}

@fragment
fn fs_quad(in: Corner) -> @location(0) vec4<f32> {
    // Rounding must not reach into the picture next to this one.
    let texel = clamp(vec2<i32>(floor(in.texel)), in.bounds.xy, in.bounds.zw);
    var colour: vec4<f32>;
    if in.sheet == 1u {
        colour = textureLoad(icon_sheet, texel, 0);
        // Of a pixel that an icon covers in part, the sheet has only that part of the colour.
        colour = vec4<f32>(colour.rgb / max(colour.a, 1.0 / 255.0), colour.a);
    } else {
        colour = textureLoad(interface_sheet, texel, 0);
    }
    return colour * in.colour;
}
