// The sky behind everything: `sky_colour` from `frame.wgsl`, which is put in front of this file,
// and on top of it stars, moon and sun. One triangle covers the screen at depth 0, so that only
// pixels that nothing else reached are computed.

struct Sky {
    // A pixel at `(x, y)` in clip space looks along `forward + x * right + y * up`.
    right: vec3<f32>,
    // 0 is full, 4 is new, 1 to 3 wane and 5 to 7 wax.
    moon_phase: u32,
    up: vec3<f32>,
    // How well the stars show, 0 to 1.
    stars: f32,
    forward: vec3<f32>,
    // The angle between two pixels, in radians.
    pixel: f32,
    // Towards the sun. With `along` and `axis`, the frame in which the stars stand still.
    sun: vec3<f32>,
    along: vec3<f32>,
    axis: vec3<f32>,
}

@group(1) @binding(0) var<uniform> sky: Sky;

// Half the side of each square, as a tangent: the sun is 6 degrees wide and the moon 5.
const SUN_HALF: f32 = 0.055;
const MOON_HALF: f32 = 0.045;
// Stars lie in this many cells along each edge of a cube around the eye.
const CELLS: f32 = 64.0;
const STAR: vec3<f32> = vec3<f32>(0.75, 0.82, 1.0);
const MOON: vec3<f32> = vec3<f32>(0.70, 0.76, 0.86);
const CRATER: vec3<f32> = vec3<f32>(0.40, 0.46, 0.58);
// What the dark part of the moon adds to the sky, so that it can be made out.
const EARTHSHINE: vec3<f32> = vec3<f32>(0.004, 0.006, 0.011);
// Darker pixels of the moon, one byte per row of 8, the lowest first.
const CRATERS = vec2<u32>(0x00024400u, 0x00601830u);

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Varyings {
    // (-1, -1), (3, -1) and (-1, 3).
    let place = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    var out: Varyings;
    out.position = vec4<f32>(place, 0.0, 1.0);
    out.place = place;
    return out;
}

fn hash(value: u32) -> u32 {
    let state = value * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// How bright a star is in this direction, given in the frame that turns with the sun. A star is a
// small square in one cell out of twelve.
fn star(turned: vec3<f32>) -> f32 {
    let size = abs(turned);
    var face: u32;
    var uv: vec2<f32>;
    if size.x >= max(size.y, size.z) {
        face = select(1u, 0u, turned.x > 0.0);
        uv = turned.yz / size.x;
    } else if size.y >= size.z {
        face = select(3u, 2u, turned.y > 0.0);
        uv = turned.xz / size.y;
    } else {
        face = select(5u, 4u, turned.z > 0.0);
        uv = turned.xy / size.z;
    }
    let grid = (uv * 0.5 + 0.5) * CELLS;
    let cell = min(vec2<u32>(grid), vec2<u32>(u32(CELLS) - 1u));
    let chosen = hash(hash(hash(face) + cell.x) + cell.y);
    if chosen % 12u != 0u {
        return 0.0;
    }
    let random = unpack4x8unorm(hash(chosen));
    // Away from the edges of its cell, so that the whole square is in it.
    let offset = abs(grid - vec2<f32>(cell) - (0.2 + 0.6 * random.xy));
    // In cells, of which there are about `CELLS / 2` to a radian. A star smaller than a pixel
    // gets fainter instead of flickering.
    let pixel = sky.pixel * CELLS * 0.5;
    let half_side = 0.025 + 0.045 * random.z * random.z;
    let cover = clamp((half_side - max(offset.x, offset.y)) / pixel + 0.5, 0.0, 1.0);
    return cover * (0.3 + 0.7 * random.w);
}

// The moon, drawn over `behind` in 8 by 8 pixels of a square with its corners cut off. Which
// pixels are lit goes by the phase: the line between light and dark runs across the moon's way.
fn moon(behind: vec3<f32>, turned: vec3<f32>, above: f32) -> vec3<f32> {
    // Opposite the sun. The coordinates are across and along its way.
    if turned.x > -0.9 {
        return behind;
    }
    let at = turned.zy / -turned.x / MOON_HALF;
    if max(abs(at.x), abs(at.y)) >= 1.0 {
        return behind;
    }
    let cell = min(vec2<u32>((at * 0.5 + 0.5) * 8.0), vec2<u32>(7u));
    let middle = (vec2<f32>(cell) + 0.5) / 4.0 - 1.0;
    // Half the width of the shape along the sun's way, where it has this far across.
    let width = sqrt(max(1.15 - middle.x * middle.x, 0.0));
    if abs(middle.y) > width {
        return behind;
    }
    let phase = sky.moon_phase;
    let turn = f32(min(phase, 8u - phase)) * 0.7853982;
    let side = select(1.0, -1.0, phase < 4u);
    var colour = behind + EARTHSHINE;
    if side * middle.y > -cos(turn) * width {
        let row = select(CRATERS.x, CRATERS.y, cell.y >= 4u) >> ((cell.y & 3u) * 8u);
        colour = select(MOON, CRATER, ((row >> cell.x) & 1u) != 0u);
    }
    return mix(behind, colour, above);
}

// The sun: rings of 10 by 10 pixels, warmer towards the edge and near the horizon.
fn sun(behind: vec3<f32>, turned: vec3<f32>, above: f32) -> vec3<f32> {
    if turned.x < 0.9 {
        return behind;
    }
    let at = turned.zy / turned.x / SUN_HALF;
    if max(abs(at.x), abs(at.y)) >= 1.0 {
        return behind;
    }
    let cell = min(floor((at * 0.5 + 0.5) * 10.0), vec2<f32>(9.0));
    let from_middle = abs(cell - 4.5);
    // Without the corners.
    if from_middle.x + from_middle.y > 8.5 {
        return behind;
    }
    let ring = max(from_middle.x, from_middle.y);
    var colour = vec3<f32>(1.0, 0.97, 0.82);
    if ring > 3.0 {
        colour = vec3<f32>(1.0, 0.83, 0.38);
    }
    if ring > 4.0 {
        colour = vec3<f32>(1.0, 0.64, 0.17);
    }
    let low = 1.0 - smoothstep(0.0, 0.35, sky.sun.y);
    colour = colour * mix(vec3<f32>(1.0), vec3<f32>(1.0, 0.66, 0.42), low);
    return mix(behind, colour, above);
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let direction = normalize(sky.forward + in.place.x * sky.right + in.place.y * sky.up);
    var colour = sky_colour(direction);
    // Not even through the surface: that would show them where they are not.
    if is_through_fluid(direction) {
        return vec4<f32>(colour, 1.0);
    }
    let turned = vec3<f32>(
        dot(direction, sky.sun),
        dot(direction, sky.along),
        dot(direction, sky.axis),
    );
    // The thick air at the horizon swallows what is behind it.
    if sky.stars > 0.0 {
        let clear = sky.stars * smoothstep(0.02, 0.2, direction.y);
        colour = mix(colour, STAR, star(turned) * clear);
    }
    colour = moon(colour, turned, smoothstep(-0.06, 0.02, direction.y));
    colour = sun(colour, turned, smoothstep(-0.06, 0.02, direction.y));
    return vec4<f32>(colour, 1.0);
}
