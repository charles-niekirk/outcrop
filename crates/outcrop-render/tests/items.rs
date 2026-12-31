//! Items: their icons, and how they lie on the ground.

mod common;

use glam::DVec3;
use outcrop_content::Content;
use outcrop_render::{
    FrameInput, Gpu, Image, Items, LyingItem, Offscreen, Renderer, Terrain, UiPass,
    testing::{self, Tolerance},
};
use outcrop_types::{BlockPos, BlockState, ItemId, SectionPos};
use outcrop_ui::{
    Anchor, Art, Lang, Screen, ScreenAction, ScreenCtx, ScreenStack, Slot, Ui, Width, scale_for,
};
use outcrop_world::Light;

use common::{base_content, camera, draw, mesh_of, packs, state, terrain};

/// With terrain and items.
fn renderer(gpu: &Gpu, content: &Content, size: (u32, u32)) -> Renderer {
    let mut renderer = Renderer::new(gpu, Offscreen::FORMAT, size);
    let terrain = Terrain::new(&renderer.setup(), content, &packs()).expect("textures load");
    let items = terrain
        .items(&renderer.setup(), content, &packs())
        .expect("pictures load");
    renderer.add(terrain);
    renderer.add(items);
    renderer
}

fn items(renderer: &mut Renderer) -> &mut Items {
    renderer.pass_mut().expect("there are items")
}

/// Slots in rows of ten.
struct Sheet(Vec<Slot>);

impl Screen for Sheet {
    fn ui(&mut self, ui: &mut Ui, _: &mut ScreenCtx) -> ScreenAction {
        ui.panel(Anchor::Center, 256, |ui| {
            for (row, slots) in self.0.chunks(10).enumerate() {
                ui.row(&[Width::Px(20); 10], |ui| {
                    for (i, slot) in slots.iter().enumerate() {
                        ui.slot(row * 10 + i, slot);
                    }
                });
            }
        });
        ScreenAction::Stay
    }
}

/// The icons of these in slots.
fn sheet(gpu: &Gpu, content: &Content, size: (u32, u32), shown: &[ItemId]) -> Image {
    let mut renderer = renderer(gpu, content, size);
    let scale = scale_for(size, None);
    let (view, icons) = items(&mut renderer).icons(gpu, scale);
    let art = Art::load(&packs()).unwrap();
    let mut pass = UiPass::new(&renderer.setup(), &art);
    pass.set_icons(&gpu.device, &view);
    let slots = shown.iter().zip(1..).map(|(item, count)| Slot {
        icon: icons.get(*item),
        count,
        selected: count == 3,
        wear: 0,
    });
    let mut ui = Ui::new(&art, Lang::load(&packs(), "en").unwrap());
    let mut screens = ScreenStack::new();
    screens.push(Sheet(slots.collect()));
    let mut ctx = ScreenCtx::default();
    ui.resize(size, None);
    screens.frame(&mut ui, &mut ctx);
    pass.show(ui.draw_list());
    renderer.add(pass);
    let frame = FrameInput::new(camera(DVec3::ZERO, 0.0, 80.0, size));
    draw(gpu, &mut renderer, size, &frame)
}

const ICONS: [&str; 20] = [
    // Cubes: plain, tinted, with holes, with a front, and two that are seen through.
    "stone",
    "grass_block",
    "leaves",
    "furnace",
    "glass",
    "ice",
    // Other shapes, the last of them small.
    "cobble_slab",
    "cobble_stairs",
    "torch",
    // Cut out of the textures of blocks.
    "grass_tuft",
    "emberbell",
    "moonpetal",
    // And out of their own.
    "stick",
    "coal",
    "raw_gold",
    "iron_ingot",
    "starstone",
    "berries",
    "wood_pickaxe",
    "starstone_axe",
];

/// Twenty icons, as large as they are in a usual window.
#[test]
fn icons_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let shown = ICONS.map(|name| {
        content
            .items
            .id(name)
            .unwrap_or_else(|| panic!("no {name}"))
    });
    let image = sheet(&gpu, &content, (1280, 720), &shown);
    testing::assert_golden("item_icons", &image, Tolerance::default());
}

/// The same item has the same place on the sheet at each scale, and what is none has no place.
#[test]
fn every_item_has_an_icon_at_every_scale() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let mut renderer = renderer(&gpu, &content, (64, 64));
    let count = content.items.len() as u16;
    for scale in 1..=6 {
        let (_, icons) = items(&mut renderer).icons(&gpu, scale);
        let mut seen = std::collections::HashSet::new();
        for item in (0..count).map(ItemId) {
            let icon = icons.get(item).expect("every item has one");
            assert_eq!((u32::from(icon.w), icon.w), (16 * scale, icon.h));
            assert!(seen.insert((icon.x, icon.y)));
        }
        assert_eq!(icons.get(ItemId(count)), None);
    }
}

/// One item of each kind on a floor, in front of a wall that is half in the dark.
#[test]
fn lying_items_match_golden() {
    let Some(gpu) = testing::gpu() else { return };
    let content = base_content();
    let size = (960, 540);
    let mut renderer = renderer(&gpu, &content, size);
    let stone = state(&content.blocks, "stone");
    let pos = SectionPos::new(0, 0, 0);
    let mesh = mesh_of(&content.blocks, pos, |BlockPos { x, y, z }| {
        let is_rock = y == 0 || z == 3 && y < 4;
        let light = if x < 8 {
            Light::new(15, 0)
        } else {
            Light::new(4, 9)
        };
        (if is_rock { stone } else { BlockState::AIR }, light)
    });
    terrain(&mut renderer).upload(pos, &mesh);
    let lying = (ICONS.iter().zip(0_u8..)).map(|(name, i)| LyingItem {
        item: content.items.id(name).unwrap(),
        count: [1, 5, 64][usize::from(i % 3)],
        position: DVec3::new(
            5.6 + f64::from(i % 7) * 0.8,
            1.0,
            4.7 + f64::from(i / 7) * 0.9,
        ),
        turn: f32::from(i) * 0.7,
        light: if i % 7 < 3 { (15, 0) } else { (4, 9) },
    });
    // What is no item, or far away, does no harm.
    let strange = LyingItem {
        item: ItemId(9999),
        count: 1,
        position: DVec3::new(8.0, 1.0, 6.0),
        turn: 0.0,
        light: (15, 0),
    };
    let far = LyingItem {
        item: ItemId(0),
        position: DVec3::new(1.0e9, 1.0e9, -1.0e9),
        ..strange
    };
    items(&mut renderer).show(lying.chain([strange, far]));
    let frame = FrameInput::new(camera(DVec3::new(8.0, 3.4, 9.6), 0.0, -34.0, size));
    let image = draw(&gpu, &mut renderer, size, &frame);
    testing::assert_golden("items_lying", &image, Tolerance::default());

    items(&mut renderer).show([strange, far]);
    let without = draw(&gpu, &mut renderer, size, &frame);
    items(&mut renderer).show([]);
    assert!(without.rgba == draw(&gpu, &mut renderer, size, &frame).rgba);
}
