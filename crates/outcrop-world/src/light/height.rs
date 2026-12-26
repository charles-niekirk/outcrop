use outcrop_types::{BlockPos, BlockState, MIN_Y, SECTION_SIZE, column_index};

use crate::Column;

impl Column {
    /// Brings [`Column::height`] up to date after the block at `pos` has changed. `blocks_sky`
    /// says which states stop sky light, as in [`Column::recompute_heights`].
    pub fn update_height(&mut self, pos: BlockPos, blocks_sky: impl Fn(BlockState) -> bool) {
        let height = self.height(pos.x, pos.z);
        let top = pos.y + 1;
        let new = if !pos.in_world() || top < height {
            return;
        } else if blocks_sky(self.get(pos)) {
            top
        } else if top == height {
            self.highest_below(pos, blocks_sky)
        } else {
            return;
        };
        if new != height {
            // Fits: heights are at most `MAX_Y`.
            self.heights_mut()[column_index(pos.x, pos.z)] = new as i16;
        }
    }

    fn highest_below(&self, pos: BlockPos, blocks_sky: impl Fn(BlockState) -> bool) -> i32 {
        let mut y = pos.y - 1;
        while y >= MIN_Y {
            let at = BlockPos::new(pos.x, y, pos.z);
            let bottom = y & !(SECTION_SIZE - 1);
            let section = at.section().index_in_column().map(|i| &self.sections[i]);
            if section.is_some_and(|section| section.may_contain(&blocks_sky)) {
                let found = (bottom..=y)
                    .rev()
                    .find(|&y| blocks_sky(self.get(BlockPos::new(pos.x, y, pos.z))));
                if let Some(y) = found {
                    return y + 1;
                }
            }
            y = bottom - 1;
        }
        MIN_Y
    }
}
