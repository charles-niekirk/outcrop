//! Falling, dying and beginning again, as the player sees it.

use outcrop_protocol::{MAX_HEALTH, Vitals};

use super::*;

/// The frames of this much time, at about the pace of the server, which must not be hurried.
fn pass(game: &mut Harness, seconds: f64) {
    let started = Instant::now();
    while started.elapsed().as_secs_f64() < seconds {
        game.frame();
        std::thread::sleep(Duration::from_millis(33));
    }
}

/// Flies this high up in a creative world, and lets go of the world's mercy.
fn drop_from(game: &mut Harness, height: f64) {
    let client = |game: &mut Harness, mode| {
        let client = game.shell.running.as_mut().unwrap().game.client_mut();
        assert!(client.request_game_mode(mode).unwrap());
    };
    client(game, GameMode::Creative);
    game.until("creative", |shell| {
        shell
            .running
            .as_ref()
            .unwrap()
            .game
            .client()
            .items()
            .is_creative()
    });
    (game.shell.running.as_mut().unwrap().game.client_mut())
        .player
        .set_flying(true);
    let y = |shell: &Shell| {
        let client = shell.running.as_ref().unwrap().game.client();
        client.player.position.y
    };
    let top = y(&game.shell) + height;
    game.shell.key(KeyCode::Space, true, false, None);
    game.until("the height", |shell| {
        std::thread::sleep(Duration::from_millis(33));
        y(shell) > top
    });
    game.shell.key(KeyCode::Space, false, false, None);
    pass(game, 0.3);
    client(game, GameMode::Survival);
}

fn health(shell: &Shell) -> Option<u8> {
    let client = shell.running.as_ref()?.game.client();
    client.vitals().map(|vitals| vitals.health)
}

#[test]
fn a_fall_hurts_and_a_worse_one_is_fatal_until_the_player_begins_again() {
    let Some(gpu) = testing::gpu() else { return };
    let sizes: &[(u32, u32)] = match std::env::var_os("OUTCROP_SHOTS") {
        Some(_) => &[(1280, 720), (2560, 1440)],
        None => &[SIZE],
    };
    for &size in sizes {
        let data = tempfile::tempdir().unwrap();
        short_sighted(data.path());
        let mut game = Harness::new(&gpu, data.path(), size);
        game.menu(1);
        game.choose(0);
        game.menu(2);
        game.choose(0);
        game.menu(3);
        // The same world every time, then on to the mode, and past "Cancel" to "Create".
        game.choose(1);
        game.type_text("12345");
        game.press(KeyCode::Enter);
        game.choose(1);
        game.choose(2);
        game.playing();
        let shown = |game: &mut Harness| {
            (game.shell.running.as_mut().unwrap().game).show_overlay(false);
            game.frame();
        };
        game.until("the first word", |shell| health(shell) == Some(MAX_HEALTH));
        shown(&mut game);
        assert!(game.shell.hud.vitals.is_some());
        let spawn = game.game().client().player.position;

        drop_from(&mut game, 10.0);
        game.until("the landing", |shell| {
            health(shell).is_some_and(|health| health < MAX_HEALTH)
        });
        assert!(health(&game.shell).unwrap() > 0, "hurt and not dead");
        pass(&mut game, 0.2);
        game.shot("pr-406-hud-after-a-fall");

        drop_from(&mut game, 40.0);
        game.until("the death screen", |shell| {
            health(shell) == Some(0) && shell.screens.len() == 1
        });
        assert!(!game.shell.wants_mouse());
        pass(&mut game, 0.5);
        game.shot("pr-406-death");
        // Escape does not make it go away.
        game.press(KeyCode::Escape);
        assert_eq!(game.shell.screens.len(), 1);
        assert_eq!(game.shell.state, State::Playing);

        game.choose(0);
        game.until("a new beginning", |shell| {
            health(shell) == Some(MAX_HEALTH)
                && shell.state == State::Playing
                && shell.screens.is_empty()
        });
        assert!(game.shell.wants_mouse());
        let position = game.game().client().player.position;
        assert!((position - spawn).length() < 3.0, "{position} {spawn}");
        game.close();
    }
}

/// The bars alone, with something of everything gone.
fn bars(gpu: &Gpu, art: &Art, size: (u32, u32), vitals: Vitals) -> outcrop_render::Image {
    let packs = assets::packs(None).unwrap();
    let mut ui = Ui::new(art, Lang::load(&packs, "en").unwrap());
    let mut hud = Hud::default();
    hud.vitals = Some(vitals);
    hud.eating = Some(0.6);
    ui.resize(size, None);
    ScreenStack::new().frame(&mut ui, &mut ScreenCtx::default());
    hud.draw(&mut ui);
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, size);
    let mut pass = UiPass::new(&renderer.setup(), art);
    pass.show(ui.draw_list());
    renderer.add(pass);
    let mut input = FrameInput::new(Camera {
        position: glam::DVec3::ZERO,
        yaw: 0.0,
        pitch: 0.0,
        fov_y: 1.0,
        aspect: renderer.aspect(),
    });
    input.fog.colour = glam::Vec3::new(0.25, 0.42, 0.62);
    let target = Offscreen::new(gpu, size.0, size.1);
    renderer.render(target.view(), &input);
    target.read(gpu).unwrap()
}

#[test]
fn the_bars_look_as_they_did() {
    let Some(gpu) = testing::gpu() else { return };
    let art = Art::load(&assets::packs(None).unwrap()).unwrap();
    let low = Vitals {
        health: 7,
        food: 13,
        air: 9,
        burning: false,
    };
    let image = bars(&gpu, &art, SIZE, low);
    testing::assert_golden("hud_vitals", &image, testing::Tolerance::default());
    let Some(folder) = std::env::var_os("OUTCROP_SHOTS").map(PathBuf::from) else {
        return;
    };
    let burning = Vitals {
        burning: true,
        air: 20,
        ..low
    };
    for size in [(1280, 720), (2560, 1440)] {
        for (name, vitals) in [("low", low), ("burning", burning)] {
            let image = bars(&gpu, &art, size, vitals);
            let file = format!("pr-406-bars-{name}-{}x{}.png", size.0, size.1);
            image.save_png(folder.join(file)).unwrap();
        }
    }
}
