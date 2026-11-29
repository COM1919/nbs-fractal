//! Compact note block layouts for NBS song projection.

use super::Layout;
use super::bamboo::{Events, Joint, State};
use super::base::{counts, signed};
use super::blocks::{Facing, WireConn, chain_block, inst_block, note_block, repeater, wire_state};
use super::compose::{Clipped, EvenlyArranged, Provided, Sequence, Sequenced, WithFloor};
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

/// One track's compact line: a variable-length packed structure with no wasted
/// gaps.
pub struct CompactLayout(Clipped<Sequenced<Provided<Width, Row>, Segments>>);

impl CompactLayout {
    /// Builds one track's compact line at the given inter-track `gap`.
    pub fn new<I: IntoIterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        notes: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        wrap_length: Option<NonZero<usize>>,
        gap: u32,
    ) -> Self {
        let raw = Self::raw(notes, repeater_coarse, wrap_length);
        let span = RawCompact::span(raw.rows(), gap);
        raw.into_layout(span)
    }

    /// Emits every row of one track without fixing the line's width.
    ///
    /// The rows carry only what the events decided; a caller that sizes several
    /// lines together can count rows first, then build each line to fit.
    pub fn raw<I: IntoIterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        notes: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        wrap_length: Option<NonZero<usize>>,
    ) -> RawCompact {
        let coarse = repeater_coarse.map_or(RedStoneTick::MAX, NonZero::get);
        let len = wrap_length.map_or(usize::MAX, NonZero::get);
        let mut events = Events::new(notes.into_iter().peekable(), RedStoneTick::MAX);
        let mut state = State::default();
        let mut south_bound = false;
        let rows = iter::from_fn(|| {
            south_bound = !south_bound;
            RawRow::emit(
                &mut events,
                &mut state,
                coarse,
                wrap_length,
                len,
                south_bound,
            )
        })
        .collect();
        RawCompact { rows }
    }
}

forward_layout!(CompactLayout, ());

/// The least width a row spans: its turn's cap and the chain run behind it.
const LEAST_WIDTH: i32 = 3;

/// One directional row of joints, spanning the width its context declares.
///
/// A row carries only what its events decided — its turn, its joints and which
/// way it faces — while the line that places it fixes how wide it is. The turn
/// reads that width from its frame and the run of chain behind the cap grows
/// with it, so widening a row only lengthens that run; the joints hang off the
/// east end, one column inside the cap.
struct Row {
    /// The turn leading the row on from the previous one.
    turn: Turn,
    /// The row's joints, one per column after the turn.
    joints: EvenlyArranged<Joint>,
    /// Which way the row's joints run.
    south_bound: bool,
    /// Row depth in blocks, two per column.
    depth: i32,
}

impl Row {
    /// Wraps one emitted row, leaving its width to the line that places it.
    fn new(row: RawRow) -> Self {
        let RawRow {
            turn,
            joints,
            columns,
            south_bound,
        } = row;
        let pitch = if south_bound { 2 } else { -2 };
        let joints = EvenlyArranged::new(joints, BlockPos::new(0, 0, pitch), south_bound);
        let depth = 2 * columns as i32;
        Self {
            turn,
            joints,
            south_bound,
            depth,
        }
    }

    /// Where the turn starts: the row's whole width, capped at its east end.
    fn turn_at(&self) -> BlockPos {
        let far = match self.south_bound {
            true => 0,
            false => self.depth - 1,
        };
        BlockPos::new(0, 0, far)
    }

    /// Where the joints start in a row `width` wide: their east-anchored block,
    /// one layer inside the turn.
    fn joints_at(&self, width: i32) -> BlockPos {
        let tall = signed(self.joints.size_with(self.south_bound));
        let far = match self.south_bound {
            true => 1,
            false => self.depth - tall.z - 1,
        };
        BlockPos::new(width - tall.x, 0, far)
    }
}

/// The width a row must span, fixed by the line that places it.
#[derive(Clone, Copy)]
struct Width(i32);

impl Layout<Width> for Row {
    fn block_at_with(&self, pos: BlockPos, Width(width): Width) -> Option<BlockState> {
        let frame = Frame {
            width,
            south_bound: self.south_bound,
        };
        let turn = self.turn.get_block_with(pos - self.turn_at(), frame);
        turn.or_else(|| {
            self.joints
                .get_block_with(pos - self.joints_at(width), self.south_bound)
        })
    }

    fn size_with(&self, Width(width): Width) -> BlockSize {
        counts(width, 3, self.depth)
    }

    /// The turn's palette, read at the width the row must span, and the joints'.
    fn block_palette_with(&self, out: &mut HashSet<BlockState>, Width(width): Width) {
        self.turn.block_palette_with(
            out,
            Frame {
                width,
                south_bound: self.south_bound,
            },
        );
        self.joints.block_palette_with(out, self.south_bound);
    }
}

/// The [`Sequence`] of a line's rows: the row whose anchor is nearest behind a
/// position, then its predecessor across the two-block overlap.
struct Segments {
    /// Rows in the line.
    count: usize,
    /// Blocks from one row's anchor to the next.
    step: i32,
}

impl Segments {
    /// Addresses `count` rows stepping `step` blocks along easting.
    fn new(count: usize, step: i32) -> Self {
        Self { count, step }
    }
}

impl Sequence for Segments {
    fn candidates(&self, pos: BlockPos) -> impl IntoIterator<Item = usize> {
        let near = usize::try_from(pos.x.max(0) / self.step).unwrap();
        let near = near.min(self.count.saturating_sub(1));
        let low = near.saturating_sub(1);
        let high = near + usize::from(self.count > 0);
        (low..high).rev()
    }
}

// Raw: RawCompact & RawRow
//
// ++++++++++++============++++++++++++============++++++++++++============

/// One track's emitted rows, before the line width and spacing are chosen.
pub struct RawCompact {
    rows: Vec<RawRow>,
}

impl RawCompact {
    /// The number of rows the track packed into.
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    /// The box width a line of `most` rows fills at the base interval.
    pub fn span(most: usize, gap: u32) -> i32 {
        let interval = 2 + gap as i32;
        (most.max(1) as i32 - 1) * interval + LEAST_WIDTH
    }

    /// Lays the emitted rows out as one line `span` blocks wide.
    ///
    /// The first row starts the line and the last one closes on its far edge;
    /// the rows between step evenly, and the last row absorbs what the step
    /// leaves over, so a line stretched across a longer track still ends flush.
    /// A single row is the whole line and spans it alone.
    pub fn into_layout(self, span: i32) -> CompactLayout {
        let count = self.rows.len();
        let travel = (span - LEAST_WIDTH).max(0);
        let (step, rem) = match count {
            0 | 1 => (2, 0),
            count => {
                let intervals = count as i32 - 1;
                let step = travel.div_euclid(intervals);
                assert!(step >= 2, "the span must fit every row");
                (step, travel.rem_euclid(intervals))
            }
        };
        let width = |index: usize| match count {
            1 => span,
            _ if index + 1 == count => step + 2 + rem,
            _ => step + 2,
        };
        let clip = match count {
            0 | 1 => 0,
            _ => step - 1,
        };

        let rows = self.rows.into_iter().enumerate().map(|(index, row)| {
            let anchor = BlockPos::new(index as i32 * step, 0, 0);
            (anchor, Provided::new(Width(width(index)), Row::new(row)))
        });
        let rows = Sequenced::new(rows, Segments::new(count, step), ());
        CompactLayout(Clipped::new(rows, BlockPos::new(clip, 0, 0), ()))
    }
}

/// One emitted row of joints, before width is chosen.
struct RawRow {
    turn: Turn,
    joints: Vec<Joint>,
    columns: usize,
    south_bound: bool,
}

impl RawRow {
    fn emit<I: Iterator<Item = (RedStoneTick, T)>, T: Into<Tone>>(
        events: &mut Events<I>,
        state: &mut State,
        coarse: RedStoneTick,
        wrap_length: Option<NonZero<usize>>,
        len: usize,
        south_bound: bool,
    ) -> Option<Self> {
        let turn = Turn::next(events, state, coarse, len == 1)?;
        let joints: Vec<Joint> = (1..len)
            .map_while(|column| Joint::next(events, state, coarse, column + 1 == len))
            .collect();
        let columns = wrap_length.map_or(joints.len() + 1, NonZero::get);
        Some(Self {
            turn,
            joints,
            columns,
            south_bound,
        })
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
        coarse: RedStoneTick,
        closing: bool,
    ) -> Option<Self> {
        let (wait, count) = events.pending()?;
        let stem = wait.min(coarse.min(4));
        let feeds = closing && (wait > stem || count > 2 || events.has_next_group());
        let terminal = !feeds && (wait > 0 || count <= 2);
        events.take_waits(stem);
        let raised = state.raised;
        let turn = match (terminal, wait > stem) {
            (true, true) => Self::sink(stem, [None; 2], raised),
            (true, false) => Self::sink(stem, events.take_notes(count), raised),
            (false, true) => Self::node(stem, None, raised),
            (false, false) => Self::node(stem, Some(events.take_note()), raised),
        };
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
    fn wire(&self, local_x: i32, frame: Frame) -> BlockState {
        use WireConn::*;
        let is_node = matches!(self, Self::Node { .. });
        let inside = if is_node { Up } else { Side };
        let outside = if self.raised() { Up } else { Side };
        let west_end = frame.width - 1;
        let (west, east, forward) = match local_x {
            2 => (Side, inside, Idle),
            x if x == west_end => (Idle, Side, outside),
            _ => (Side, Side, Idle),
        };
        let (north, south) = match frame.south_bound {
            true => (Idle, forward),
            false => (forward, Idle),
        };
        wire_state(west, east, north, south, "0")
    }

    /// The raised wire of a node cap: it meets the turn's own wire on the west
    /// and the row's first joint on the inside.
    fn node_wire(frame: Frame) -> BlockState {
        use WireConn::*;
        let (north, south) = match frame.south_bound {
            true => (Idle, Side),
            false => (Side, Idle),
        };
        wire_state(Side, Idle, north, south, "0")
    }
}

impl Layout<Frame> for Turn {
    fn block_at_with(&self, pos: BlockPos, frame: Frame) -> Option<BlockState> {
        use self::{Facing::*, Turn::*};
        let local_x = frame.width - 1 - pos.x;
        let repeater = |delay: RedStoneTick| repeater(delay.to_string(), East, false, false);

        let stem = || match (local_x, pos.y) {
            (2.., 0) => Some(chain_block()),
            (2, 1) if self.stem() > 0 => Some(repeater(self.stem())),
            (2.., 1) => Some(self.wire(local_x, frame)),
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
            (1, 2) => Some(Self::node_wire(frame)),
            (0, 0) => Some(inst_block(cap, || BlockState::AIR)),
            (0, 1) => Some(note_block(cap, || BlockState::AIR)),
            _ => None,
        };
        match (local_x, *self) {
            (2.., _) => stem(),
            (0 | 1, Sink { cap, .. }) => sink(cap),
            (0 | 1, Node { cap, .. }) => node(cap),
            _ => unreachable!(),
        }
    }

    fn size_with(&self, frame: Frame) -> BlockSize {
        counts(frame.width, 3, 1)
    }

    /// The blocks a turn can draw: its stem repeater, the wire it rides on, and
    /// one note and instrument block per stored tone.
    fn block_palette_with(&self, out: &mut HashSet<BlockState>, frame: Frame) {
        use Facing::East;
        out.insert(chain_block());
        for local_x in 2..=frame.width - 1 {
            out.insert(self.wire(local_x, frame));
        }
        if matches!(self, Self::Node { .. }) {
            out.insert(Self::node_wire(frame));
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

/// The turn's context: the width its row spans and which way that row faces.
#[derive(Clone, Copy)]
struct Frame {
    width: i32,
    south_bound: bool,
}
