// Sections of blocks, with vertices pulled from quads of 12 bytes. `frame.wgsl` is put in front
// of this file, and so are the constants that `outcrop_mesh::layout` defines: `AXIS_U`, `AXIS_V`,
// `TEXTURE_S`, `TEXTURE_T`, `CORNERS` and the `*_SHIFT` and `*_BITS` of the fields.

// Three words per quad. An array of `vec3<u32>` would have a stride of 16 bytes.
@group(1) @binding(0) var<storage, read> quads: array<u32>;
// The corner of each section with the lowest coordinates, in blocks. The instance picks one.
@group(1) @binding(1) var<storage, read> origins: array<vec4<i32>>;
@group(1) @binding(2) var textures: texture_2d_array<f32>;
@group(1) @binding(3) var texture_sampler: sampler;
// Linear RGB by tint number, the palette of the biomes. 0 is white.
@group(1) @binding(4) var<uniform> tints: array<vec4<f32>, 256>;
// Where the frames of each texture lie, see `terrain/animation.rs`.
@group(1) @binding(5) var<storage, read> strips: array<Strip>;

struct Strip {
    frames: u32,
    frame_ms: u32,
    // The layer of the second frame.
    second: u32,
    padding: u32,
}

// How far each quad reaches beyond its edges, as a share of the depth: 0.0001 is a tenth of a
// pixel at 1440p. Where the edge of one quad ends in the middle of another's, the
// two are rounded differently, and the background would shine through single pixels.
override OVERLAP: f32 = 0.0001;

const TEXTURE_SIZE: f32 = 16.0;
// By direction. Fixed, so that edges show even in even light.
const FACE_SHADE = array<f32, 6>(0.45, 1.0, 0.78, 0.78, 0.62, 0.62);
// By ambient occlusion, 0 the darkest.
const OPENNESS = array<f32, 4>(0.32, 0.54, 0.77, 1.0);
// So that caves are not pitch black.
const DARKEST: f32 = 0.015;

// The layer of the array that shows `texture` now.
fn layer_of(texture: u32) -> u32 {
    let strip = strips[texture];
    let step = (frame.animation_ms / strip.frame_ms) % strip.frames;
    if step == 0u {
        return texture;
    }
    return strip.second + step - 1u;
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) relative: vec3<f32>,
    @location(1) uv: vec2<f32>,
    // Shade, sky light and block light, each 0 to 1.
    @location(2) light: vec3<f32>,
    // The texture's layer and the tint.
    @location(3) @interpolate(flat) surface: vec2<u32>,
    // The least and the greatest `uv` in the quad.
    @location(4) @interpolate(flat) bounds: vec4<f32>,
}

fn field(word: u32, shift: u32, bits: u32) -> u32 {
    return extractBits(word, shift, bits);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Varyings {
    let quad = index / 4u * 3u;
    let place = quads[quad];
    let surface = quads[quad + 1u];
    let light = quads[quad + 2u];

    let k = (index + field(surface, FLIP_SHIFT, 1u)) & 3u;
    let face = field(place, FACE_SHIFT, FACE_BITS);
    let u = AXIS_U[face];
    let v = AXIS_V[face];
    let block = vec3<f32>(vec3<u32>(
        field(place, X_SHIFT, COORD_BITS),
        field(place, Y_SHIFT, COORD_BITS),
        field(place, Z_SHIFT, COORD_BITS),
    ));
    let size = vec2<f32>(vec2<u32>(
        field(place, WIDTH_SHIFT, COORD_BITS) + 1u,
        field(place, HEIGHT_SHIFT, COORD_BITS) + 1u,
    ));
    let corner = CORNERS[k];
    // `u × v` is the normal. Faces towards +X, +Y and +Z are on the far side of their blocks.
    let far_side = max(cross(u, v), vec3<f32>(0.0));
    let first = block + far_side;
    let last = first + u * size.x + v * size.y;
    let point = first + u * (corner.x * size.x) + v * (corner.y * size.y);

    var out: Varyings;
    let exact = camera_relative(origins[instance].xyz, point);
    let outwards = u * (corner.x * 2.0 - 1.0) + v * (corner.y * 2.0 - 1.0);
    // Depth grows evenly along an edge, so each point of it moves by its own depth's share, however
    // far away the corners are. That holds for corners behind the eye too, whose depth is negative.
    let depth = (frame.view_projection * vec4<f32>(exact, 1.0)).w;
    out.relative = exact + outwards * (OVERLAP * depth);
    out.position = frame.view_projection * vec4<f32>(out.relative, 1.0);
    let s = TEXTURE_S[face];
    let t = TEXTURE_T[face];
    out.uv = vec2<f32>(dot(point, s), dot(point, t));
    let ends = vec4<f32>(dot(first, s), dot(first, t), dot(last, s), dot(last, t));
    out.bounds = vec4<f32>(min(ends.xy, ends.zw), max(ends.xy, ends.zw));

    let levels = field(light, k * LIGHT_BITS, LIGHT_BITS);
    let openness = OPENNESS[field(surface, AO_SHIFT + k * AO_BITS, AO_BITS)];
    out.light = vec3<f32>(
        openness * FACE_SHADE[face],
        f32(field(levels, SKY_LIGHT_SHIFT, 4u)) / 15.0,
        f32(field(levels, BLOCK_LIGHT_SHIFT, 4u)) / 15.0,
    );
    out.surface = vec2<u32>(
        layer_of(field(surface, TEXTURE_SHIFT, TEXTURE_BITS)),
        field(surface, TINT_SHIFT, TINT_BITS),
    );
    return out;
}

// The block texture. Pixels stay square and sharp up close, although the sampler blends between
// them, which it has to for anisotropic filtering: a coordinate inside a texel moves to its
// middle, and only within half a screen pixel of a border it moves on to the next. Once texels are
// smaller than screen pixels, nothing moves and the sampler does it all.
//
// Textures repeat, so what lies beyond the edge of a quad is the other side of the texture. The
// middle of the outermost texels is therefore as far as it goes, or of the outermost screen pixel
// where that is larger, because the sampler then takes a smaller level with larger texels. The
// smallest level that has sides at all has two texels of 8, with their middles 4 from the edge.
fn block_texture(in: Varyings) -> vec4<f32> {
    let texel = in.uv * TEXTURE_SIZE;
    let border = round(texel);
    let pixel = fwidth(texel);
    let width = clamp(pixel, vec2<f32>(0.0001), vec2<f32>(1.0));
    let sharp = border + clamp((texel - border) / width, vec2<f32>(-0.5), vec2<f32>(0.5));
    // At most to the middle of what is there, which for the parts of a model may be little.
    let half = (in.bounds.zw - in.bounds.xy) * (TEXTURE_SIZE * 0.5);
    let inset = min(clamp(pixel * 0.5, vec2<f32>(0.5), vec2<f32>(4.0)), half);
    let inside = clamp(
        sharp,
        in.bounds.xy * TEXTURE_SIZE + inset,
        in.bounds.zw * TEXTURE_SIZE - inset,
    );
    return textureSample(textures, texture_sampler, inside / TEXTURE_SIZE, in.surface.x);
}

// Falls quickly at first and then slowly, as light seems to.
fn seen(level: f32) -> f32 {
    return level / (4.0 - 3.0 * level);
}

// Sky light goes by the time of day and takes its colour from the sky; block light does not.
fn shaded(colour: vec3<f32>, in: Varyings) -> vec3<f32> {
    let from_sky = seen(in.light.y * frame.daylight) * frame.sky_light;
    let brightness = max(max(from_sky, vec3<f32>(seen(in.light.z))), vec3<f32>(DARKEST));
    return apply_fog(colour * in.light.x * brightness, in.relative);
}

// Alpha says how much of the tint a pixel takes.
@fragment
fn fs_opaque(in: Varyings) -> @location(0) vec4<f32> {
    let texel = block_texture(in);
    let tint = mix(vec3<f32>(1.0), tints[in.surface.y].rgb, texel.a);
    return vec4<f32>(shaded(texel.rgb * tint, in), 1.0);
}

// Alpha says whether there is a pixel.
@fragment
fn fs_cutout(in: Varyings) -> @location(0) vec4<f32> {
    let texel = block_texture(in);
    if texel.a < 0.5 {
        discard;
    }
    return vec4<f32>(shaded(texel.rgb * tints[in.surface.y].rgb, in), 1.0);
}
