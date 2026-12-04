//! `forward_layout!` is exported, so a downstream crate can define a `Layout`
//! wrapper with it.

use nbs_fractal::{BlockPos, BlockSize, BlockState, forward_layout, layout::Layout};

/// A one-wide solid line, declared from outside the crate.
struct SolidLayout;

impl Layout for SolidLayout {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        (0..2).contains(&pos.x).then_some(BlockState::AIR)
    }

    fn size(&self) -> BlockSize {
        BlockSize::new(2, 1, 1)
    }
}

/// A wrapper forwarding its `Layout` to the inner `.0` through the macro.
struct WrapperLayout(SolidLayout);

forward_layout!(WrapperLayout);

#[test]
fn forwards_through_the_exported_macro() {
    let wrapper = WrapperLayout(SolidLayout);
    assert_eq!(wrapper.size(), BlockSize::new(2, 1, 1));
    assert!(wrapper.get_block(BlockPos::new(1, 0, 0)).is_some());
    assert!(wrapper.get_block(BlockPos::new(2, 0, 0)).is_none());
}
