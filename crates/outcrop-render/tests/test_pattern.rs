use outcrop_render::{
    Offscreen, TestPattern,
    testing::{self, Tolerance},
};

#[test]
fn test_pattern_matches_golden() {
    let Some(gpu) = testing::gpu() else { return };
    eprintln!("rendering on {}", gpu.describe());
    // A width whose rows need padding, so read-back is tested too.
    let target = Offscreen::new(&gpu, 250, 160);
    TestPattern::new(&gpu, Offscreen::FORMAT).draw(&gpu, target.view());
    let image = target.read(&gpu).unwrap();

    // Holds on every driver: blue sky at the top, brown triangle in the middle.
    let [r, _, b, a] = image.pixel(5, 5);
    assert!(b > r && a == 255);
    let [r, _, b, _] = image.pixel(125, 90);
    assert!(r > b);

    testing::assert_golden("test_pattern", &image, Tolerance::default());
}
