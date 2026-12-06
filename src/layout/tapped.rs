//! Tapped delay line layout for NBS song projection.

use super::base::{signed, size_of};
use super::blocks::{Facing, ToneBlocks, WireConn, chain_block, observer};
use super::blocks::{redstone_torch, repeater, wire_state};
use super::compact::{Row, RowLayout};
use super::compose::{ClippedCombinator, EvenlyArrangedCombinator, ReverseCombinator};
use super::compose::{Sequence, SequencedCombinator, WithFloorCombinator};
use super::tap::TapTemplate;
use super::{Axis, Layout};
use crate::{BlockPos, BlockSize, BlockState, RedStoneTick, analysis::BoundedTec};
use rsnbs::note::{Instrument, Key, Tone};
use std::{collections::HashSet, num::NonZero};

// TappedLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A tapped delay line driving one compact playing line per TEC layer.
pub struct TappedLayout {
    /// The delay line section.
    control: ReverseCombinator<EvenlyArrangedCombinator<ReverseCombinator<TapLineLayout>>>,
    /// The playing section.
    playing: EvenlyArrangedCombinator<WithFloorCombinator<SpreadLineLayout>>,
    /// Extent of the delay line section.
    control_size: BlockPos,
    /// Extent of the playing section.
    playing_size: BlockPos,
    /// Extent of the whole layout.
    size: BlockSize,
}

impl TappedLayout {
    /// Builds the composite layout; panics if a TEC scatter gap is below 4 rt.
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
        full_floor: bool,
        balanced: bool,
    ) -> Self {
        // empty TECs contribute no layer
        let mut tecs = tecs
            .into_iter()
            .filter(|tec| !tec.kernel.is_empty())
            .peekable();
        let mut layers: Vec<Layer> = Default::default();
        let mut current_layer = 0u32;

        // kernel -> one layer per TEC, its control line paired with its rows
        while let Some(tec) = tecs.next() {
            let tec = tec.into_inner();
            let gap = tec.min_gap();
            assert!(
                gap.is_none_or(|gap| gap >= 4),
                "tapped layout needs scatter gaps of at least 4 rt, got {gap:?}"
            );
            let repeater_coarse = gap.and_then(|gap| NonZero::new(gap / 2));
            let notes = tec
                .kernel
                .into_notes()
                .into_iter()
                .map(|(tick, tones)| (tick + current_layer * 2, tones))
                .flat_map(|(tick, tones)| tones.into_iter().map(move |tone| (tick, tone)));
            let rows: Vec<Row> = Row::new(notes, repeater_coarse, wrap_length).collect();

            // the bottom line carries the switch
            let switch = tecs.peek().is_none();
            let tap = TapLineLayout::new(tec.scatter, switch, max_gain);
            layers.push(Layer { tap, rows });
            current_layer += 1;
        }

        // rows -> spread lines, aligned across the longest line
        let longest = layers
            .iter()
            .map(|layer| layer.rows.len())
            .max()
            .unwrap_or(0);

        // signal propagates upward, so lower layers need more delay
        layers.reverse();
        let (layout_taps, layout_compacts): (Vec<_>, Vec<_>) = layers
            .into_iter()
            .map(|layer| {
                let rows = layer.rows.len();
                let max_rows = if balanced { longest } else { rows };
                let playing = SpreadLineLayout::new(layer.rows, max_rows, gap);
                let playing = WithFloorCombinator::new(playing, full_floor);
                (layer.tap, playing)
            })
            .unzip();

        // arrange both sides
        let east = Axis::Easting.unit();
        let taps = layout_taps.into_iter();
        let taps = taps.map(|tap| ReverseCombinator::new(tap, east));
        // every tap line is 4 blocks tall
        let pitch = BlockPos::new(0, TapLineLayout::HEIGHT as i32, 0);
        let taps = EvenlyArrangedCombinator::new(taps, pitch);
        let control = ReverseCombinator::new(taps, east);
        // every playing line is 4 tall: three row layers plus its floor
        let playing = EvenlyArrangedCombinator::new(layout_compacts, BlockPos::new(0, 4, 0));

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

impl Layout for TappedLayout {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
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
        (local.x < size.x && local.y < size.y && local.z < size.z).then(dispatch)?
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The control lines and the playing units together.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.control.block_palette(out);
        self.playing.block_palette(out);
    }
}

/// One TEC's contribution: its control line and its playing rows.
struct Layer {
    /// The tap line delaying this layer's scatter.
    tap: TapLineLayout,
    /// The rows its kernel plays.
    rows: Vec<Row>,
}

// TapLineLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A single TEC's tapped delay line.
pub struct TapLineLayout {
    delays: ReverseCombinator<EvenlyArrangedCombinator<ReverseCombinator<TapTemplate>>>,
    anchor: BlockPos,
    has_switch: bool,
    size: BlockSize,
}

impl TapLineLayout {
    /// Height of every tap line.
    const HEIGHT: u32 = 4;

    /// Builds a TEC's line of taps, one per gap between its offsets.
    pub fn new<I: IntoIterator<Item = NonZero<RedStoneTick>>>(
        offsets: I,
        has_switch: bool,
        max_gain: Option<u32>,
    ) -> Self {
        // offsets -> taps
        let taps = offsets.into_iter().scan(0, |prev, tick| {
            let gap = NonZero::new(tick.get() - *prev).expect("a gap is positive");
            *prev = tick.get();
            Some(TapTemplate::row(gap, max_gain))
        });
        let taps = taps.flatten();
        // taps -> layouts
        let taps = taps.map(|tap| ReverseCombinator::new(tap, Axis::Easting.unit()));
        let delays = EvenlyArrangedCombinator::new(taps, BlockPos::new(0, 0, 2));
        let delays = ReverseCombinator::new(delays, Axis::Easting.unit());
        // layout
        let inner = delays.size();
        let width = inner.x.max(if has_switch { 5 } else { 2 });
        let size = BlockSize::new(width, Self::HEIGHT, inner.z + 1);
        let anchor = BlockPos::new(i32::try_from(width - inner.x).unwrap(), 0, 1);

        Self {
            anchor,
            has_switch,
            size,
            delays,
        }
    }

    fn port(&self, pos: BlockPos) -> Option<BlockState> {
        use WireConn::*;
        let local_easting = signed(self.size).x - pos.x - 1;
        let local_elevation = pos.y;
        let port_wire = || {
            let switch_south = if self.has_switch { Idle } else { Side };
            let switch_west = if self.has_switch { Side } else { Idle };
            wire_state(switch_west, Side, Idle, switch_south, "0")
        };

        match (local_easting, local_elevation) {
            (1, 3) => Some(redstone_torch(Option::None::<&'static str>, true)),
            (0, 1) | (1, 2) => Some(chain_block()),
            (0, 2) => Some(port_wire()),
            (1..=4, 1) if self.has_switch => Some(chain_block()),
            (2, 2) if self.has_switch => Some(repeater("4", Facing::East, false, false)),
            (3, 2) if self.has_switch => Some(observer("west")),
            (4, 2) if self.has_switch => Some(Self::switch_button()),
            (1, 0) if !self.has_switch => Some(chain_block()),
            (1, 1) if !self.has_switch => Some(redstone_torch(Option::None::<&'static str>, false)),
            _ => Option::None,
        }
    }

    /// The switch's source button: a bass-drum note block.
    fn switch_button() -> BlockState {
        let tone = Tone::new(Instrument::BassDrum, Key::from_minecraft_note(0).unwrap());
        tone.note_block_state().unwrap_or_else(chain_block)
    }
}

impl Layout for TapLineLayout {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        match pos.z == 0 {
            true => self.port(pos),
            false => self.delays.get_block(pos - self.anchor),
        }
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The port's fixed hardware, plus every delay element's palette.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        use WireConn::*;
        let (switch_west, switch_south) = match self.has_switch {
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
        self.delays.block_palette(out);
    }
}

// TODO: The code below is a temporary AI implementation; I plan to make the
//       discrete spacing a generic layout later -kemiamu

// SpreadLineLayout
//
// ++++++++++++============++++++++++++============++++++++++++============

/// One track's rows spread across the span the longest track covers.
///
/// Rows share one lattice, so the first and last stay flush with the longest
/// track instead of drifting by rounding.
pub struct SpreadLineLayout {
    /// The rows on their lattice, the first row's lead clipped away.
    rows: ClippedCombinator<SequencedCombinator<RowLayout, Spread>>,
}

impl SpreadLineLayout {
    /// Spreads `rows` over the `max_rows` lattice at `gap`; panics if too many rows.
    pub fn new(rows: Vec<Row>, max_rows: usize, gap: u32) -> Self {
        assert!(
            max_rows >= rows.len(),
            "spread line max_rows {max_rows} cannot cover {} rows",
            rows.len()
        );
        let step = i32::try_from(gap).unwrap() + 2;
        let span = i32::try_from(max_rows.saturating_sub(1)).unwrap() * step;
        let spread = Spread {
            rows: rows.len(),
            gaps: rows.len().saturating_sub(1),
            span,
        };
        let lead = -spread.anchor(0);
        let slots = rows.into_iter().enumerate().map(|(index, row)| {
            let anchor = BlockPos::new(spread.anchor(index), 0, 0);
            (anchor, RowLayout::new(row, spread.width(index)))
        });
        let rows = SequencedCombinator::new(slots, spread);
        let rows = ClippedCombinator::new(rows, BlockPos::new(lead, 0, 0));
        Self { rows }
    }
}

impl Layout for SpreadLineLayout {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.rows.block_at(pos)
    }

    fn size(&self) -> BlockSize {
        self.rows.size()
    }

    /// Every row's palette, each at its own width.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.rows.block_palette(out);
    }
}

// Spread
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The lattice a spread line sits on: `rows` rows and `gaps` steps adding up to
/// `span` columns, each rounded so neighbours stay within a column of each
/// other. An empty line has no rows and no candidates.
#[derive(Clone, Copy)]
struct Spread {
    /// Rows on the lattice; zero when the line is empty.
    rows: usize,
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

    /// The anchor of slot `i`: the near corner of its row.
    fn anchor(&self, i: usize) -> i32 {
        self.anchor0() + self.far(i)
    }

    /// The anchor of the first row: its lead hangs behind the far edge's joints.
    fn anchor0(&self) -> i32 {
        3 - i32::try_from(self.width(0)).unwrap()
    }
}

impl Sequence for Spread {
    /// The rows that may cover `pos`, widened by a neighbour on each side since
    /// a rounded step can push a row a column past its own share.
    fn candidates(&self, pos: BlockPos) -> impl IntoIterator<Item = usize> {
        let offset = i64::from(pos.x - self.anchor0());
        let gaps = self.gaps as i64;
        let reached = match self.rows == 0 || self.span == 0 {
            true => 0,
            false => offset * gaps / i64::from(self.span),
        };
        let row = |i: i64| usize::try_from(i.clamp(0, gaps)).unwrap();
        (self.rows > 0)
            .then_some([row(reached - 1), row(reached), row(reached + 1)])
            .into_iter()
            .flatten()
    }
}
