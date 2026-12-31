//! The server that this process runs for its own player.

use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use anyhow::Result;
use outcrop_protocol::{ClientTransport, ColumnGenerator};
use outcrop_sim::{Server, ServerConfig, ServerHandle, Sim, TickStats};
use outcrop_types::{BlockPos, ColumnPos};
use outcrop_world::Column;

/// How time passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    /// The server runs on its own thread, and frames show what is there by then.
    Live,
    /// Server and client take turns and wait for the job pool. Runs repeat exactly, frame by
    /// frame. For scripts.
    Stepped,
}

pub enum Host {
    Live(ServerHandle),
    Stepped(Box<Stepped>),
}

impl Host {
    pub fn start(mut config: ServerConfig, timing: Timing) -> Result<Self> {
        Ok(match timing {
            Timing::Live => Self::Live(Server::start(config)?),
            Timing::Stepped => {
                let gate = Arc::<RwLock<()>>::default();
                config.generator = Arc::new(Gated {
                    generator: config.generator,
                    gate: Arc::clone(&gate),
                });
                let sim = Sim::new(config)?;
                Self::Stepped(Box::new(Stepped {
                    sim,
                    gate,
                    #[cfg(test)]
                    stalled: false,
                }))
            }
        })
    }

    pub fn connect(&mut self) -> Box<dyn ClientTransport> {
        match self {
            Self::Live(server) => server.connect(),
            Self::Stepped(stepped) => stepped.sim.connect(),
        }
    }

    /// The server of a stepped game, for tests to hear from it what it believes.
    #[cfg(test)]
    pub fn sim(&mut self) -> Option<&mut Sim> {
        match self {
            Self::Live(_) => None,
            Self::Stepped(stepped) => Some(&mut stepped.sim),
        }
    }

    /// Keeps the server of a stepped game from going on, as one that is late does.
    #[cfg(test)]
    pub fn stall(&mut self, stalled: bool) {
        if let Self::Stepped(stepped) = self {
            stepped.stalled = stalled;
        }
    }

    /// A twentieth of a second has passed. A live server has its own clock.
    pub fn tick(&mut self) {
        match self {
            Self::Live(_) => {}
            Self::Stepped(stepped) => stepped.tick(),
        }
    }

    pub fn stats(&mut self) -> TickStats {
        match self {
            Self::Live(server) => server.stats(),
            Self::Stepped(stepped) => stepped.sim.stats(),
        }
    }

    pub fn stop(self) -> Result<()> {
        match self {
            Self::Live(server) => server.stop()?,
            Self::Stepped(stepped) => stepped.sim.stop()?,
        }
        Ok(())
    }
}

/// A server that always finds all the columns and light it asked for in the tick after.
pub struct Stepped {
    sim: Sim,
    /// Held during a tick, so that no column is finished in the very tick that asks for it,
    /// which would depend on how fast the workers are.
    gate: Arc<RwLock<()>>,
    #[cfg(test)]
    stalled: bool,
}

impl Stepped {
    fn tick(&mut self) {
        #[cfg(test)]
        if self.stalled {
            return;
        }
        let closed = self.gate.write().unwrap_or_else(PoisonError::into_inner);
        self.sim.tick();
        drop(closed);
        // Over only when the answers have been sent. Light needs no gate: a tick takes in light
        // before it asks for more.
        while self.sim.is_working() {
            std::thread::sleep(Duration::from_micros(50));
        }
    }
}

/// Generates while its gate is open.
struct Gated {
    generator: Arc<dyn ColumnGenerator>,
    gate: Arc<RwLock<()>>,
}

impl ColumnGenerator for Gated {
    fn generate(&self, pos: ColumnPos) -> Column {
        let _open = self.gate.read().unwrap_or_else(PoisonError::into_inner);
        self.generator.generate(pos)
    }

    fn fill_biomes(&self, column: &mut Column) {
        self.generator.fill_biomes(column);
    }

    fn spawn_point(&self) -> BlockPos {
        self.generator.spawn_point()
    }

    fn version(&self) -> u32 {
        self.generator.version()
    }
}
