//! What the developer overlay says about the world.

use std::fmt::Write as _;

use outcrop_client::{Action, Client, Controls, ViewDistance};
use outcrop_render::TerrainStats;
use outcrop_sim::TickStats;
use outcrop_types::ColumnPos;

/// Seconds between two looks at the memory, which is a system call.
const MEMORY_INTERVAL: f64 = 0.5;

pub struct Overlay {
    pub visible: bool,
    /// Written anew each frame, in the same memory.
    text: String,
    /// Columns in a full view.
    columns: usize,
    memory: Option<usize>,
    until_memory: f64,
    keys: Keys,
}

/// What the overlay says of the keys, as they are bound.
struct Keys {
    walking: String,
    flying: String,
    /// What goes for both.
    rest: String,
}

impl Keys {
    fn new(controls: &Controls) -> Self {
        use Action as A;
        let bindings = controls.bindings().buttons;
        let labels = |action| {
            let bound = bindings.iter().filter(move |(_, of)| *of == action);
            bound.map(|(button, _)| button.label())
        };
        // The shortest of them: `W` before `Up`, and `O` before the `F3` that macOS keeps.
        let key = |action| labels(action).min_by_key(String::len);
        let moves = [A::MoveForward, A::MoveLeft, A::MoveBack, A::MoveRight];
        let moves: Vec<_> = moves.into_iter().filter_map(key).collect();
        // `WASD`, but `Up/Left/Down/Right`.
        let short = moves.iter().all(|name| name.chars().count() == 1);
        let moves = moves.join(if short { "" } else { "/" });
        // Leaves out what has no key.
        let list = |parts: &[(Option<String>, &str, &str)], between: &str| {
            let parts = parts.iter().filter_map(|(key, joint, what)| {
                key.as_ref().map(|key| format!("{key}{joint}{what}"))
            });
            parts.collect::<Vec<_>>().join(between)
        };
        let walking = list(
            &[
                (key(A::Jump), " ", "jump"),
                (key(A::Sneak), " ", "sneak"),
                (key(A::Sprint), " ", "sprint"),
            ],
            ", ",
        );
        let flying = list(
            &[
                (key(A::Rise), " ", "up"),
                (key(A::Sink), " ", "down"),
                (key(A::Sprint), " ", "fast"),
            ],
            ", ",
        );
        let slots = key(A::Slot1).zip(key(A::Slot9));
        let slots = slots.map(|(first, last)| format!("{first}-{last}"));
        // The wheel is one thing, whichever way it turns.
        let next = labels(A::NextBlock)
            .next()
            .map(|name| match name.starts_with("Wheel") {
                true => "wheel".into(),
                false => name,
            });
        let slots = [slots, next].into_iter().flatten().collect::<Vec<_>>();
        let slots = (!slots.is_empty()).then(|| slots.join(", "));
        let hands = list(
            &[
                (slots, ": ", "slot"),
                (key(A::Inventory), ": ", "inventory"),
                (key(A::Drop), ": ", "throw"),
                (key(A::ToggleFlying), ": ", "fly"),
            ],
            "  ",
        );
        let others = list(
            &[
                // No key of the menus is anybody's to change.
                (Some("Esc".into()), ": ", "menu"),
                (key(A::ToggleOverlay), ": ", "hide this"),
                (key(A::CullingView), ": ", "culling view"),
                (key(A::NextTimeOfDay), ": ", "later"),
            ],
            "  ",
        );
        Self {
            walking: format!("on foot: {moves}, {walking}"),
            flying: format!("flying: {moves}, {flying}"),
            rest: format!("{hands}\n{others}"),
        }
    }
}

/// The resident memory of this process, in bytes. On macOS that leaves out what the GPU uses,
/// which is most of it: `footprint` shows all.
pub fn memory() -> Option<usize> {
    memory_stats::memory_stats().map(|stats| stats.physical_mem)
}

impl Overlay {
    pub fn new(view: ViewDistance) -> Self {
        Self {
            visible: false,
            text: String::new(),
            columns: view.sent(ColumnPos::default()).count(),
            memory: None,
            until_memory: 0.0,
            keys: Keys::new(&Controls::default()),
        }
    }

    pub fn set_controls(&mut self, controls: &Controls) {
        self.keys = Keys::new(controls);
    }

    /// How far the player sees now.
    pub fn set_view(&mut self, view: ViewDistance) {
        self.columns = view.sent(ColumnPos::default()).count();
    }

    pub fn describe(
        &mut self,
        client: &Client,
        terrain: &TerrainStats,
        tick: TickStats,
        dt: f64,
    ) -> &str {
        self.until_memory -= dt;
        if self.until_memory <= 0.0 {
            self.until_memory = MEMORY_INTERVAL;
            self.memory = memory();
        }
        self.text.clear();
        // Writing to a string cannot fail.
        let _ = self.write(client, terrain, tick);
        &self.text
    }

    fn write(
        &mut self,
        client: &Client,
        terrain: &TerrainStats,
        tick: TickStats,
    ) -> std::fmt::Result {
        let text = &mut self.text;
        let player = &client.player;
        let world = client.world.stats();
        let position = player.position;
        writeln!(
            text,
            "position  {:.1} {:.1} {:.1}",
            position.x, position.y, position.z
        )?;
        writeln!(
            text,
            "looking   {:.0} {:.0}  at {:.0} blocks/s",
            player.yaw.to_degrees(),
            player.pitch.to_degrees(),
            player.velocity.length()
        )?;
        writeln!(
            text,
            "columns   {} here, {} needed",
            world.columns, self.columns
        )?;
        writeln!(
            text,
            "to mesh   {} + {} running",
            world.queued, world.meshing
        )?;
        writeln!(
            text,
            "to upload {}, {} KB sent",
            terrain.waiting,
            terrain.uploaded >> 10
        )?;
        writeln!(
            text,
            "quads     {} k of {} k",
            terrain.drawn_quads / 1000,
            terrain.quads / 1000
        )?;
        writeln!(
            text,
            "draws     {} for {} sections",
            terrain.draws, terrain.visible_sections
        )?;
        // Steady while the walk rests, rather than jumping between a count and nothing.
        match terrain.resting {
            Some(found) => writeln!(text, "culled    walk resting, it found {found}")?,
            None => writeln!(
                text,
                "culled    {} sections ({:?})",
                terrain.culled_sections, terrain.culling
            )?,
        }
        let time = client.time();
        writeln!(
            text,
            "time      day {}, tick {}",
            time.day(),
            time.tick_of_day()
        )?;
        if let Some(memory) = self.memory {
            writeln!(text, "memory    {} MB resident", memory >> 20)?;
        }
        let ms = |time: std::time::Duration| time.as_secs_f64() * 1.0e3;
        writeln!(
            text,
            "tick      {:.2} ms, worst {:.2}, {} lost",
            ms(tick.p50),
            ms(tick.max),
            tick.dropped
        )?;
        // Short, and no empty line before them, or the whole would reach down to the hotbar in a
        // window of 720 lines.
        let movement = if player.is_flying() {
            &self.keys.flying
        } else {
            &self.keys.walking
        };
        write!(text, "{movement}\n{}", self.keys.rest)
    }
}

#[cfg(test)]
mod tests {
    use outcrop_client::Button;
    use winit::keyboard::KeyCode;

    use super::*;

    #[test]
    fn the_keys_are_named_as_they_are_bound() {
        let usual = Keys::new(&Controls::default());
        assert_eq!(
            usual.walking,
            "on foot: WASD, Space jump, Left Ctrl sneak, Left Shift sprint"
        );
        assert_eq!(
            usual.rest,
            "1-9, wheel: slot  E: inventory  Q: throw  F: fly\n\
             Esc: menu  O: hide this  V: culling view  T: later"
        );
        let mut controls = Controls::default();
        controls.bind(Action::Inventory, Button::Key(KeyCode::Tab));
        controls.bind(Action::Jump, Button::Key(KeyCode::KeyQ));
        let rest = Keys::new(&controls).rest;
        // Q is taken, so nothing throws, and the overlay does not say that something does.
        assert!(rest.contains("Tab: inventory  F: fly"), "{rest}");
    }
}
