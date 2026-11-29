//! Compact note block layouts for NBS song projection.

use super::Layout;
use super::bamboo::{Events, Joint, State};
use super::blocks::{Facing, WireConn, chain_block, inst_block, note_block, repeater, wire_state};
use super::compose::{Clipped, EvenlyArranged, Provided, WithFloor};
use crate::{BlockPos, BlockSize, BlockState, RedStoneTick, forward_layout};
use rsnbs::note::Tone;
use std::collections::HashSet;
use std::iter;
use std::num::NonZero;

// Shell: MultiCompactLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// Compact variable-length packed structure: one packed line per track, stacked
/// vertically.
pub struct MultiCompactLayout(EvenlyArranged<WithFloor<CompactLayout>>);

impl MultiCompactLayout {
    /// Create a multi-track compact layout from multiple redstone note groups,
    /// one [`CompactLayout`] line per group.
    pub fn new<Trks, Trk, T>(
        tracks: Trks,
        wrap_length: Option<NonZero<usize>>,
        gap: u32,
        full: bool,
    ) -> Self
    where
        Trks: IntoIterator<Item = (Trk, Option<NonZero<RedStoneTick>>)>,
        Trk: IntoIterator<Item = (RedStoneTick, T)>,
        T: Into<Tone>,
    {
        let layers = tracks.into_iter().map(|(notes, coarse)| {
            let line = CompactLayout::new(notes, coarse, wrap_length, gap);
            WithFloor::new(line, full)
        });
        Self(EvenlyArranged::new(layers, BlockPos::new(0, 4, 0), ()))
    }
}

forward_layout!(MultiCompactLayout, ());

// Layout: CompactLayout & Row
//
// ++++++++++++============++++++++++++============++++++++++++============

/// One track's compact line: a variable-length packed structure.
pub struct CompactLayout(Provided<u32, Clipped<EvenlyArranged<Row>>>);

impl CompactLayout {
    /// Builds one track's compact line at the given inter-track `gap`.
    pub fn new<I: IntoIterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        notes: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        wrap_length: Option<NonZero<usize>>,
        gap: u32,
    ) -> Self {
        Self::from_rows(Row::new(notes, repeater_coarse, wrap_length), 4 + gap)
    }

    /// Lays already-read rows out as one line `width` blocks wide.
    pub fn from_rows(rows: impl IntoIterator<Item = Row>, width: u32) -> Self {
        let pitch = BlockPos::new(i32::try_from(width).unwrap() - 2, 0, 0);
        let rows = EvenlyArranged::new(rows, pitch, width);
        let clip = BlockPos::new(i32::try_from(width).unwrap() - 3, 0, 0);
        Self(Provided::new(width, Clipped::new(rows, clip, width)))
    }
}

forward_layout!(CompactLayout, ());

/// One row of a track: its turn and the joints that follow it.
pub struct Row {
    /// The turn that leads into this row.
    turn: Turn,
    /// The joints after the turn, one per column.
    joints: EvenlyArranged<Joint>,
    /// Columns the row occupies, its turn included.
    columns: usize,
    /// Which way this pass of the serpentine runs.
    south_bound: bool,
}

impl Row {
    /// Reads `notes` into rows, one per serpentine pass.
    pub fn new<I: IntoIterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        notes: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        wrap_length: Option<NonZero<usize>>,
    ) -> impl Iterator<Item = Self> {
        let len = wrap_length.map_or(usize::MAX, NonZero::get);
        // states
        let mut events = Events::new(notes.into_iter().peekable(), RedStoneTick::MAX);
        let mut state = State::default();
        let mut south_bound = true;

        iter::from_fn(move || {
            // content
            let turn = Turn::next(&mut events, &mut state, repeater_coarse, len == 1)?;
            let joints = (1..len)
                .map_while(|c| Joint::next(&mut events, &mut state, repeater_coarse, c + 1 == len));
            // layout
            let pitch_z = if south_bound { 2 } else { -2 };
            let joints = EvenlyArranged::new(joints, BlockPos::new(0, 0, pitch_z), south_bound);
            let columns = wrap_length.map_or_else(|| joints.as_ref().len() + 1, |w| w.get());
            // result
            south_bound = !south_bound;
            Some(Self {
                turn,
                joints,
                columns,
                south_bound,
            })
        })
    }
}

impl Layout<u32> for Row {
    fn block_at_with(&self, pos: BlockPos, width: u32) -> Option<BlockState> {
        debug_assert!(width >= 3, "width '{width}' is below the minimum width");
        let far_z = i32::try_from(self.columns).unwrap() * 2 - 1;
        // in border == is turning
        if pos.z == 0 || pos.z == far_z {
            let anchor_turn = BlockPos::new(0, 0, if self.south_bound { 0 } else { far_z });
            self.turn
                .get_block_with(pos - anchor_turn, (width, self.south_bound))
        // in joints
        } else {
            let anchor_joints = BlockPos::new(i32::try_from(width).unwrap() - 3, 0, 1);
            self.joints
                .get_block_with(pos - anchor_joints, self.south_bound)
        }
    }

    fn size_with(&self, width: u32) -> BlockSize {
        let size_z = u32::try_from(self.columns).unwrap() * 2;
        BlockSize::new(width, 3, size_z)
    }

    /// The union of the turn's and the joints' palettes.
    fn block_palette_with(&self, out: &mut HashSet<BlockState>, width: u32) {
        self.turn.block_palette_with(out, (width, self.south_bound));
        self.joints.block_palette_with(out, self.south_bound);
    }
}

// Template: Turn
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The turn that leads a row on from the previous one: a stem of bare wire or a
/// repeater, and a cap of up to two notes.
#[derive(Clone, Copy)]
enum Turn {
    /// Bare wire sinking two notes into this row's chain.
    Sink {
        /// Whether the input side raises this wire.
        raised: bool,
        /// Ticks in the stem.
        stem: RedStoneTick,
        /// Notes played on the cap.
        cap: [Option<Tone>; 2],
    },
    /// Bare wire riding upward and one note on the cap.
    Node {
        /// Whether the input side raises this wire.
        raised: bool,
        /// Ticks in the stem.
        stem: RedStoneTick,
        /// Note played on the cap.
        cap: Option<Tone>,
    },
}

impl Turn {
    /// Draws the next turn from `events`, carrying `state` across, or returns
    /// `None` when the stream has no notes left.
    fn next<I: Iterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        events: &mut Events<I>,
        state: &mut State,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        closing: bool,
    ) -> Option<Self> {
        // conditions
        let coarse = repeater_coarse.map_or(RedStoneTick::MAX, NonZero::get);
        let (pend_wait, pend_count) = events.pending()?;
        let stem = pend_wait.min(coarse.min(4));
        let feeds = closing && (pend_wait > stem || pend_count > 2 || events.has_next_group());
        let terminal = !feeds && (pend_wait > 0 || pend_count <= 2);
        // consume
        events.take_waits(stem);
        let turn = match (terminal, pend_wait > stem) {
            (true, true) => Self::sink(stem, [None; 2], state.raised),
            (true, false) => Self::sink(stem, events.take_notes(pend_count), state.raised),
            (false, true) => Self::node(stem, None, state.raised),
            (false, false) => Self::node(stem, Some(events.take_note()), state.raised),
        };
        // set state
        state.terminal = matches!(turn, Self::Sink { .. });
        state.raised = matches!(turn, Self::Node { .. });
        state.chained = false;
        Some(turn)
    }

    /// A turn sinking two notes into the row's chain.
    fn sink(stem: RedStoneTick, cap: [Option<Tone>; 2], raised: bool) -> Self {
        Self::Sink { stem, cap, raised }
    }

    /// A turn riding the wire into the next row.
    fn node(stem: RedStoneTick, cap: Option<Tone>, raised: bool) -> Self {
        Self::Node { stem, cap, raised }
    }

    /// Ticks the stem delays.
    fn stem(&self) -> RedStoneTick {
        match *self {
            Self::Sink { stem, .. } | Self::Node { stem, .. } => stem,
        }
    }

    /// Whether the input side raises this turn's bare wire.
    fn raised(&self) -> bool {
        match *self {
            Self::Sink { raised, .. } | Self::Node { raised, .. } => raised,
        }
    }

    /// The wire a turn rides at `local_x`: its cap climbs onto the wire at the
    /// inside end, while the outside end meets the previous row flat or lifted
    /// as that row's output demands.
    fn wire(&self, local_x: u32, (width, south_bound): (u32, bool)) -> BlockState {
        use WireConn::*;
        let is_node = matches!(self, Self::Node { .. });
        let inside = if is_node { Up } else { Side };
        let outside = if self.raised() { Up } else { Side };
        let west_end = width - 1;
        let (west, east, forward) = match local_x {
            2 => (Side, inside, Idle),
            x if x == west_end => (Idle, Side, outside),
            _ => (Side, Side, Idle),
        };
        let (north, south) = match south_bound {
            true => (Idle, forward),
            false => (forward, Idle),
        };
        wire_state(west, east, north, south, "0")
    }

    /// The raised wire of a node cap: it meets the turn's own wire on the west
    /// and the row's first joint on the inside.
    fn node_wire(south_bound: bool) -> BlockState {
        use WireConn::*;
        let (north, south) = match south_bound {
            true => (Idle, Side),
            false => (Side, Idle),
        };
        wire_state(Side, Idle, north, south, "0")
    }
}

impl Layout<(u32, bool)> for Turn {
    fn block_at_with(
        &self,
        pos: BlockPos,
        ctx @ (width, south_bound): (u32, bool),
    ) -> Option<BlockState> {
        debug_assert!(width >= 3, "width '{width}' is below the minimum width");
        use self::{Facing::*, Turn::*};
        let local_x = width - 1 - u32::try_from(pos.x).unwrap();
        let repeater = |delay: RedStoneTick| repeater(delay.to_string(), East, false, false);

        let stem = || match (local_x, pos.y) {
            (2.., 0) => Some(chain_block()),
            (2, 1) if self.stem() > 0 => Some(repeater(self.stem())),
            (2.., 1) => Some(self.wire(local_x, ctx)),
            _ => None,
        };
        let sink = |cap: [Option<Tone>; 2]| match (local_x, pos.y) {
            (1, 0) => Some(inst_block(cap[0], chain_block)),
            (1, 1) => Some(note_block(cap[0], chain_block)),
            (0, 0) => Some(inst_block(cap[1], || BlockState::AIR)),
            (0, 1) => Some(note_block(cap[1], || BlockState::AIR)),
            _ => None,
        };
        let node = |cap: Option<Tone>| match (local_x, pos.y) {
            (1, 0 | 1) => Some(chain_block()),
            (1, 2) => Some(Self::node_wire(south_bound)),
            (0, 0) => Some(inst_block(cap, || BlockState::AIR)),
            (0, 1) => Some(note_block(cap, || BlockState::AIR)),
            _ => None,
        };
        match (local_x, *self) {
            (2.., _) => stem(),
            (0 | 1, Sink { cap, .. }) => sink(cap),
            (0 | 1, Node { cap, .. }) => node(cap),
        }
    }

    fn size_with(&self, (width, _south_bound): (u32, bool)) -> BlockSize {
        BlockSize::new(width, 3, 1)
    }

    /// The blocks a turn can draw: its stem repeater, the wire it rides on, and
    /// one note and instrument block per stored tone.
    fn block_palette_with(
        &self,
        out: &mut HashSet<BlockState>,
        ctx @ (width, south_bound): (u32, bool),
    ) {
        use Facing::East;
        // let (width, south_bound) = ctx;
        out.insert(chain_block());
        for local_x in 2..=width - 1 {
            out.insert(self.wire(local_x, ctx));
        }
        if matches!(self, Self::Node { .. }) {
            out.insert(Self::node_wire(south_bound));
        }
        if self.stem() > 0 {
            out.insert(repeater(self.stem().to_string(), East, false, false));
        }
        let caps: &[Option<Tone>] = match self {
            Self::Sink { cap, .. } => cap,
            Self::Node { cap, .. } => std::slice::from_ref(cap),
        };
        for tone in caps.iter().flatten() {
            out.insert(note_block(Some(tone), || BlockState::AIR));
            out.insert(inst_block(Some(tone), || BlockState::AIR));
        }
    }
}
