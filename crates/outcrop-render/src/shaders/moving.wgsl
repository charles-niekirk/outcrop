// Blocks that are not in the grid, one per instance and with its 36 corners pulled from nothing.
// Comes after `terrain.wgsl`, whose bindings hold something else here: `quads` has 8 words for each
// block, see `Moving` in `moving.rs`, and `origins` the block that its lowest corner is in, with
// the light and the tint in `w`.

const MOVING_WORDS: u32 = 8u;
// The corners of the two triangles of a face.
const TRIANGLES = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);

@vertex
fn vs_moving(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Varyings {
    let words = instance * MOVING_WORDS;
    let offset = vec3<f32>(
        bitcast<f32>(quads[words]),
        bitcast<f32>(quads[words + 1u]),
        bitcast<f32>(quads[words + 2u]),
    );
    let size = bitcast<f32>(quads[words + 3u]);
    let origin = origins[instance];
    let light = u32(origin.w);

    let face = index / 6u;
    let corner = CORNERS[TRIANGLES[index % 6u]];
    let u = AXIS_U[face];
    let v = AXIS_V[face];
    let first = max(cross(u, v), vec3<f32>(0.0));
    let last = first + u + v;
    let point = first + u * corner.x + v * corner.y;
    // Smaller towards the middle of its underside, where it stands.
    let foot = vec3<f32>(0.5, 0.0, 0.5);

    var out: Varyings;
    out.relative = camera_relative(origin.xyz, offset + foot + (point - foot) * size);
    out.position = frame.view_projection * vec4<f32>(out.relative, 1.0);
    let s = TEXTURE_S[face];
    let t = TEXTURE_T[face];
    out.uv = vec2<f32>(dot(point, s), dot(point, t));
    let ends = vec4<f32>(dot(first, s), dot(first, t), dot(last, s), dot(last, t));
    out.bounds = vec4<f32>(min(ends.xy, ends.zw), max(ends.xy, ends.zw));
    out.light = vec3<f32>(
        FACE_SHADE[face],
        f32(extractBits(light, 0u, 4u)) / 15.0,
        f32(extractBits(light, 4u, 4u)) / 15.0,
    );
    // Two textures in each word.
    let textures = quads[words + 4u + face / 2u];
    out.surface = vec2<u32>(
        layer_of(extractBits(textures, (face % 2u) * 16u, 16u)),
        extractBits(light, 8u, 8u),
    );
    return out;
}
