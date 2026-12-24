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
    fog_colour: vec3<f32>,
    fog_end: f32,
}

@group(0) @binding(0) var<uniform> frame: Frame;

// The position of `offset` blocks from the corner of `block`, relative to the camera. Blocks are
// subtracted as integers, so this is exact anywhere in the world.
fn camera_relative(block: vec3<i32>, offset: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(block - frame.camera_block) + (offset - frame.camera_fraction);
}

fn apply_fog(colour: vec3<f32>, relative_position: vec3<f32>) -> vec3<f32> {
    let depth = length(relative_position) - frame.fog_start;
    let amount = clamp(depth / max(frame.fog_end - frame.fog_start, 0.001), 0.0, 1.0);
    return mix(colour, frame.fog_colour, amount);
}
