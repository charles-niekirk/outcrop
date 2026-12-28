//! What a screen costs per frame. The budget is 0.3 ms for a full one, with what the renderer does
//! with it (`cargo bench -p outcrop-render --bench ui`).

#[path = "../tests/common/mod.rs"]
mod common;

use std::hint::black_box;

use common::{DOWN, Full, UP, run, ui};
use criterion::{Criterion, criterion_group, criterion_main};
use outcrop_ui::{Screen, ScreenCtx, ScreenStack, gallery::Gallery};

fn measure(c: &mut Criterion, name: &str, screen: impl Screen + 'static) {
    let mut ui = ui((2560, 1440));
    let mut stack = ScreenStack::new();
    stack.push(screen);
    run(&mut stack, &mut ui);
    let quads = ui.draw_list().quads().len();
    eprintln!("{name}: {quads} quads at scale {}", ui.draw_list().scale());
    let mut ctx = ScreenCtx::default();
    let mut frame = 0;
    c.bench_function(name, |b| {
        b.iter(|| {
            // The focus moves in every frame, which is more than a player does.
            frame += 1;
            ui.push(if frame / 8 % 2 == 0 { DOWN } else { UP });
            stack.frame(&mut ui, &mut ctx);
            black_box(ui.draw_list().quads().len())
        });
    });
}

fn screens(c: &mut Criterion) {
    measure(c, "gallery", Gallery::new(vec![common::ICON; 14]));
    measure(c, "full", Full::default());
}

criterion_group!(benches, screens);
criterion_main!(benches);
