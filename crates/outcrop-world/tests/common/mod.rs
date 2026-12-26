//! Small worlds for tests and benchmarks of light, and a slow way to light them.

#![allow(dead_code, reason = "tests and benchmarks use different parts of this")]

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use outcrop_content::{BlockRegistry, Content};
use outcrop_types::{
    BlockPos, BlockState, COLUMN_AREA, ColumnPos, Direction, MAX_Y, SECTION_SIZE,
    SECTIONS_PER_COLUMN,
};
use outcrop_world::{Column, ColumnStage, Light, LightWorld, Section, light_column};

pub fn blocks() -> &'static BlockRegistry {
    static CONTENT: OnceLock<Arc<Content>> = OnceLock::new();
    let load = || {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        Content::load(&[here.join("../../assets/base"), here.join("tests/pack")]).unwrap()
    };
    &CONTENT.get_or_init(load).blocks
}

pub fn state(name: &str) -> BlockState {
    blocks().state(name).unwrap()
}

/// Columns next to each other. Whatever is not here is solid.
#[derive(Clone)]
pub struct Island(pub HashMap<ColumnPos, Column>);

impl LightWorld for Island {
    fn column(&self, pos: ColumnPos) -> Option<&Column> {
        self.0.get(&pos).filter(|c| c.stage == ColumnStage::Lit)
    }

    fn column_mut(&mut self, pos: ColumnPos) -> Option<&mut Column> {
        self.0.get_mut(&pos)
    }
}

pub fn solid_column(pos: ColumnPos) -> Column {
    let mut column = Column::empty(pos);
    column.sections = std::array::from_fn(|_| Arc::new(Section::uniform(state("stone"))));
    column
}

impl Island {
    /// Columns full of air above the lowest `floor` sections.
    pub fn new(columns: impl IntoIterator<Item = ColumnPos>, floor: usize) -> Self {
        let make = |pos| {
            let mut column = Column::empty(pos);
            column.stage = ColumnStage::Features;
            column.sections[..floor].fill(Arc::new(Section::uniform(state("stone"))));
            (pos, column)
        };
        Self(columns.into_iter().map(make).collect())
    }

    pub fn get(&self, pos: BlockPos) -> BlockState {
        let column = self.0.get(&pos.column());
        column.map_or(state("stone"), |column| column.get(pos))
    }

    pub fn set(&mut self, pos: BlockPos, state: BlockState) -> BlockState {
        self.0.get_mut(&pos.column()).unwrap().set(pos, state)
    }

    pub fn around(&self, pos: ColumnPos) -> [Column; 9] {
        std::array::from_fn(|i| {
            let at = pos.offset(i as i32 % 3 - 1, i as i32 / 3 - 1);
            self.0.get(&at).cloned().unwrap_or_else(|| solid_column(at))
        })
    }

    /// Lights one column from nothing.
    pub fn light(&mut self, pos: ColumnPos) {
        let around = self.around(pos);
        let light = light_column(&around.each_ref(), blocks());
        let column = self.0.get_mut(&pos).unwrap();
        column.light = light;
        column.stage = ColumnStage::Lit;
    }

    pub fn light_all(&mut self) {
        let columns: Vec<_> = self.0.keys().copied().collect();
        columns.into_iter().for_each(|pos| self.light(pos));
    }

    /// The light from `bottom` to below `top`, found by letting every source spread until nothing
    /// changes. Looks at one voxel at a time, and sets many of them more than once. What is below
    /// has to be solid, and what is above open sky.
    pub fn slow_light(&self, bottom: i32, top: i32) -> SlowLight {
        let height = (top - bottom) as usize;
        let mut light = SlowLight {
            bottom,
            columns: HashMap::new(),
        };
        let mut waiting = VecDeque::new();
        for (&pos, column) in &self.0 {
            light
                .columns
                .insert(pos, vec![[0; 2]; height * COLUMN_AREA]);
            let origin = pos.section(0).origin();
            for y in bottom..top {
                for z in origin.z..origin.z + SECTION_SIZE {
                    for x in origin.x..origin.x + SECTION_SIZE {
                        let at = BlockPos::new(x, y, z);
                        let props = blocks().props(column.get(at));
                        let sky = match props.light_filter {
                            _ if y != top - 1 => 0,
                            0 => 15,
                            filter => 15 - filter,
                        };
                        *light.at(at).unwrap() = [sky, props.light_emission];
                        if sky > 0 || props.light_emission > 0 {
                            waiting.push_back(at);
                        }
                    }
                }
            }
        }
        while let Some(at) = waiting.pop_front() {
            let [sky, block] = *light.at(at).unwrap();
            for to in Direction::ALL {
                let next = at.step(to);
                let filter = blocks().props(self.get(next)).light_filter;
                let Some(has) = light.at(next) else { continue };
                let falls = to == Direction::Down && filter == 0;
                let cost = filter.max(1);
                let sky = sky.saturating_sub(if falls { 0 } else { cost });
                let new = [has[0].max(sky), has[1].max(block.saturating_sub(cost))];
                if new != *has {
                    *has = new;
                    waiting.push_back(next);
                }
            }
        }
        light
    }

    /// Panics at the first voxel whose light is not what the slow way finds, and if a section
    /// takes memory that it does not need. Blocks may be anything in the two sections above
    /// `bottom`; from there on there must be air. A third section has the light that rises.
    pub fn check(&self, bottom: i32) {
        let top = (bottom + 3 * SECTION_SIZE).min(MAX_Y);
        let mut slow = self.slow_light(bottom, top);
        for (&pos, column) in &self.0 {
            let origin = pos.section(0).origin();
            for y in bottom..top {
                for z in origin.z..origin.z + SECTION_SIZE {
                    for x in origin.x..origin.x + SECTION_SIZE {
                        let at = BlockPos::new(x, y, z);
                        let [sky, block] = *slow.at(at).unwrap();
                        let found = column.light(at);
                        assert_eq!((found.sky(), found.block()), (sky, block), "{at:?}");
                    }
                }
            }
            for i in 0..SECTIONS_PER_COLUMN {
                let light = &column.light[i];
                let mut compact = (**light).clone();
                compact.compact();
                assert_eq!(light.heap_bytes(), compact.heap_bytes(), "section {i}");
                if pos.section(i).origin().y < bottom {
                    assert_eq!(light.as_uniform(), Some(Light::DARK));
                } else if pos.section(i).origin().y >= top {
                    assert_eq!(light.as_uniform(), Some(Light::FULL_SKY));
                }
            }
        }
    }
}

/// Sky and block light by voxel.
pub struct SlowLight {
    bottom: i32,
    columns: HashMap<ColumnPos, Vec<[u8; 2]>>,
}

impl SlowLight {
    fn at(&mut self, pos: BlockPos) -> Option<&mut [u8; 2]> {
        let layer = usize::try_from(pos.y - self.bottom).ok()?;
        let column = self.columns.get_mut(&pos.column())?;
        column.get_mut(layer * COLUMN_AREA + pos.local().index() % COLUMN_AREA)
    }
}
