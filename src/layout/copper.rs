//! Copper clock layouts, not yet implemented.

use super::Layout;
use super::bamboo::JointTemplate;
use super::blocks::{Facing, WireConn, chain_block, redstone_torch, repeater, wire_state};
use crate::{BlockPos, BlockSize, BlockState, RedStoneTick};
use rsnbs::{note::Tone, types::TimeAnchor};

// Layout: CopperLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The copper layout is not implemented yet; its constructor and every [`Layout`]
/// method panic with `todo!()`.
pub struct CopperLayout {}

impl CopperLayout {
    /// Not implemented yet; panics with `todo!()`.
    pub fn new<A, T>(
        _clk1: impl IntoIterator<Item = (A, T)>,
        _clk2: impl IntoIterator<Item = (A, T)>,
        _clk4: impl IntoIterator<Item = (A, T)>,
        _clk8_rise: impl IntoIterator<Item = (A, T)>,
        _clk8_fall: impl IntoIterator<Item = (A, T)>,
    ) -> Self
    where
        A: TimeAnchor,
        T: Into<Tone>,
    {
        todo!()
    }
}

impl Layout for CopperLayout {
    fn block_at(&self, _pos: BlockPos) -> Option<BlockState> {
        todo!()
    }

    fn size(&self) -> BlockSize {
        todo!()
    }
}

// Template: ControllerTemplate
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The fixed controller circuit the copper layout runs on.
pub struct ControllerTemplate {
    /// Half the clock period in redstone ticks.
    delay: RedStoneTick,
    /// Whether the status link from 2clk to 4clk inverts.
    clk2_inverted: bool,
    /// Whether the status link from 4clk to 8clk inverts.
    clk4_inverted: bool,
    /// Cached bulb lit state, low to high clock.
    lit: [bool; 4],
}

impl ControllerTemplate {
    /// Builds a controller with the given half clock period, choosing whether
    /// the status links into the 4clk and 8clk stages invert.
    pub fn new(delay: RedStoneTick, clk2_inverted: bool, clk4_inverted: bool) -> Self {
        assert!(
            delay >= 3,
            "the T flip-flop chain needs 3 redstone ticks of clock high"
        );
        assert!(
            delay <= 45,
            "the clock period spans at most 11 repeaters and a torch"
        );
        // Bit 3 is the synthesis bit; may yield a different state-space family.
        let lit = match (clk2_inverted, clk4_inverted) {
            (false, false) => [false, false, false, false], // 0 0 0 0
            (false, true) => [false, false, true, false],   // 0 0 1 0
            (true, false) => [false, true, true, true],     // 0 1 1 1
            (true, true) => [false, true, true, false],     // 0 1 1 0
        };
        Self {
            delay,
            clk2_inverted,
            clk4_inverted,
            lit,
        }
    }

    /// The bulb unit at local offset `local_x`, four columns wide: a bulb
    /// trailed by its three-cell chain, the last chain cut off.
    fn bulb_unit(&self, local_x: i32) -> Option<BlockState> {
        let (stage, local) = ((local_x / 4) as usize, local_x % 4);
        let lit = self.lit[stage];
        let inverted = match stage {
            0 => self.clk2_inverted,
            1 => self.clk4_inverted,
            _ => false,
        };
        match (local, inverted) {
            (0, _) => Some(bulb(lit)),                                     // bulb
            (1, true) | (2, false) => Some(comparator(Facing::West, lit)), // signal
            (3, true) => Some(redstone_torch(Some("east"), !lit)),         // inverter
            _ => Some(cut_copper()),                                       // blocks
        }
    }

    /// The row above the clock and status rows.
    fn top(&self, pos: BlockPos) -> Option<BlockState> {
        use WireConn::{Idle, Side};

        let ladder = |x: i32| {
            let west = if x > 1 { Side } else { Idle };
            let north = if x == 5 { Side } else { Idle };
            let south = if x == 1 || x == 5 { Side } else { Idle };
            wire_state(west, Side, north, south, (15 - (x - 5).abs()).to_string())
        };
        match (pos.z, pos.x) {
            (1, x @ 1..=17) => Some(ladder(x)),
            (0, 5) => Some(wire_state(Idle, Idle, Side, Side, "14")),
            (2, 1) => Some(wire_state(Idle, Idle, Side, Side, "10")),
            (2, 5) => Some(lever()),
            _ => None,
        }
    }

    /// The clock chain from the lever to the torch.
    fn clock(&self, pos: BlockPos) -> Option<BlockState> {
        // Up to 4 rt per repeater, one more for the torch.
        let end = 6 + ((self.delay + 2) / 4) as i32;
        // Points west, so stores east.
        let chain = |x: i32| {
            let delay = 4.min(self.delay as i32 - 1 - 4 * (x - 6));
            repeater(delay.to_string(), Facing::West, false, false)
        };
        match (pos.y, pos.x) {
            // blocks
            (_, 5) => Some(cut_copper()),
            (0, x) if (5..=end).contains(&x) => Some(cut_copper()),
            // repeaters
            (1, x) if (6..end).contains(&x) => Some(chain(x)),
            // rs-torch
            (1, x) if x == end => Some(redstone_torch(Some("north"), false)),
            _ => None,
        }
    }
}

impl Layout for ControllerTemplate {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let shell = || match pos.x {
            1..=17 => Some(cut_copper()), // block
            _ => None,                    // none(air)
        };
        match (pos.y, pos.z, pos.x) {
            (2, ..) => self.top(pos),                    // top
            (_, 0, _) => self.clock(pos),                // clock
            (1, 2, 5..=17) => self.bulb_unit(pos.x - 5), // bulb unit
            _ => shell(),                                // shell
        }
    }

    fn size(&self) -> BlockSize {
        BlockSize::new(19, 3, 3)
    }
}

// Template: TrackHead
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The head of a 1clk track, tapping the raw clock through a repeater.
pub struct ClkHeadTemplate {
    /// The first cell: its notes, a repeater holding them back, or nothing.
    start: Option<JointTemplate>,
}

impl ClkHeadTemplate {
    /// Builds a head carrying `start`, which must face south-bound.
    pub fn new(start: Option<JointTemplate>) -> Self {
        assert!(
            start.as_ref().is_none_or(JointTemplate::south_bound),
            "a clock head needs a south-bound start"
        );
        Self { start }
    }
}

impl Layout for ClkHeadTemplate {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        match (pos.z, pos.y, pos.x) {
            (0, 0, 1) => Some(chain_block()),
            // A held note lengthens the tap instead of playing.
            (0, 1, 1) => {
                let tick = self.start.as_ref().map_or(0, JointTemplate::stem).max(1);
                Some(repeater(tick.to_string(), Facing::South, false, false))
            }
            _ => self.start.as_ref()?.block_at(pos),
        }
    }

    fn size(&self) -> BlockSize {
        BlockSize::new(3, 3, 2)
    }
}

/// The head of a 2clk or 4clk track, tapping a bulb's output through a
/// comparator.
pub struct BulbHeadTemplate {
    /// The first cell: its notes, a repeater holding them back, or nothing.
    start: Option<JointTemplate>,
}

impl BulbHeadTemplate {
    /// Builds a head carrying `start`, which must face south-bound.
    pub fn new(start: Option<JointTemplate>) -> Self {
        assert!(
            start.as_ref().is_none_or(JointTemplate::south_bound),
            "a bulb head needs a south-bound start"
        );
        Self { start }
    }
}

impl Layout for BulbHeadTemplate {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        match (pos.z, pos.y, pos.x) {
            (0, 0, 1) => Some(chain_block()),
            (0, 1, 1) => Some(comparator(Facing::North, false)),
            _ => self.start.as_ref()?.block_at(pos),
        }
    }

    fn size(&self) -> BlockSize {
        BlockSize::new(3, 3, 2)
    }
}

/// The joined head of the two 8clk tracks, tapping two bulbs and inverting one
/// into the other.
pub struct SynthHeadTemplate {
    /// The two halves' first cells, west to east.
    halves: [JointTemplate; 2],
}

impl SynthHeadTemplate {
    /// Builds a head from the two halves' first cells, which must face
    /// south-bound.
    pub fn new(halves: [JointTemplate; 2]) -> Self {
        assert!(
            halves.iter().all(JointTemplate::south_bound),
            "a synth head needs south-bound halves"
        );
        Self { halves }
    }
}

impl Layout for SynthHeadTemplate {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        use WireConn::{Idle, Side};

        let inverter = |y: i32| match (y, pos.x) {
            (0, _) => Some(chain_block()),
            // Points east.
            (1, 2) => Some(repeater("1", Facing::West, false, false)),
            (1, 3) => Some(wire_state(Side, Side, Idle, Idle, "0")),
            (1, 4) => Some(redstone_torch(Some("west"), true)),
            _ => None,
        };
        let local = BlockPos::new(pos.x % 4, pos.y, pos.z);
        match (pos.z, pos.y, pos.x) {
            (0, 0, 1 | 5) => Some(chain_block()),
            (0, 1, 1 | 5) => Some(comparator(Facing::North, false)),
            (1, _, 2..=4) => inverter(pos.y),
            _ => self.halves[(pos.x > 3) as usize].block_at(local),
        }
    }

    fn size(&self) -> BlockSize {
        // Each 4-wide half re-bases `pos.x % 4`; the second half's joint spans
        // columns 4..=6, so 7 columns hold both joints and the inverter between.
        BlockSize::new(7, 3, 2)
    }
}

// Blocks
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The copper the floor and wall are built from.
fn cut_copper() -> BlockState {
    BlockState {
        name: "minecraft:oxidized_cut_copper".into(),
        properties: Default::default(),
    }
}

/// A copper bulb in the given lit state.
fn bulb(lit: bool) -> BlockState {
    BlockState {
        name: "minecraft:oxidized_copper_bulb".into(),
        properties: From::from([
            ("lit".into(), lit.to_string().into()),
            ("powered".into(), "true".into()),
        ]),
    }
}

/// A comparator toward `facing`, powered as given.
fn comparator(facing: Facing, powered: bool) -> BlockState {
    BlockState {
        name: "minecraft:comparator".into(),
        properties: From::from([
            ("facing".into(), facing.name().into()),
            ("mode".into(), "compare".into()),
            ("powered".into(), powered.to_string().into()),
        ]),
    }
}

/// The controller's lever.
fn lever() -> BlockState {
    BlockState {
        name: "minecraft:lever".into(),
        properties: From::from([
            ("face".into(), "floor".into()),
            ("facing".into(), "south".into()),
            ("powered".into(), "true".into()),
        ]),
    }
}
