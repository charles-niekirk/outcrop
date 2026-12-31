// Cracks on the faces of blocks that are being dug. `frame.wgsl` is put in front of this file.
// The target is multiplied by twice what comes out here, so that 0.5 changes nothing.

// One face of a block, see `Face` in `crack.rs`.
struct Face {
    block: vec3<i32>,
    stage: u32,
    // In the block. `w` is not used.
    corners: array<vec4<f32>, 4>,
    // Of the texture that the face shows there.
    pixels: array<vec2<f32>, 4>,
    // Which pixels of that there are, two rows of 16 in a word.
    mask: array<u32, 8>,
}

@group(1) @binding(0) var<storage, read> faces: array<Face>;
@group(1) @binding(1) var stages: texture_2d_array<f32>;

// Towards the camera by this share of the distance, in front of the face that it lies on. It
// stays where it is in the picture.
const NEARER: f32 = 0.0005;
const DARK: f32 = 0.11;
const LIGHT: f32 = 0.72;
// The corners of the two triangles of a face.
const TRIANGLES = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) relative: vec3<f32>,
    @location(1) pixel: vec2<f32>,
    @location(2) @interpolate(flat) face: u32,
}

@vertex
fn vs_crack(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Varyings {
    let corner = TRIANGLES[index];
    var out: Varyings;
    out.relative = camera_relative(faces[instance].block, faces[instance].corners[corner].xyz);
    out.position = frame.view_projection * vec4<f32>(out.relative * (1.0 - NEARER), 1.0);
    out.pixel = faces[instance].pixels[corner];
    out.face = instance;
    return out;
}

@fragment
fn fs_crack(in: Varyings) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(clamp(floor(in.pixel), vec2<f32>(0.0), vec2<f32>(15.0)));
    let rows = faces[in.face].mask[pixel.y / 2u] >> (16u * (pixel.y % 2u));
    if ((rows >> pixel.x) & 1u) == 0u {
        discard;
    }
    let crack = textureLoad(stages, pixel, faces[in.face].stage, 0);
    if crack.a < 0.5 {
        discard;
    }
    // Dark in the gap, and light on the edge that catches the light.
    let tone = select(DARK, LIGHT, crack.r > 0.25);
    let hidden = max(fog_amount(in.relative), fluid_fog(in.relative));
    return vec4<f32>(vec3<f32>(mix(tone, 0.5, hidden)), 1.0);
}
