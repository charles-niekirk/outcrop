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
    // Of the fluid that the eye is in, as bright as it is there.
    fluid_colour: vec3<f32>,
    // How quickly it hides things, per block. 0 if the eye is in none.
    fluid_density: f32,
    // The height of its surface above the eye.
    fluid_surface: f32,
    // How far away the picture begins.
    near: f32,
}

@group(0) @binding(0) var<uniform> frame: Frame;

// The position of `offset` blocks from the corner of `block`, relative to the camera. Blocks are
// subtracted as integers, so this is exact anywhere in the world.
fn camera_relative(block: vec3<i32>, offset: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(block - frame.camera_block) + (offset - frame.camera_fraction);
}

// How much the fluid that the eye is in hides of a point, 0 to 1.
fn fluid_fog(relative_position: vec3<f32>) -> f32 {
    if frame.fluid_density == 0.0 {
        return 0.0;
    }
    // The picture begins on the near plane, and so does the surface of the fluid that is drawn.
    // While that crosses the plane, one part of the picture is below it and the other above.
    let depth = (frame.view_projection * vec4<f32>(relative_position, 1.0)).w;
    let first = relative_position.y * (frame.near / max(depth, frame.near));
    if first > frame.fluid_surface {
        return 0.0;
    }
    // Up to the surface, where that comes first.
    var share = 1.0;
    if relative_position.y > max(frame.fluid_surface, 0.0) {
        share = max(frame.fluid_surface, 0.0) / relative_position.y;
    }
    return 1.0 - exp(-frame.fluid_density * share * length(relative_position));
}

// A colour as it is seen at a distance, through air or the fluid that the eye is in.
fn apply_fog(colour: vec3<f32>, relative_position: vec3<f32>) -> vec3<f32> {
    let depth = length(relative_position) - frame.fog_start;
    let amount = clamp(depth / max(frame.fog_end - frame.fog_start, 0.001), 0.0, 1.0);
    let in_air = mix(colour, frame.fog_colour, amount);
    return mix(in_air, frame.fluid_colour, fluid_fog(relative_position));
}
