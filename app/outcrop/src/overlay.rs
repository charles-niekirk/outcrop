//! What the developer overlay says about the world.

use std::fmt::Write as _;

use outcrop_client::{Client, ViewDistance};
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
        }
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
        let items = client.items();
        writeln!(
            text,
            "holding   {} of {}  (slot {})",
            items.held().map_or(0, |held| held.count.get()),
            client.held().unwrap_or("nothing"),
            items.own().held_slot() + 1,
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
        write!(
            text,
            "\n{}\nleft: break  right: place  wheel, X, C: which block\n\
             F: fly or walk  click: look  Esc: menu\nO: hide this  V: culling view  T: later",
            if player.is_flying() {
                "flying: WASD, Space/E up, Ctrl/Q down, Shift fast"
            } else {
                "on foot: WASD, Space jump, Ctrl sneak, Shift sprint"
            }
        )
    }
}
