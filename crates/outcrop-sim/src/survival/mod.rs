//! Health, hunger, death and the game mode.
//!
//! All of it is the server's: what hurts follows from where it has the players, which is where
//! their accepted moves have taken them, and they are told how they are. In creative mode
//! nothing here happens, and nothing happens to a player before their client says that it shows
//! the world.
//!
//! [`silence`] comes before all that reads what players say. Later in the tick come [`live`],
//! which gathers what hurts, then [`damage::apply`], which does it, then [`fates`], which sees to
//! the dead and tells everyone how they are.

mod damage;
mod needs;
mod walk;

use bevy_ecs::prelude::*;
use glam::DVec3;
use outcrop_content::{Content, Shape};
use outcrop_physics::{Aabb, Body, EYE_HEIGHT, REACH, Voxels, boxes_of, collides, distance_to};
use outcrop_protocol::{ClientMsg, MAX_HEALTH, PlayerVitals, ServerMsg};
use outcrop_types::{BlockPos, BlockState, GameMode, MAX_Y, MIN_Y, TICKS_PER_SECOND};
use outcrop_world::fluid_surface;

use crate::chunks::Chunks;
use crate::edit::Editor;
use crate::inventory::{Carrier, Container, SLOTS, Viewing};
use crate::persistence::WorldInfo;
use crate::player_move::{Blocks, Steps};
use crate::session::{Client, Pose};
use crate::view::View;

pub use damage::DamageSource;
pub(crate) use damage::{Harm, Health, apply};
use needs::Around;
pub(crate) use needs::Needs;
use walk::Effort;
pub(crate) use walk::Walk;

/// What a body that touches a block is taken to reach beyond its own box: collision stops it
/// just short of what it stands on or walks into.
const TOUCH: f64 = 0.02;
/// Health that a tick below the world takes.
const VOID_DAMAGE: u8 = 4;
/// How long a client may take to show the world before what is there counts, whatever it says.
const PATIENCE: u16 = 30 * TICKS_PER_SECOND as u16;
/// The longest fall that is taken from a save: from the top of the world to its bottom.
const MOST_FALLEN: f64 = (MAX_Y - MIN_Y) as f64;

/// Marks a player who has died and not yet begun again. They do not move and take nothing.
#[derive(Component)]
pub(crate) struct Dead;

/// Marks a player who cannot see the world yet, with the ticks that they are still waited for.
#[derive(Component)]
pub(crate) struct Unready(u16);

/// What is saved of a player's body.
pub(crate) type Living = (&'static Health, &'static Needs, &'static Steps);

pub(crate) fn saved(
    (health, needs, steps): (&Health, &Needs, &Steps),
    pose: &Pose,
) -> PlayerVitals {
    let mut saved = PlayerVitals {
        health: health.points,
        fallen: steps.walk.fallen(pose.position.y) as f32,
        ..PlayerVitals::default()
    };
    needs.save(&mut saved);
    saved
}

/// The body of a player who joins, from what was saved. One who left dead begins again.
pub(crate) fn join(
    saved: Option<PlayerVitals>,
    pose: &Pose,
    steps: &mut Steps,
) -> (Health, Needs, Unready) {
    let saved = saved.filter(|saved| saved.health > 0).unwrap_or_default();
    let fallen = f64::from(saved.fallen);
    if fallen.is_finite() {
        steps
            .walk
            .resume_fall(pose.position.y, fallen.min(MOST_FALLEN));
    }
    let health = Health::new(saved.health, MAX_HEALTH);
    (health, Needs::new(&saved), Unready(PATIENCE))
}

/// The dead can ask to begin again, and nothing else. What their client has shown already is
/// answered, so that it takes it back.
pub(crate) fn silence(
    mut players: Query<(&mut Client, &Pose, &mut Editor, &mut Carrier), With<Dead>>,
) {
    for (mut client, pose, mut editor, mut carrier) in &mut players {
        let eyes = pose.position + DVec3::Y * EYE_HEIGHT;
        // As far as a client can have shown anything. Positions beyond are made up.
        let near = |pos| distance_to(eyes, pos) <= REACH + 1.0;
        let mut inbox = std::mem::take(&mut client.inbox);
        inbox.retain(|msg| {
            match *msg {
                // These are of the connection, and do nothing in the world.
                ClientMsg::Respawn | ClientMsg::Ready | ClientMsg::SetViewDistance(_) => {
                    return true;
                }
                ClientMsg::BreakBlock { seq, pos } => {
                    editor.answer(seq, false);
                    // The client has counted the wear of its tool.
                    carrier.answer(seq);
                    if near(pos) {
                        editor.doubt(pos);
                    }
                }
                ClientMsg::PlaceBlock {
                    seq, against, face, ..
                } => {
                    editor.answer(seq, false);
                    carrier.answer(seq);
                    if near(against) {
                        editor.doubt(against);
                        editor.doubt(against.step(face));
                    }
                }
                ClientMsg::InventoryAction { seq, .. } | ClientMsg::Eat { seq } => {
                    carrier.answer(seq);
                }
                // If this does not fit, the next choice of theirs sets it right.
                ClientMsg::HeldSlot(_) => {
                    let _ = client.send(ServerMsg::HeldSlot(carrier.inventory.held_slot()));
                }
                _ => {}
            }
            false
        });
        client.inbox = inbox;
    }
}

fn requested_mode(msg: &ClientMsg) -> Option<GameMode> {
    match *msg {
        ClientMsg::RequestGameMode(mode) => Some(mode),
        _ => None,
    }
}

/// Everything about a player that living changes.
type Alive = (
    Entity,
    &'static mut Client,
    &'static mut Pose,
    &'static mut Steps,
    &'static mut Editor,
    // Gone in the tick in which they leave.
    Option<&'static View>,
    &'static mut Health,
    &'static mut Needs,
    Option<&'static mut Unready>,
    Has<Dead>,
);

/// Changes the mode if someone asks, lets the dead begin again, and finds out what hunger and
/// the surroundings do to the living.
pub(crate) fn live(
    mut commands: Commands,
    mut players: Query<Alive>,
    mut info: ResMut<WorldInfo>,
    mut harm: ResMut<Harm>,
    chunks: Res<Chunks>,
    content: Res<Blocks>,
) {
    let content = &*content.0;
    // Who may ask is for the server that others can reach to say. The one player of a world may.
    let asked = (players.iter())
        .flat_map(|(_, client, ..)| client.inbox.iter().filter_map(requested_mode))
        .last()
        .filter(|&mode| mode != info.0.game_mode);
    if let Some(mode) = asked {
        info.0.game_mode = mode;
        for (_, mut client, mut pose, mut steps, _, _, _, mut needs, _, _) in &mut players {
            // If this does not fit, their flight is refused and they are put back.
            let _ = client.send(ServerMsg::GameModeChanged(mode));
            if mode != GameMode::Creative {
                // Whoever flies has to come down from here, and may be in the middle of a rock.
                pose.flying = false;
                *steps = Steps::default();
                needs.settle = true;
            }
        }
    }
    let creative = info.0.game_mode == GameMode::Creative;

    for player in &mut players {
        let (
            entity,
            mut client,
            mut pose,
            mut steps,
            mut editor,
            view,
            mut health,
            mut needs,
            unready,
            dead,
        ) = player;
        if dead {
            steps.walk.effort = Effort::default();
            if (client.inbox.iter()).any(|msg| matches!(msg, ClientMsg::Respawn)) {
                *health = Health::new(MAX_HEALTH, MAX_HEALTH);
                // Or one who never needs to be told again would think they are still dead.
                let told = needs.told;
                *needs = Needs::new(&PlayerVitals::default());
                needs.told = told;
                *pose = Pose {
                    position: info.0.spawn,
                    yaw: 0.0,
                    pitch: 0.0,
                    flying: false,
                };
                *steps = Steps::default();
                // Not a new one: answers may be waiting.
                editor.moved(pose.position, &pose);
                commands
                    .entity(entity)
                    .remove::<Dead>()
                    .insert(Unready(PATIENCE));
                teleport(&mut client, &pose);
            }
            continue;
        }
        let Some(view) = view else {
            // Gone, but what their last moves came to still counts.
            if !creative && steps.walk.effort.fallen > 0 {
                commands.entity(entity).remove::<Unready>();
                let amount = u8::try_from(steps.walk.effort.fallen).unwrap_or(u8::MAX);
                harm.damage(entity, amount, DamageSource::Fall);
            }
            continue;
        };
        // Nothing happens to them where their client does not have the world yet: they cannot
        // do anything about it.
        if !view.has(BlockPos::containing(pose.position).column()) {
            continue;
        }
        if needs.settle {
            needs.settle = false;
            if !creative {
                match settle(&chunks, content, &pose) {
                    Settled::Free => {}
                    Settled::Moved(to) => {
                        pose.position = to;
                        steps.walk.forget_fall();
                        editor.moved(to, &pose);
                        teleport(&mut client, &pose);
                    }
                    // Something next to them is not loaded. Look again.
                    Settled::Unknown => needs.settle = true,
                }
            }
        }
        // Whatever the mode, which may change.
        let mut waiting = false;
        if let Some(mut unready) = unready {
            waiting =
                unready.0 > 0 && !(client.inbox.iter()).any(|msg| matches!(msg, ClientMsg::Ready));
            if waiting {
                unready.0 -= 1;
            } else {
                commands.entity(entity).remove::<Unready>();
            }
        }
        if creative {
            steps.walk.forget_fall();
            steps.walk.effort = Effort::default();
            continue;
        }
        if waiting {
            // What their moves come to waits for them.
            continue;
        }
        health.rest();
        let effort = std::mem::take(&mut steps.walk.effort);
        let around = around(&chunks, content, &pose);
        let rules = content.food.hunger();
        needs.live(&effort, around, &mut health, rules, |amount, source| {
            harm.damage(entity, amount, source);
        });
        if pose.position.y < f64::from(MIN_Y) {
            harm.damage(entity, VOID_DAMAGE, DamageSource::Void);
        }
    }
}

fn teleport(client: &mut Client, pose: &Pose) {
    // If this does not fit, their next move is refused and they are put where they belong.
    let _ = client.send(ServerMsg::Teleported {
        position: pose.position,
        yaw: pose.yaw,
        pitch: pose.pitch,
    });
}

fn state_at(chunks: &Chunks, pos: BlockPos) -> Option<BlockState> {
    if !pos.in_world() {
        return None;
    }
    Some(chunks.get(pos.column())?.get(pos))
}

/// The blocks that a box reaches into.
fn cells(area: Aabb) -> impl Iterator<Item = BlockPos> {
    let range = |axis: usize| area.min[axis].floor() as i32..=area.max[axis].floor() as i32;
    let (xs, ys, zs) = (range(0), range(1), range(2));
    ys.flat_map(move |y| {
        let xs = xs.clone();
        zs.clone()
            .flat_map(move |z| xs.clone().map(move |x| BlockPos::new(x, y, z)))
    })
}

fn around(chunks: &Chunks, content: &Content, pose: &Pose) -> Around {
    let blocks = &content.blocks;
    let body = Body::PLAYER.bounds(pose.position);
    let reach = Aabb::new(body.min - TOUCH, body.max + TOUCH);
    let mut around = Around::default();
    for pos in cells(reach) {
        let Some(state) = state_at(chunks, pos) else {
            continue;
        };
        if state.is_air() {
            continue;
        }
        let props = blocks.props(state);
        let fluid = props.shape == Shape::Fluid;
        let block = Aabb::new(pos.min_corner(), pos.min_corner() + DVec3::ONE);
        let hurt = blocks.hurts(state);
        // In it, or against it: a fluid is only where it is.
        let touches = if fluid || boxes_of(props).is_empty() {
            body.overlaps(&block)
        } else {
            (boxes_of(props).iter()).any(|part| reach.overlaps(&part.translated(pos.min_corner())))
        };
        if !touches {
            continue;
        }
        if let Some(hurt) = hurt {
            around.touch = around.touch.max(hurt.damage);
            around.burns = around.burns.max(hurt.burns);
        }
        around.wet |= fluid && hurt.is_none_or(|hurt| hurt.burns == 0);
    }
    // Below the surface as the camera has it, which slopes where the fluid flows.
    let eyes = pose.position + DVec3::Y * EYE_HEIGHT;
    around.under = fluid_surface(blocks, eyes, 0.0, |pos| state_at(chunks, pos)).is_some();
    around
}

enum Settled {
    /// They are in nothing solid.
    Free,
    /// The nearest free place above them.
    Moved(DVec3),
    Unknown,
}

/// Where a player who may be inside something solid can stand instead.
fn settle(chunks: &Chunks, content: &Content, pose: &Pose) -> Settled {
    let world = Voxels::new(&content.blocks, |pos| {
        chunks.get(pos.column()).map(|column| column.get(pos))
    });
    let free = |at: DVec3| !collides(&world, &Body::PLAYER.bounds(at));
    let position = pose.position;
    // Below the world all is solid, and what is there takes its course.
    if position.y < f64::from(MIN_Y) || free(position) {
        return Settled::Free;
    }
    let from = position.y.floor() as i32 + 1;
    (from..=MAX_Y)
        .map(|y| position.with_y(f64::from(y)))
        .find(|&at| free(at))
        .map_or(Settled::Unknown, Settled::Moved)
}

/// Everything about a player that dying changes, and what they are told of themselves.
type Fate = (
    Entity,
    &'static mut Client,
    &'static Pose,
    &'static Health,
    &'static mut Needs,
    &'static mut Carrier,
    &'static mut Viewing,
    &'static mut Editor,
    Has<Dead>,
);

/// Lets those whose health is gone die, and tells everyone what has changed about them. In
/// creative mode there is nothing to tell, except to those who have heard of it before.
pub(crate) fn fates(
    mut commands: Commands,
    mut players: Query<Fate>,
    mut chunks: ResMut<Chunks>,
    info: Res<WorldInfo>,
) {
    let creative = info.0.game_mode == GameMode::Creative;
    for player in &mut players {
        let (
            entity,
            mut client,
            pose,
            health,
            mut needs,
            mut carrier,
            mut viewing,
            mut editor,
            dead,
        ) = player;
        if !health.is_alive() && !dead {
            commands.entity(entity).insert(Dead);
            viewing.close();
            // What they were digging, others no longer see cracking.
            editor.dig.stop();
            needs.put_out();
            drop_everything(&mut carrier, &mut chunks, pose);
        }
        let now = needs.vitals(health.points);
        let news = needs.told != Some(now) && (!creative || needs.told.is_some());
        if news && client.send(ServerMsg::Vitals(now)).is_ok() {
            needs.told = Some(now);
        }
    }
}

/// Throws all that a player has on the ground about them. What cannot go there stays with them,
/// as does everything below the world, where it would be lost.
fn drop_everything(carrier: &mut Carrier, chunks: &mut Chunks, pose: &Pose) {
    if pose.position.y < f64::from(MIN_Y) {
        return;
    }
    let mut thrown = 0;
    // Down and a little to the side, each another way, so that they lie around the spot.
    let mut throw = |stack| {
        thrown += 1;
        let scattered = Pose {
            yaw: thrown as f32 * 2.4,
            pitch: -1.2,
            ..*pose
        };
        chunks.throw(stack, &scattered)
    };
    let inventory = &mut carrier.inventory;
    for slot in 0..SLOTS {
        if let Some(stack) = inventory.get(slot) {
            inventory.set(slot, throw(stack));
        }
    }
    if let Some(stack) = inventory.cursor() {
        inventory.set_cursor(throw(stack));
    }
}

/// Eats one of what the player holds, if that can be eaten and they may. The client already
/// shows one less, so it is answered whatever comes of it.
pub(crate) fn eat(
    seq: u32,
    carrier: &mut Carrier,
    needs: &mut Needs,
    creative: bool,
    content: &Content,
) {
    carrier.answer(seq);
    if creative || !needs.may_eat() {
        return;
    }
    let Some(held) = carrier.inventory.held() else {
        return;
    };
    let Some(food) = content.food.get(held.item) else {
        return;
    };
    let slot = carrier.inventory.held_slot();
    if carrier.inventory.use_one(slot, held.item) {
        needs.eat(food);
    }
}
