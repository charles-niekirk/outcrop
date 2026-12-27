// Shared by every pass and put in front of its source. `FrameUniform` in frame.rs must match.

struct Frame {
    // Takes positions relative to the camera, not world positions, to clip space.
    view_projection: mat4x4<f32>,
    // The camera's world position, split so that no precision is lost far from the origin.
    camera_block: vec3<i32>,
    // 0.0 sunrise, 0.25 noon, 0.5 sunset, 0.75 midnight.
    time_of_day: f32,
    camera_fraction: vec3<f32>,
    fog_start: f32,
    // Also the sky at the horizon, away from the sun.
    fog_colour: vec3<f32>,
    fog_end: f32,
    sky_zenith: vec3<f32>,
    // How much of its light the sky gives, 1.0 by day. `outcrop_types::daylight`.
    daylight: f32,
    sky_glow: vec3<f32>,
    // How much of the glow there is at the horizon below the sun.
    glow_strength: f32,
    // The colour of sky light on surfaces.
    sky_light: vec3<f32>,
    // The sun's direction over the ground, x and z.
    glow_towards: vec2<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;

// The position of `offset` blocks from the corner of `block`, relative to the camera. Blocks are
// subtracted as integers, so this is exact anywhere in the world.
fn camera_relative(block: vec3<i32>, offset: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(block - frame.camera_block) + (offset - frame.camera_fraction);
}

// The sky without sun, moon and stars in `direction`, which need not be of length 1: from the
// horizon's colour to the zenith's, and at dawn and dusk a glow low over the side of the sun.
// Below the horizon it is as at the horizon.
fn sky_colour(direction: vec3<f32>) -> vec3<f32> {
    let unit = normalize(direction);
    let up = max(unit.y, 0.0);
    // Level at the horizon, so that no line shows there.
    let rise = smoothstep(0.0, 0.75, up);
    let colour = mix(frame.fog_colour, frame.sky_zenith, rise);
    // 1 towards the sun and -1 away from it, fading to 0 straight above and below, where it has
    // no side.
    let side = dot(unit.xz, frame.glow_towards) / max(length(unit.xz), 0.3);
    let towards = 0.5 + 0.5 * side;
    let low = 1.0 - smoothstep(0.0, 0.45, up);
    let glow = frame.glow_strength * towards * towards * towards * low * low;
    return mix(colour, frame.sky_glow, glow);
}

// How much of a surface there is fog in front of, 0 to 1.
fn fog_amount(relative_position: vec3<f32>) -> f32 {
    let depth = length(relative_position) - frame.fog_start;
    return clamp(depth / max(frame.fog_end - frame.fog_start, 0.001), 0.0, 1.0);
}

// Fades into the sky behind, so that terrain that is all fog cannot be told from it.
fn apply_fog(colour: vec3<f32>, relative_position: vec3<f32>) -> vec3<f32> {
    let amount = fog_amount(relative_position);
    if amount <= 0.0 {
        return colour;
    }
    return mix(colour, sky_colour(relative_position), amount);
}
