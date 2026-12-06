//! Compact note block layouts for NBS song projection.

use super::bamboo::{JointTemplate, State};
use super::blocks::{Facing, WireConn, chain_block, inst_block, note_block, repeater, wire_state};
use super::compose::{ClippedCombinator, EvenlyArrangedCombinator, WithFloorCombinator};
use super::{Events, Layout};
use crate::{BlockPos, BlockSize, BlockState, RedStoneTick, forward_layout};
use rsnbs::note::Tone;
use std::{collections::HashSet, iter, num::NonZero};

// Shell: MultiCompactLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// Compact variable-length packed structure: one packed line per track, stacked
/// vertically.
pub struct MultiCompactLayout(EvenlyArrangedCombinator<WithFloorCombinator<CompactLayout>>);

impl MultiCompactLayout {
    /// Create a multi-track compact layout from multiple redstone note groups,
    /// one [`CompactLayout`] line per group.
    pub fn new<Trks, Trk, T>(
        tracks: Trks,
        wrap_length: Option<NonZero<usize>>,
        gap: u32,
        full_floor: bool,
    ) -> Self
    where
        Trks: IntoIterator<Item = (Trk, Option<NonZero<RedStoneTick>>)>,
        Trk: IntoIterator<Item = (RedStoneTick, T)>,
        T: Into<Tone>,
    {
        let layers = tracks.into_iter().map(|(notes, coarse)| {
            let line = CompactLayout::new(notes, coarse, wrap_length, gap);
            WithFloorCombinator::new(line, full_floor)
        });
        let layout = EvenlyArrangedCombinator::new(layers, BlockPos::new(0, 4, 0));
        Self(layout)
    }
}

forward_layout!(MultiCompactLayout);

// Layout: CompactLayout & RowLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// One track's compact line: a variable-length packed structure.
pub struct CompactLayout(ClippedCombinator<EvenlyArrangedCombinator<RowLayout>>);

impl CompactLayout {
    /// Builds one track's compact line at the given inter-track `gap`.
    pub fn new<I: IntoIterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        notes: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        wrap_length: Option<NonZero<usize>>,
        gap: u32,
    ) -> Self {
        let width = 4 + gap;
        let rows = Row::new(notes, repeater_coarse, wrap_length);
        Self::from_rows(rows, width)
    }

    /// Lays already-read rows as one line `width` wide; panics below 3.
    pub fn from_rows(rows: impl IntoIterator<Item = Row>, width: u32) -> Self {
        assert!(
            width >= 3,
            "compact width {width} is below the minimum of 3"
        );
        let pitch = BlockPos::new(i32::try_from(width).unwrap() - 2, 0, 0);
        let rows = rows.into_iter().map(|row| RowLayout::new(row, width));
        let rows = EvenlyArrangedCombinator::new(rows, pitch);
        let clip = BlockPos::new(i32::try_from(width).unwrap() - 3, 0, 0);
        Self(ClippedCombinator::new(rows, clip))
    }
}

forward_layout!(CompactLayout);

/// One row's content before its final width is known.
pub struct Row {
    /// The turn that leads into this row.
    turn: Turn,
    /// The joints after the turn, one per column.
    joints: EvenlyArrangedCombinator<JointTemplate>,
    /// Columns the row occupies, its turn included.
    columns: usize,
}

impl Row {
    /// Reads `notes` into rows, one per serpentine pass.
    pub fn new<I: IntoIterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        notes: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        wrap_length: Option<NonZero<usize>>,
    ) -> impl Iterator<Item = Self> {
        let coarse = repeater_coarse;
        let len = wrap_length.map_or(usize::MAX, NonZero::get);
        // states
        let mut events = Events::new(notes.into_iter().peekable(), RedStoneTick::MAX);
        let mut state = State::default();
        let mut south = true;

        iter::from_fn(move || {
            // content and lattice both take the direction this pass runs
            let turn = Turn::next(&mut events, &mut state, coarse, len == 1, south)?;
            let joints = (1..len).map_while(|c| {
                let closing = c + 1 == len;
                JointTemplate::next(&mut events, &mut state, coarse, closing, south)
            });
            let pitch_z = if south { 2 } else { -2 };
            let joints = EvenlyArrangedCombinator::new(joints, BlockPos::new(0, 0, pitch_z));
            let columns = wrap_length.map_or_else(|| joints.as_ref().len() + 1, |w| w.get());
            south = !south;
            Some(Self {
                turn,
                joints,
                columns,
            })
        })
    }
}

/// A row drawn at a known width; the only layout form of [`Row`].
pub struct RowLayout {
    /// The row's turn, drawn at the final width.
    turn: TurnTemplate,
    /// The joints after the turn, one per column.
    joints: EvenlyArrangedCombinator<JointTemplate>,
    /// The joints' z anchor.
    joints_z: i32,
    /// Columns the row occupies, its turn included.
    columns: usize,
}

impl RowLayout {
    /// Wraps `row` at `width`; panics if `width` is below 3.
    pub fn new(row: Row, width: u32) -> Self {
        assert!(
            width >= 3,
            "compact width {width} is below the minimum of 3"
        );
        let Row {
            turn,
            joints,
            columns,
        } = row;
        let spare = i32::try_from(columns - joints.as_ref().len()).unwrap();
        let joints_z = if turn.south_bound() { 1 } else { 2 * spare - 1 };
        let turn = TurnTemplate::new(turn, width);
        Self {
            turn,
            joints,
            joints_z,
            columns,
        }
    }
}

impl Layout for RowLayout {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let far_z = i32::try_from(self.columns).unwrap() * 2 - 1;
        // in border == is turning
        if pos.z == 0 || pos.z == far_z {
            let direction = self.turn.south_bound();
            let turn_z = if direction { 0 } else { far_z };
            let anchor_turn = BlockPos::new(0, 0, turn_z);
            self.turn.get_block(pos - anchor_turn)
        // in joints
        } else {
            let width = self.turn.width();
            let anchor_joints = BlockPos::new(i32::try_from(width).unwrap() - 3, 0, self.joints_z);
            self.joints.get_block(pos - anchor_joints)
        }
    }

    fn size(&self) -> BlockSize {
        // The depth is uniform even when one edge layer is empty, so rows in a
        // compact line stack at the same pitch.
        let size_z = u32::try_from(self.columns).unwrap() * 2;
        BlockSize::new(self.turn.width(), 3, size_z)
    }

    /// The union of the turn's and the joints' palettes.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.turn.block_palette(out);
        self.joints.block_palette(out);
    }
}

// Data: Turn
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
        /// Which way this turn faces.
        south_bound: bool,
    },
    /// Bare wire riding upward and one note on the cap.
    Node {
        /// Whether the input side raises this wire.
        raised: bool,
        /// Ticks in the stem.
        stem: RedStoneTick,
        /// Note played on the cap.
        cap: Option<Tone>,
        /// Which way this turn faces.
        south_bound: bool,
    },
}

impl Turn {
    /// Reads the next turn from `events`, carrying `state` across, or returns
    /// `None` when the stream has no notes left.
    fn next<I: Iterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        events: &mut Events<I>,
        state: &mut State,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        closing: bool,
        south_bound: bool,
    ) -> Option<Self> {
        // conditions
        let coarse = repeater_coarse.map_or(RedStoneTick::MAX, NonZero::get);
        let (pend_wait, pend_count) = events.pending()?;
        let stem = pend_wait.min(coarse.min(4));
        let feeds = closing && (pend_wait > stem || pend_count > 2 || events.has_next_group());
        let terminal = !feeds && (pend_wait > 0 || pend_count <= 2);
        let raised = state.raised;
        // consume
        events.take_waits(stem);
        let turn = match (terminal, pend_wait > stem) {
            (true, true) => Self::sink(stem, [None; 2], raised, south_bound),
            (true, false) => Self::sink(stem, events.take_notes(pend_count), raised, south_bound),
            (false, true) => Self::node(stem, None, raised, south_bound),
            (false, false) => Self::node(stem, Some(events.take_note()), raised, south_bound),
        };
        // set state
        state.terminal = matches!(turn, Self::Sink { .. });
        state.raised = matches!(turn, Self::Node { .. });
        state.chained = false;
        Some(turn)
    }

    /// A turn sinking two notes into the row's chain.
    fn sink(stem: RedStoneTick, cap: [Option<Tone>; 2], raised: bool, south_bound: bool) -> Self {
        Self::Sink {
            stem,
            cap,
            raised,
            south_bound,
        }
    }

    /// A turn riding the wire into the next row.
    fn node(stem: RedStoneTick, cap: Option<Tone>, raised: bool, south_bound: bool) -> Self {
        Self::Node {
            stem,
            cap,
            raised,
            south_bound,
        }
    }

    /// Which way this turn faces.
    fn south_bound(&self) -> bool {
        match *self {
            Self::Sink { south_bound, .. } | Self::Node { south_bound, .. } => south_bound,
        }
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
}

// Template: TurnTemplate
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A turn drawn at a known width; the only layout form of [`Turn`].
struct TurnTemplate {
    /// The turn's width-independent data.
    turn: Turn,
    /// The final width it is drawn at.
    width: u32,
}

impl TurnTemplate {
    /// Wraps `turn` at `width`.
    fn new(turn: Turn, width: u32) -> Self {
        debug_assert!(width >= 3, "width '{width}' is below the minimum width");
        Self { turn, width }
    }

    /// The final width this turn is drawn at.
    fn width(&self) -> u32 {
        self.width
    }

    /// Which way this turn faces.
    fn south_bound(&self) -> bool {
        self.turn.south_bound()
    }

    /// The wire a turn rides at `local_x`: its cap climbs onto the wire at the
    /// inside end, while the outside end meets the previous row flat or lifted
    /// as that row's output demands. At width 3 the one stem column carries both
    /// ends.
    fn wire(&self, local_x: u32) -> BlockState {
        use WireConn::*;
        let is_node = matches!(self.turn, Turn::Node { .. });
        let inside = if is_node { Up } else { Side };
        let outside = if self.turn.raised() { Up } else { Side };
        let west_end = self.width - 1;
        let (west, east, forward) = match (local_x, local_x == west_end) {
            (2, true) => (Idle, inside, outside),
            (2, false) => (Side, inside, Idle),
            (_, true) => (Idle, Side, outside),
            _ => (Side, Side, Idle),
        };
        let (north, south) = match self.turn.south_bound() {
            true => (Idle, forward),
            false => (forward, Idle),
        };
        wire_state(west, east, north, south, "0")
    }

    /// The raised wire of a node cap: it meets the turn's own wire on the west
    /// and the row's first joint on the inside.
    fn node_wire(&self) -> BlockState {
        use WireConn::*;
        let (north, south) = match self.turn.south_bound() {
            true => (Idle, Side),
            false => (Side, Idle),
        };
        wire_state(Side, Idle, north, south, "0")
    }
}

impl Layout for TurnTemplate {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        use self::{Facing::*, Turn::*};
        let local_x = self.width - 1 - u32::try_from(pos.x).unwrap();
        let repeater = |delay: RedStoneTick| repeater(delay.to_string(), East, false, false);

        let stem = || match (local_x, pos.y) {
            (2.., 0) => Some(chain_block()),
            (2, 1) if self.turn.stem() > 0 => Some(repeater(self.turn.stem())),
            (2.., 1) => Some(self.wire(local_x)),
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
            (1, 2) => Some(self.node_wire()),
            (0, 0) => Some(inst_block(cap, || BlockState::AIR)),
            (0, 1) => Some(note_block(cap, || BlockState::AIR)),
            _ => None,
        };
        match (local_x, self.turn) {
            (2.., _) => stem(),
            (0 | 1, Sink { cap, .. }) => sink(cap),
            (0 | 1, Node { cap, .. }) => node(cap),
        }
    }

    fn size(&self) -> BlockSize {
        BlockSize::new(self.width, 3, 1)
    }

    /// The blocks a turn can draw: its stem repeater, the wire it rides on, and
    /// one note and instrument block per stored tone.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        use Facing::East;
        out.insert(chain_block());
        for local_x in 2..=self.width - 1 {
            out.insert(self.wire(local_x));
        }
        if matches!(self.turn, Turn::Node { .. }) {
            out.insert(self.node_wire());
        }
        if self.turn.stem() > 0 {
            out.insert(repeater(self.turn.stem().to_string(), East, false, false));
        }
        let caps: &[Option<Tone>] = match &self.turn {
            Turn::Sink { cap, .. } => cap,
            Turn::Node { cap, .. } => std::slice::from_ref(cap),
        };
        for tone in caps.iter().flatten() {
            out.insert(note_block(Some(tone), || BlockState::AIR));
            out.insert(inst_block(Some(tone), || BlockState::AIR));
        }
    }
}
