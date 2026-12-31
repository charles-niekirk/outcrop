// Items, in the world and as icons. Comes after `terrain.wgsl` and `model.wgsl`, whose textures and
// light it shares. `quads` has the quads of `model.wgsl`, of all items one after the other, each in
// a space from 0 to 1. `origins` has two vectors for each instance, see `Placed` in
// `item/mod.rs`. A quad marked as a fluid is one that is blended here.

struct ItemVaryings {
    @builtin(position) position: vec4<f32>,
    @location(0) relative: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) light: vec3<f32>,
    @location(3) @interpolate(flat) surface: vec2<u32>,
    @location(4) @interpolate(flat) bounds: vec4<f32>,
    @location(5) @interpolate(flat) flags: u32,
}

const ITEM_TRIANGLES = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);

struct ItemCorner {
    // Counted from the middle of the item.
    point: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    bounds: vec4<f32>,
    flags: u32,
}

fn item_corner(index: u32) -> ItemCorner {
    let quad = index / 6u * 9u;
    let k = ITEM_TRIANGLES[index % 6u];
    let point = model_place(quads[quad + 2u * k]);
    let next = model_place(quads[quad + 2u * ((k + 1u) & 3u)]);
    let last = model_place(quads[quad + 2u * ((k + 3u) & 3u)]);
    let a = model_pixel(quads[quad + 1u]);
    let b = model_pixel(quads[quad + 5u]);
    var out: ItemCorner;
    out.point = point - vec3<f32>(0.5);
    out.normal = normalize(cross(next - point, last - point));
    out.uv = model_pixel(quads[quad + 2u * k + 1u]) / TEXTURE_SIZE;
    out.bounds = vec4<f32>(min(a, b), max(a, b)) / TEXTURE_SIZE;
    out.flags = quads[quad + 8u];
    return out;
}

// As bright as the sides of a block, and evenly in between.
fn item_shade(normal: vec3<f32>) -> f32 {
    let share = normal * normal;
    let height = select(FACE_SHADE[0], FACE_SHADE[1], normal.y > 0.0);
    return dot(share, vec3<f32>(FACE_SHADE[4], height, FACE_SHADE[2]));
}

@vertex
fn vs_item(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) instance: u32,
) -> ItemVaryings {
    let corner = item_corner(index);
    let origin = origins[instance * 2u];
    let place = bitcast<vec4<f32>>(origins[instance * 2u + 1u]);
    let light = u32(origin.w);
    let c = cos(place.w);
    let s = sin(place.w);
    let turned = mat3x3<f32>(c, 0.0, -s, 0.0, 1.0, 0.0, s, 0.0, c);
    let size = f32(field(light, 8u, 8u)) / 64.0;
    // It stands on its underside.
    let point = turned * corner.point * size + vec3<f32>(0.0, size * 0.5, 0.0);

    var out: ItemVaryings;
    out.relative = camera_relative(origin.xyz, place.xyz + point);
    out.position = frame.view_projection * vec4<f32>(out.relative, 1.0);
    out.uv = corner.uv;
    out.light = vec3<f32>(
        item_shade(turned * corner.normal),
        f32(field(light, 0u, 4u)) / 15.0,
        f32(field(light, 4u, 4u)) / 15.0,
    );
    out.surface = vec2<u32>(
        layer_of(field(corner.flags, 0u, TEXTURE_BITS)),
        field(corner.flags, MODEL_TINT_SHIFT, TINT_BITS),
    );
    out.bounds = corner.bounds;
    out.flags = corner.flags;
    return out;
}

// Linear, not yet lit, with how much it hides.
fn item_colour(in: ItemVaryings) -> vec4<f32> {
    let face = Varyings(in.position, in.relative, in.uv, in.light, in.surface, in.bounds);
    let texel = block_texture(face);
    let tint = tints[in.surface.y].rgb;
    if field(in.flags, FLUID_SHIFT, 1u) == 1u {
        return vec4<f32>(texel.rgb * tint, texel.a);
    }
    if field(in.flags, CUTOUT_SHIFT, 1u) == 1u {
        if texel.a < 0.5 {
            discard;
        }
        return vec4<f32>(texel.rgb * tint, 1.0);
    }
    return vec4<f32>(texel.rgb * mix(vec3<f32>(1.0), tint, texel.a), 1.0);
}

@fragment
fn fs_item(in: ItemVaryings) -> @location(0) vec4<f32> {
    let colour = item_colour(in);
    let face = Varyings(in.position, in.relative, in.uv, in.light, in.surface, in.bounds);
    return vec4<f32>(shaded(colour.rgb, face), colour.a);
}

// An icon of a block is seen from the south-east and from above, at an angle at which its edges
// rise by one pixel in two. One of anything flat is seen from the front. As in `item/mesh.rs`.
const ICON_BLOCK: f32 = 0.61875;
const ICON_RIGHT = vec3<f32>(0.70710678, 0.0, -0.70710678);
const ICON_UP = vec3<f32>(-0.35355339, 0.8660254, -0.35355339);
const ICON_NEAR = vec3<f32>(0.61237244, 0.5, 0.61237244);

@vertex
fn vs_icon(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) instance: u32,
) -> ItemVaryings {
    let corner = item_corner(index);
    // The corner of its cell, the size of that, and whether it is flat.
    let cell = origins[instance * 2u];
    let rest = origins[instance * 2u + 1u];
    let sheet = vec2<f32>(rest.xy);
    let fit = bitcast<vec2<f32>>(rest.zw);
    var seen = corner.point;
    if cell.w == 0 {
        // Small shapes are drawn larger, and all in the middle.
        seen = ICON_BLOCK * fit.x * vec3<f32>(
            dot(corner.point, ICON_RIGHT),
            dot(corner.point, ICON_UP) - fit.y,
            dot(corner.point, ICON_NEAR),
        );
    }
    let pixel = vec2<f32>(cell.xy) + (vec2<f32>(0.5) + vec2<f32>(seen.x, -seen.y)) * f32(cell.z);

    var out: ItemVaryings;
    let at = pixel / sheet * 2.0;
    out.position = vec4<f32>(at.x - 1.0, 1.0 - at.y, 0.5 + seen.z * 0.3, 1.0);
    out.relative = vec3<f32>(0.0);
    out.uv = corner.uv;
    out.light = vec3<f32>(select(item_shade(corner.normal), 1.0, cell.w != 0), 1.0, 1.0);
    // Always the first frame of those that move.
    out.surface = vec2<u32>(
        field(corner.flags, 0u, TEXTURE_BITS),
        field(corner.flags, MODEL_TINT_SHIFT, TINT_BITS),
    );
    out.bounds = corner.bounds;
    out.flags = corner.flags;
    return out;
}

// Colours are multiplied with their alpha, so that the samples of a pixel can be averaged.
@fragment
fn fs_icon(in: ItemVaryings) -> @location(0) vec4<f32> {
    let colour = item_colour(in);
    return vec4<f32>(colour.rgb * in.light.x * colour.a, colour.a);
}
