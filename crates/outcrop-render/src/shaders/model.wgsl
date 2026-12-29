// All that is not made of whole block faces, and all that is blended, with vertices pulled from
// quads of 36 bytes. In front of this file come `terrain.wgsl` with all that it needs, whose
// buffers, textures and light this shares, the constants that `outcrop_mesh::model_layout`
// defines, and `FLUID_DENSITY` and `FLUID_DEEP`.

struct ModelVaryings {
    @builtin(position) position: vec4<f32>,
    @location(0) relative: vec3<f32>,
    // In blocks, as for whole faces.
    @location(1) uv: vec2<f32>,
    @location(2) light: vec3<f32>,
    @location(3) @interpolate(flat) surface: vec2<u32>,
    @location(4) @interpolate(flat) bounds: vec4<f32>,
    // Of a fluid, in blocks.
    @location(5) depth: f32,
    // Word 8 of the quad.
    @location(6) @interpolate(flat) flags: u32,
}

// Plants have no side that could be darker than another.
const PLANT_SHADE: f32 = 0.92;

fn model_place(word: u32) -> vec3<f32> {
    return vec3<f32>(vec3<u32>(
        field(word, 0u, PLACE_BITS),
        field(word, PLACE_BITS, PLACE_BITS),
        field(word, 2u * PLACE_BITS, PLACE_BITS),
    )) / 16.0;
}

fn model_pixel(word: u32) -> vec2<f32> {
    return vec2<f32>(vec2<u32>(field(word, 0u, PLACE_BITS), field(word, PLACE_BITS, PLACE_BITS)));
}

@vertex
fn vs_model(
    @builtin(vertex_index) index: u32,
    @builtin(instance_index) instance: u32,
) -> ModelVaryings {
    let quad = index / 4u * 9u;
    let k = index & 3u;
    let place = quads[quad + 2u * k];
    let rest = quads[quad + 2u * k + 1u];
    let flags = quads[quad + 8u];
    let point = model_place(place);
    let next = model_place(quads[quad + 2u * ((k + 1u) & 3u)]);
    let last = model_place(quads[quad + 2u * ((k + 3u) & 3u)]);

    var out: ModelVaryings;
    let exact = camera_relative(origins[instance].xyz, point);
    // Corners run counter-clockwise seen from outside. The back of what has only one side is
    // left out here, because the pipeline draws both.
    let towards_eye = dot(cross(next - point, last - point), -exact);
    if towards_eye <= 0.0 && field(flags, DOUBLE_SHIFT, 1u) == 0u {
        out.position = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        return out;
    }

    // As in `terrain.wgsl`.
    let outwards = normalize(point - next) + normalize(point - last);
    let depth = (frame.view_projection * vec4<f32>(exact, 1.0)).w;
    out.relative = exact + outwards * (OVERLAP * depth);

    let side = field(flags, MODEL_SIDE_SHIFT, 3u);
    let fluid = field(flags, FLUID_SHIFT, 1u) == 1u;
    if fluid && side != UP {
        // A slab or stairs in a fluid have sides in the same plane as the fluid's own, which would
        // win in some pixels and lose in others. So it goes a little into them. By no more than
        // the surface reaches beyond its edges, or there would be a gap.
        out.relative += cross(AXIS_U[side], AXIS_V[side]) * (OVERLAP * depth);
    }
    out.position = frame.view_projection * vec4<f32>(out.relative, 1.0);

    if fluid {
        // Its texture lies still while its surface slopes, and goes on beyond the quad.
        out.uv = vec2<f32>(dot(point, TEXTURE_S[side]), dot(point, TEXTURE_T[side]));
        out.bounds = vec4<f32>(-1.0e6, -1.0e6, 1.0e6, 1.0e6);
        out.depth = f32(field(rest, 0u, PLACE_BITS)) / 16.0;
    } else {
        let a = model_pixel(quads[quad + 1u]);
        let b = model_pixel(quads[quad + 5u]);
        out.uv = model_pixel(rest) / TEXTURE_SIZE;
        // Two corners across from each other.
        out.bounds = vec4<f32>(min(a, b), max(a, b)) / TEXTURE_SIZE;
        out.depth = 0.0;
    }

    var shade = PLANT_SHADE;
    if side < NO_SIDE {
        shade = FACE_SHADE[side];
    }
    let levels = field(rest, MODEL_LIGHT_SHIFT, LIGHT_BITS);
    out.light = vec3<f32>(
        OPENNESS[field(place, MODEL_AO_SHIFT, 2u)] * shade,
        f32(field(levels, SKY_LIGHT_SHIFT, 4u)) / 15.0,
        f32(field(levels, BLOCK_LIGHT_SHIFT, 4u)) / 15.0,
    );
    out.surface = vec2<u32>(
        layer_of(field(flags, 0u, TEXTURE_BITS)),
        field(flags, MODEL_TINT_SHIFT, TINT_BITS),
    );
    out.flags = flags;
    return out;
}

// What `terrain.wgsl` works with.
fn as_face(in: ModelVaryings) -> Varyings {
    return Varyings(in.position, in.relative, in.uv, in.light, in.surface, in.bounds);
}

@fragment
fn fs_model(in: ModelVaryings) -> @location(0) vec4<f32> {
    let face = as_face(in);
    let texel = block_texture(face);
    let tint = tints[in.surface.y].rgb;
    if field(in.flags, CUTOUT_SHIFT, 1u) == 1u {
        if texel.a < 0.5 {
            discard;
        }
        return vec4<f32>(shaded(texel.rgb * tint, face), 1.0);
    }
    return vec4<f32>(shaded(texel.rgb * mix(vec3<f32>(1.0), tint, texel.a), face), 1.0);
}

// The mean of the water texture, which leaves only its waves.
const WAVE_MEAN: f32 = 0.50;
// How much of what is behind the thinnest water it hides, by reflecting the sky.
const SHEEN: f32 = 0.18;
// Within so many blocks water takes the red out of what is behind it. It cannot be left out of
// one colour alone when blending, so the water's own colour makes up for it.
const RED_GONE: f32 = 1.2;

// How much of what is behind a pixel hides. Fog lies in front of that too, so all fog hides all of
// it: there may be nothing behind but the sky, which is brighter than the bottom of the sea.
fn in_fog(alpha: f32, face: Varyings) -> f32 {
    return mix(alpha, 1.0, fog_amount(face.relative));
}

@fragment
fn fs_blended(in: ModelVaryings, @builtin(front_facing) outside: bool) -> @location(0) vec4<f32> {
    let face = as_face(in);
    let texel = block_texture(face);
    let tint = tints[in.surface.y].rgb;
    if field(in.flags, FLUID_SHIFT, 1u) == 0u {
        return vec4<f32>(shaded(texel.rgb * tint, face), in_fog(texel.a, face));
    }

    let waves = mix(1.0, texel.r / WAVE_MEAN, 0.45);
    let deep = tint * FLUID_DEEP;
    // Greener than deep water, as it lets the ground shine through.
    let shallow = sqrt(tint) * vec3<f32>(0.12, 0.88, 0.8);
    let direction = normalize(in.relative);
    let side = field(in.flags, MODEL_SIDE_SHIFT, 3u);
    let straight = abs(dot(direction, cross(AXIS_U[side], AXIS_V[side])));
    if !outside {
        // From below, the sky shows only through a window overhead. Around that the surface
        // mirrors the deep.
        let window = smoothstep(0.45, 0.8, straight);
        let colour = mix(deep * 1.6, shallow, window * 0.7);
        return vec4<f32>(shaded(colour * waves, face), in_fog(mix(0.9, 0.3, window), face));
    }
    // The way through the water to the ground, but not without end where one looks along it.
    let way = in.depth / max(straight, 0.35);
    let hidden = 1.0 - exp(-FLUID_DENSITY * way);
    let sheen = SHEEN + 0.22 * (1.0 - exp(-way / RED_GONE));
    let alpha = 1.0 - (1.0 - hidden) * (1.0 - sheen);
    return vec4<f32>(shaded(mix(shallow, deep, hidden) * waves, face), in_fog(alpha, face));
}
