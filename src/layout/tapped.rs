//! Tapped delay line layout for NBS song projection.

use super::base::{signed, size_of};
use super::blocks::{Facing, ToneBlocks, WireConn, chain_block, observer};
use super::blocks::{redstone_torch, repeater, wire_state};
use super::compact::Row;
use super::compose::{
    Arranged, EdgeArranged, EvenlyArranged, Reverse, Sequence, Sequenced, WithFloor,
};
use super::tap::Tap;
use super::{Axis, Layout, LayoutExt};
use crate::{BlockPos, BlockSize, BlockState, RedStoneTick, analysis::BoundedTec};
use rsnbs::note::{Instrument, Key, Tone};
use std::collections::HashSet;
use std::num::NonZero;

// TappedLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A direct descriptive structure for the translation equivalence class design:
/// a tapped delay line controls the repetition pattern, using the Compact layout
/// as its playing unit.
pub struct TappedLayout {
    /// The delay line section
    control: EdgeArranged<TapLine>,
    /// The playing section
    playing: Arranged<WithFloor<SpreadLine>>,
    /// The volume of the delay line section
    control_size: BlockPos,
    /// The volume of the playing section
    playing_size: BlockPos,
    /// The overall volume
    size: BlockSize,
}

impl TappedLayout {
    /// Builds the composite layout from bounded TEC data.
    ///
    /// Each TEC's offsets drive the tapped delay line (control unit); its bounded
    /// kernel drives the playing unit. With `balanced`, the playing lines spread
    /// their rows across the longest line's span, each row a column wider or
    /// narrower; otherwise every line keeps the base width.
    /// `max_gain` caps one tap's length; a larger gap is carried by several taps
    /// in a row, so no single tap grows past the cap.
    pub fn new<I: IntoIterator<Item = BoundedTec<Tone>>>(
        tecs: I,
        wrap_length: Option<NonZero<usize>>,
        gap: u32,
        max_gain: Option<u32>,
        full: bool,
        balanced: bool,
    ) -> Self {
        let mut tecs = tecs.into_iter().peekable();
        let mut layout_taps: Vec<TapLine> = Default::default();
        let mut layout_lines: Vec<Vec<Row>> = Default::default();
        let mut current_layer = 0u32;

        // kernel -> [(tap lines, compact rows)]
        while let Some(tec) = tecs.next() {
            let tec = tec.into_inner();
            let repeater_coarse = tec.min_gap().and_then(|gap| NonZero::new(gap / 2));
            let notes = tec
                .kernel
                .into_notes()
                .into_iter()
                .map(|(tick, tones)| (tick + current_layer * 2, tones))
                .flat_map(|(tick, tones)| tones.into_iter().map(move |tone| (tick, tone)));
            let rows: Vec<Row> = Row::new(notes, repeater_coarse, wrap_length).collect();

            // the bottom line carries the switch
            let switch = tecs.peek().is_none();
            layout_taps.push(TapLine::new(tec.scatter, repeater_coarse, switch, max_gain));
            layout_lines.push(rows);
            current_layer += 1;
        }

        // rows -> spread lines, aligned across the longest line
        let longest = layout_lines.iter().map(Vec::len).max().unwrap_or(0);
        let mut layout_compacts: Vec<WithFloor<SpreadLine>> = layout_lines
            .into_iter()
            .map(|rows| {
                let most = match balanced {
                    true => longest,
                    false => rows.len(),
                };
                WithFloor::new(SpreadLine::new(rows, most, gap), full)
            })
            .collect();

        // signal propagates upward, so lower layers need more delay
        layout_taps.reverse();
        layout_compacts.reverse();

        // arrange both sides
        let control = EdgeArranged::new(layout_taps, Axis::Elevation, 0, Axis::Easting.unit(), ());
        let playing = Arranged::new(layout_compacts, Axis::Elevation, 0, ());

        // composite bounding box
        let control_size = signed(control.size());
        let playing_size = signed(playing.size());
        let size = BlockPos::new(
            control_size.x + playing_size.x,
            control_size.y.max(playing_size.y),
            control_size.z.max(playing_size.z),
        );

        Self {
            control,
            playing,
            control_size,
            playing_size,
            size: size_of(size),
        }
    }
}

impl Layout<()> for TappedLayout {
    fn block_at_with(&self, pos: BlockPos, _ctx: ()) -> Option<BlockState> {
        let control = self.control_size;
        let side = pos.x < control.x;

        let (local, size) = match side {
            true => (pos, control),
            false => (pos - BlockPos::new(control.x, 0, 0), self.playing_size),
        };
        let dispatch = || match side {
            true => self.control.block_at(local),
            false => self.playing.block_at(local),
        };
        (local.y < size.y && local.z < size.z).then(dispatch)?
    }

    fn size_with(&self, _ctx: ()) -> BlockSize {
        self.size
    }

    /// The control lines and the playing units together.
    fn block_palette_with(&self, out: &mut HashSet<BlockState>, _ctx: ()) {
        self.control.block_palette_with(out, ());
        self.playing.block_palette_with(out, ());
    }
}

// TapLine
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A single TEC's tapped delay line.
pub struct TapLine {
    delays: Reverse<EvenlyArranged<Reverse<Tap>>>,
    anchor: BlockPos,
    switch: bool,
    size: BlockSize,
}

impl TapLine {
    /// Builds a TEC's line of taps, one per gap between its offsets.
    pub fn new<I: IntoIterator<Item = NonZero<RedStoneTick>>>(
        ticks: I,
        repeater_coarse: Option<NonZero<RedStoneTick>>,
        switch: bool,
        max_gain: Option<u32>,
    ) -> Self {
        // ticks -> taps
        let taps = ticks.into_iter().scan(0, |prev, tick| {
            let gap = NonZero::new(tick.get() - *prev).expect("a gap is positive");
            *prev = tick.get();
            Some(Tap::row(gap, repeater_coarse, max_gain))
        });
        let taps = taps.flatten();
        // taps -> layouts
        let taps = taps.map(|tap| Reverse::new(tap, Axis::Easting.unit(), ()));
        let delays = EvenlyArranged::new(taps, BlockPos::new(0, 0, 2), ());
        let delays = Reverse::new(delays, Axis::Easting.unit(), ());
        // layout
        let inner = delays.size();
        let width = inner.x.max(if switch { 5 } else { 2 });
        let size = BlockSize::new(width, 4, inner.z + 1);
        let anchor = BlockPos::new(i32::try_from(width - inner.x).unwrap(), 0, 1);

        Self {
            anchor,
            switch,
            size,
            delays,
        }
    }

    fn port(&self, pos: BlockPos) -> Option<BlockState> {
        use WireConn::*;
        let local_easting = signed(self.size).x - pos.x - 1;
        let local_elevation = pos.y;
        let port_wire = || {
            let switch_south = if self.switch { Idle } else { Side };
            let switch_west = if self.switch { Side } else { Idle };
            wire_state(switch_west, Side, Idle, switch_south, "0")
        };

        match (local_easting, local_elevation) {
            (1, 3) => Some(redstone_torch(Option::None::<&'static str>, true)),
            (0, 1) | (1, 2) => Some(chain_block()),
            (0, 2) => Some(port_wire()),
            (1..=4, 1) if self.switch => Some(chain_block()),
            (2, 2) if self.switch => Some(repeater("4", Facing::East, false, false)),
            (3, 2) if self.switch => Some(observer("west")),
            (4, 2) if self.switch => Some(Self::switch_button()),
            (1, 0) if !self.switch => Some(chain_block()),
            (1, 1) if !self.switch => Some(redstone_torch(Option::None::<&'static str>, false)),
            _ => Option::None,
        }
    }

    /// The switch's source button: a bass-drum note block.
    fn switch_button() -> BlockState {
        let tone = Tone::new(Instrument::BassDrum, Key::from_minecraft_note(0).unwrap());
        tone.note_block_state().unwrap_or_else(chain_block)
    }
}

impl Layout<()> for TapLine {
    fn block_at_with(&self, pos: BlockPos, ctx: ()) -> Option<BlockState> {
        match pos.z == 0 {
            true => self.port(pos),
            false => self.delays.get_block_with(pos - self.anchor, ctx),
        }
    }

    fn size_with(&self, _ctx: ()) -> BlockSize {
        self.size
    }

    /// The port's fixed hardware, plus every delay element's palette.
    fn block_palette_with(&self, out: &mut HashSet<BlockState>, ctx: ()) {
        use WireConn::*;
        let (switch_west, switch_south) = match self.switch {
            true => (Side, Idle),
            false => (Idle, Side),
        };
        out.extend([
            chain_block(),
            redstone_torch(Option::None::<&'static str>, true),
            redstone_torch(Option::None::<&'static str>, false),
            wire_state(switch_west, Side, Idle, switch_south, "0"),
            repeater("4", Facing::East, false, false),
            observer("west"),
            Self::switch_button(),
        ]);
        self.delays.block_palette_with(out, ctx);
    }
}

// SpreadLine
//
// ++++++++++++============++++++++++++============++++++++++++============

/// One track's rows spread across the span the longest track covers.
///
/// Every row keeps its own width, shared out evenly and rounded, so the first
/// and last rows stay flush with the longest track instead of drifting by
/// rounding. A row's width follows from its slot, so none is carried along.
pub struct SpreadLine {
    /// The rows on their lattice, placed and addressed by [`Spread`].
    rows: Sequenced<Slot, Spread>,
    /// The lattice every row measures itself against.
    spread: Spread,
    /// The line's box, the lead of its first row cut away.
    size: BlockSize,
}

impl SpreadLine {
    /// Spreads `rows` over the span `most` rows cover at `gap` blocks each, a
    /// line of `most` rows keeping the base width `4 + gap`.
    pub fn new(rows: Vec<Row>, most: usize, gap: u32) -> Self {
        let empty = rows.is_empty();
        let span =
            i32::try_from(most.saturating_sub(1)).unwrap() * (i32::try_from(gap).unwrap() + 2);
        let spread = Spread {
            gaps: rows.len().saturating_sub(1),
            span,
        };
        let slots = rows.into_iter().enumerate().map(|(index, row)| {
            let anchor = BlockPos::new(spread.anchor(index), 0, 0);
            (anchor, Slot { index, row })
        });
        let rows = Sequenced::new(slots, spread, spread);
        let mut size = rows.size_with(spread);
        size.x = match empty {
            true => 0,
            false => u32::try_from(span + 3).unwrap(),
        };
        Self { rows, spread, size }
    }
}

impl Layout<()> for SpreadLine {
    fn block_at_with(&self, pos: BlockPos, _ctx: ()) -> Option<BlockState> {
        // the first row leads in by a turn the box cuts away
        let lead = -self.spread.anchor(0);
        self.rows
            .block_at_with(pos + BlockPos::new(lead, 0, 0), self.spread)
    }

    fn size_with(&self, _ctx: ()) -> BlockSize {
        self.size
    }

    /// Every row's palette, each read at its own width.
    fn block_palette_with(&self, out: &mut HashSet<BlockState>, _ctx: ()) {
        self.rows.block_palette_with(out, self.spread);
    }
}

// Slot
//
// ++++++++++++============++++++++++++============++++++++++++============

/// One row of a spread line with the slot it takes, so its width is read from
/// the lattice rather than carried along.
struct Slot {
    /// Which slot of the line the row takes.
    index: usize,
    /// The row itself.
    row: Row,
}

impl Layout<Spread> for Slot {
    fn block_at_with(&self, pos: BlockPos, spread: Spread) -> Option<BlockState> {
        self.row.get_block_with(pos, spread.width(self.index))
    }

    fn size_with(&self, spread: Spread) -> BlockSize {
        self.row.size_with(spread.width(self.index))
    }

    fn block_palette_with(&self, out: &mut HashSet<BlockState>, spread: Spread) {
        self.row.block_palette_with(out, spread.width(self.index));
    }
}

// Spread
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The lattice a spread line sits on: `gaps` steps adding up to `span` columns,
/// each rounded so neighbours stay within a column of each other.
#[derive(Clone, Copy)]
struct Spread {
    /// Steps between neighbouring rows, one fewer than the rows.
    gaps: usize,
    /// Columns the steps add up to.
    span: i32,
}

impl Spread {
    /// The far edge of slot `i`: the share of the span rounded to it, halves
    /// toward zero so the inverse stays exact.
    fn far(&self, i: usize) -> i32 {
        let gaps = i64::try_from(self.gaps).unwrap();
        let step = i64::try_from(i.min(self.gaps)).unwrap();
        let span = i64::from(self.span);
        let far = match gaps {
            0 => 0,
            _ => (2 * step * span + gaps - 1) / (2 * gaps),
        };
        i32::try_from(far).unwrap()
    }

    /// The width slot `i` is drawn at: its own step plus the two columns it
    /// shares with the next row.
    fn width(&self, i: usize) -> u32 {
        let last = self.gaps;
        let near = self.far(i.min(last.saturating_sub(1)));
        let far = self.far((i + 1).min(last));
        let width = match last {
            0 => self.span + 3,
            _ => far - near + 2,
        };
        u32::try_from(width).unwrap()
    }

    /// The anchor of slot `i`: its row's near corner, its lead behind the far
    /// edge's joints.
    fn anchor(&self, i: usize) -> i32 {
        match i {
            0 => 3 - i32::try_from(self.width(0)).unwrap(),
            _ => self.far(i - 1) + 1,
        }
    }
}

impl Sequence for Spread {
    /// The row whose joints have reached `pos`, then the one it took over from.
    fn candidates(&self, pos: BlockPos) -> impl IntoIterator<Item = usize> {
        let span = i64::from(self.span);
        let gaps = i64::try_from(self.gaps).unwrap();
        let reached = match span * gaps {
            0 => 0,
            _ => ((2 * i64::from(pos.x) - 1) * gaps).div_euclid(2 * span),
        };
        let ahead = usize::try_from((reached + 1).clamp(0, gaps)).unwrap();
        let behind = (reached >= 0).then(|| usize::try_from(reached.min(gaps)).unwrap());
        [Some(ahead), behind.filter(|behind| *behind != ahead)]
            .into_iter()
            .flatten()
    }
}
