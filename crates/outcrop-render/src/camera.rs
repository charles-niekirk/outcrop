use glam::{DVec3, Mat3, Mat4, Vec3, Vec4, camera::rh::proj::directx};
use outcrop_types::{BlockPos, SECTION_SIZE, SectionPos};

/// Where the picture is taken from.
///
/// Angles follow `MoveInput` in `outcrop-protocol`: yaw 0 looks to -Z (north) and grows
/// towards +X (east), positive pitch looks up.
///
/// World positions stay `f64` or integer until the camera has been subtracted. Everything the
/// GPU sees is relative to the camera, so precision does not depend on where in the world it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The eye, in blocks.
    pub position: DVec3,
    /// Radians.
    pub yaw: f32,
    /// Radians.
    pub pitch: f32,
    /// Vertical field of view in radians.
    pub fov_y: f32,
    /// Width divided by height. See [`Renderer::aspect`](crate::Renderer::aspect).
    pub aspect: f32,
}

impl Camera {
    /// Distance to the near plane in blocks. There is no far plane.
    pub const NEAR: f32 = 0.05;

    /// The block that contains the eye.
    pub fn block(&self) -> BlockPos {
        BlockPos::containing(self.position)
    }

    /// The eye's position inside [`Self::block`].
    pub fn fraction(&self) -> Vec3 {
        (self.position - self.position.floor()).as_vec3()
    }

    /// A world position relative to the eye.
    pub fn relative(&self, world: DVec3) -> Vec3 {
        (world - self.position).as_vec3()
    }

    /// Unit vector along the line of sight.
    pub fn forward(&self) -> Vec3 {
        let (yaw_sin, yaw_cos) = self.yaw.sin_cos();
        let (pitch_sin, pitch_cos) = self.pitch.sin_cos();
        Vec3::new(yaw_sin * pitch_cos, pitch_sin, -yaw_cos * pitch_cos)
    }

    /// Takes a position **relative to the eye** (world axes) to clip space.
    ///
    /// Depth is reversed: 1 at the near plane, falling to 0 at infinity. Clear depth to 0 and
    /// compare with `Greater`; [`depth_test`](crate::depth_test) does.
    pub fn view_projection(&self) -> Mat4 {
        // Rotations instead of a look-at: they also hold when looking straight up or down.
        let view = Mat3::from_rotation_x(-self.pitch) * Mat3::from_rotation_y(self.yaw);
        directx::perspective_infinite_reverse(self.fov_y, self.aspect, Self::NEAR)
            * Mat4::from_mat3(view)
    }

    pub fn frustum(&self) -> Frustum {
        Frustum::new(self)
    }
}

/// The part of the world a [`Camera`] sees, for culling on the CPU.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    eye: DVec3,
    planes: [Vec4; 5],
}

impl Frustum {
    /// Boxes this close outside a plane, in blocks, still count as visible. Covers `f32`
    /// rounding, so that nothing on the edge of the screen flickers.
    const SLACK: f32 = 0.01;

    fn new(camera: &Camera) -> Self {
        let m = camera.view_projection();
        let (x, y, z, w) = (m.row(0), m.row(1), m.row(2), m.row(3));
        // The infinite far plane excludes nothing, so it is left out.
        let planes =
            [w + x, w - x, w + y, w - y, w - z].map(|plane| plane / plane.truncate().length());
        Self {
            eye: camera.position,
            planes,
        }
    }

    /// Left, right, bottom, top and near, relative to the eye. `xyz` is a unit vector pointing
    /// inwards; a point `p` is inside when `xyz · p + w >= 0`.
    pub fn planes(&self) -> &[Vec4; 5] {
        &self.planes
    }

    /// Whether an axis-aligned box in world coordinates may be visible.
    ///
    /// Never `false` for a visible box. May be `true` for a large box just outside a corner.
    #[inline]
    pub fn sees_box(&self, min: DVec3, max: DVec3) -> bool {
        self.sees_relative_box((min - self.eye).as_vec3(), (max - self.eye).as_vec3())
    }

    /// The same as [`Self::sees_box`] for corners that are already relative to the eye.
    #[inline]
    pub fn sees_relative_box(&self, min: Vec3, max: Vec3) -> bool {
        self.planes.iter().all(|plane| {
            let normal = plane.truncate();
            // The corner furthest along the normal: if that one is outside, all are.
            let corner = Vec3::select(normal.cmpge(Vec3::ZERO), max, min);
            normal.dot(corner) + plane.w >= -Self::SLACK
        })
    }

    #[inline]
    pub fn sees_section(&self, section: SectionPos) -> bool {
        let min = section.origin().min_corner();
        self.sees_box(min, min + DVec3::splat(f64::from(SECTION_SIZE)))
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::{FRAC_PI_2, PI};

    use glam::DMat3;
    use proptest::prelude::*;

    use super::*;

    const FAR_OUT: DVec3 = DVec3::new(12_345_678.75, 80.5, -23_456_789.25);

    fn camera(position: DVec3, yaw: f32, pitch: f32) -> Camera {
        Camera {
            position,
            yaw,
            pitch,
            fov_y: 1.2,
            aspect: 1.6,
        }
    }

    fn project(camera: &Camera, world: DVec3) -> Vec3 {
        camera
            .view_projection()
            .project_point3(camera.relative(world))
    }

    #[test]
    fn angles_follow_move_input() {
        let forward = |yaw, pitch| camera(DVec3::ZERO, yaw, pitch).forward();
        assert!(forward(0.0, 0.0).abs_diff_eq(Vec3::NEG_Z, 1e-6));
        assert!(forward(FRAC_PI_2, 0.0).abs_diff_eq(Vec3::X, 1e-6));
        assert!(forward(PI, 0.0).abs_diff_eq(Vec3::Z, 1e-6));
        assert!(forward(0.3, FRAC_PI_2).abs_diff_eq(Vec3::Y, 1e-6));
    }

    #[test]
    fn projection_is_upright_and_not_mirrored_far_from_the_origin() {
        let north = camera(FAR_OUT, 0.0, 0.0);
        let ahead = FAR_OUT + DVec3::new(0.0, 0.0, -10.0);
        assert!(project(&north, ahead).truncate().length() < 1e-6);
        assert!(project(&north, ahead + DVec3::X).x > 0.05);
        assert!(project(&north, ahead + DVec3::Y).y > 0.05);

        // Facing east, south is on the right.
        let east = camera(FAR_OUT, FRAC_PI_2, 0.0);
        assert!(project(&east, FAR_OUT + DVec3::new(10.0, 0.0, 1.0)).x > 0.05);

        // Straight down with yaw 0, north is at the top of the screen.
        let down = camera(FAR_OUT, 0.0, -FRAC_PI_2);
        assert!(project(&down, FAR_OUT + DVec3::new(0.0, -10.0, -1.0)).y > 0.05);
    }

    #[test]
    fn depth_is_reversed_and_has_no_far_end() {
        let camera = camera(FAR_OUT, 0.0, 0.0);
        let depth = |distance: f64| project(&camera, FAR_OUT - DVec3::new(0.0, 0.0, distance)).z;
        assert!((depth(f64::from(Camera::NEAR)) - 1.0).abs() < 1e-4);
        assert!(depth(1.0) > depth(1.01));
        assert!(depth(500.0) > depth(500.1));
        assert!(depth(1.0e7) > 0.0);
    }

    #[test]
    fn a_hundredth_of_a_block_moves_the_picture_a_million_blocks_out() {
        // In f32, 12,345,678.75 + 0.01 would be the same number.
        let camera = camera(FAR_OUT, 0.0, 0.0);
        let point = FAR_OUT + DVec3::new(0.0, 0.0, -1.0);
        let moved = project(&camera, point + DVec3::X * 0.01).x - project(&camera, point).x;
        let near_origin = Camera {
            position: DVec3::ZERO,
            ..camera
        };
        let expected = project(&near_origin, DVec3::new(0.01, 0.0, -1.0)).x;
        assert!(moved > 0.0 && (moved - expected).abs() < 1e-6);
    }

    #[test]
    fn block_and_fraction_add_up_to_the_position() {
        let camera = camera(FAR_OUT, 0.0, 0.0);
        assert_eq!(camera.block(), BlockPos::new(12_345_678, 80, -23_456_790));
        assert_eq!(camera.fraction(), Vec3::new(0.75, 0.5, 0.75));
    }

    #[test]
    fn sections_are_culled_far_from_the_origin() {
        let frustum = camera(FAR_OUT, 0.0, 0.0).frustum();
        let here = BlockPos::containing(FAR_OUT).section();
        let at = |x, y, z| SectionPos::new(here.x + x, here.y + y, here.z + z);
        assert!(frustum.sees_section(here));
        assert!(frustum.sees_section(at(0, 0, -16)));
        assert!(frustum.sees_section(at(10, 0, -16)));
        assert!(!frustum.sees_section(at(0, 0, 2)));
        assert!(!frustum.sees_section(at(16, 0, -4)));
        assert!(!frustum.sees_section(at(0, 12, -4)));
    }

    /// The slow reference: turns the point into view space in `f64` and compares angles.
    /// Positive inside, by about that many blocks.
    fn inside_by(camera: &Camera, world: DVec3) -> f64 {
        let view = DMat3::from_rotation_x(-f64::from(camera.pitch))
            * DMat3::from_rotation_y(f64::from(camera.yaw));
        let p = view * (world - camera.position);
        let half_height = (f64::from(camera.fov_y) / 2.0).tan();
        let half_width = half_height * f64::from(camera.aspect);
        let side = |half: f64, offset: f64| (-p.z * half - offset.abs()) / half.hypot(1.0);
        side(half_width, p.x)
            .min(side(half_height, p.y))
            .min(-p.z - f64::from(Camera::NEAR))
    }

    fn any_camera() -> impl Strategy<Value = Camera> {
        let far = 1.0e6_f64..3.0e7;
        (
            (far.clone(), -128.0..384.0, far, any::<(bool, bool)>()),
            (-PI..PI, -FRAC_PI_2..FRAC_PI_2, 0.5_f32..2.0, 0.5_f32..3.0),
        )
            .prop_map(
                |((x, y, z, (west, north)), (yaw, pitch, fov_y, aspect))| Camera {
                    position: DVec3::new(if west { -x } else { x }, y, if north { -z } else { z }),
                    yaw,
                    pitch,
                    fov_y,
                    aspect,
                },
            )
    }

    proptest! {
        #[test]
        fn frustum_matches_the_reference_for_points(
            camera in any_camera(),
            offset in prop::array::uniform3(-600.0..600.0),
        ) {
            let point = camera.position + DVec3::from(offset);
            let inside = inside_by(&camera, point);
            let seen = camera.frustum().sees_box(point, point);
            if inside >= 0.0 {
                prop_assert!(seen);
            } else if inside < -0.05 {
                prop_assert!(!seen);
            }
        }

        #[test]
        fn a_box_with_a_visible_point_is_never_culled(
            camera in any_camera(),
            offset in prop::array::uniform3(-200.0..200.0),
            size in prop::array::uniform3(0.1..64.0),
            at in prop::array::uniform3(0.0..1.0),
        ) {
            let min = camera.position + DVec3::from(offset);
            let max = min + DVec3::from(size);
            let point = min + DVec3::from(size) * DVec3::from(at);
            if inside_by(&camera, point) >= 0.0 {
                prop_assert!(camera.frustum().sees_box(min, max));
            }
        }
    }
}
