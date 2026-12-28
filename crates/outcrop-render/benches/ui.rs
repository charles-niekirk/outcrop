//! What the interface costs the main thread per frame, from the screen to the recorded draw call.
//! The budget is 0.3 ms for a full screen, and no allocations by the toolkit once warm.
//!
//! `screen` is the toolkit, `pass` what the renderer reports for the pass: copying, uploading and
//! recording. Submitting and wgpu's own work at the end of the frame are measured as the
//! difference between a whole `render` with the interface and one without.

#[path = "../tests/common/mod.rs"]
mod render_common;
#[path = "../../outcrop-ui/tests/common/mod.rs"]
mod ui_common;

use std::time::{Duration, Instant};

use glam::DVec3;
use outcrop_render::{FrameInput, Offscreen, Renderer, UiPass, testing};
use outcrop_ui::{Art, ScreenCtx, ScreenStack, UiEvent, Way};

const SIZE: (u32, u32) = (2560, 1440);
const FRAMES: usize = 2000;

fn main() {
    let Some(gpu) = testing::gpu() else { return };
    let art = Art::load(&ui_common::packs()).expect("the base pack has the art");
    let mut renderer = Renderer::new(&gpu, Offscreen::FORMAT, SIZE);
    let pass = UiPass::new(&renderer.setup(), &art);
    renderer.add(pass);
    let mut ui = ui_common::ui(SIZE);
    let mut stack = ScreenStack::new();
    stack.push(ui_common::Full::default());
    let target = Offscreen::new(&gpu, SIZE.0, SIZE.1);
    let camera = render_common::camera(DVec3::ZERO, 0.0, 0.0, SIZE);
    let frame = FrameInput::new(camera);

    let mut screens = vec![];
    let mut passes = vec![];
    let mut renders = [vec![], vec![]];
    let nothing = {
        let mut ui = ui_common::ui(SIZE);
        ScreenStack::new().frame(&mut ui, &mut ScreenCtx::default());
        ui.draw_list().clone()
    };
    for i in 0..FRAMES {
        // The focus moves in every frame, which is more than a player does.
        let way = if i / 8 % 2 == 0 { Way::Down } else { Way::Up };
        ui.push(UiEvent::Move(way));
        let began = Instant::now();
        stack.frame(&mut ui, &mut ScreenCtx::default());
        let screen = began.elapsed();

        for (list, renders) in [ui.draw_list(), &nothing].into_iter().zip(&mut renders) {
            let began = Instant::now();
            let pass: &mut UiPass = renderer.pass_mut().expect("there is one");
            pass.show(list);
            let copied = began.elapsed();
            let stats = renderer.render(target.view(), &frame);
            // Paced, as a game is.
            gpu.device
                .poll(outcrop_render::wgpu::PollType::wait_indefinitely())
                .expect("the device is there");
            if i < FRAMES / 10 {
                continue;
            }
            renders.push(copied + stats.cpu);
            if let Some(pass) = stats.passes.iter().find(|pass| pass.name == "ui") {
                passes.push(copied + pass.cpu);
                screens.push(screen);
            }
        }
    }

    println!(
        "{} quads, {} frames",
        ui.draw_list().quads().len(),
        screens.len()
    );
    let total: Vec<_> = screens.iter().zip(&passes).map(|(a, b)| *a + *b).collect();
    let [with, without] = renders;
    for (name, mut times) in [
        ("screen", screens),
        ("pass", passes),
        ("screen + pass", total),
        ("render with it", with),
        ("render without", without),
    ] {
        times.sort_unstable();
        let at = |share: f64| ms(times[((times.len() - 1) as f64 * share) as usize]);
        println!(
            "{name:<16} p50 {:.3} ms  p99 {:.3} ms  max {:.3} ms",
            at(0.5),
            at(0.99),
            at(1.0)
        );
    }
}

fn ms(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}
