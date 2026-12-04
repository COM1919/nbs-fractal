//! Composite layouts: wrappers that position other layouts relative to one
//! another, and the floor they may stand on.

use super::base::{Axis, Layout, Mask, signed, size_of};
use crate::{BlockPos, BlockSize, BlockState};
use std::collections::HashSet;

// ArrangedCombinator & EdgeArrangedCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A layout wrapper that arranges sub-layouts along an [`Axis`].
///
/// Each item is anchored `gap` past the far edge of the previous one, so the
/// edge-to-edge spacing is fixed regardless of item size. A negative `gap`
/// pulls items together: they overlap, and a later item covers an earlier one
/// wherever both draw. The arrangement is shifted so its bounding box starts at
/// the origin even when negative gaps push anchors backwards.
///
/// Query cost is O(log n) with `n` the number of sub-layouts while the anchors
/// stay ordered along the axis, which every non-negative `gap` guarantees. A
/// `gap` negative enough to reverse the anchors falls back to a linear scan.
pub struct ArrangedCombinator<L> {
    bands: Vec<(L, BlockPos)>,
    /// Anchor of each band along the arrangement axis, in band order.
    starts: Vec<i32>,
    /// Running maximum of the far edges along the axis, for interval lookup.
    ends: Vec<i32>,
    /// Whether `starts` is non-decreasing and can be binary-searched.
    ordered: bool,
    axis: Axis,
    size: BlockSize,
}

impl<L> ArrangedCombinator<L> {
    /// Places `layouts` along `axis`, each anchored `gap` past the far edge of
    /// the previous one.
    pub fn new<I>(layouts: I, axis: Axis, gap: i32) -> Self
    where
        I: IntoIterator<Item = L>,
        L: Layout,
    {
        let unit: Mask = axis.unit();
        let mut cursor: i32 = 0;
        let mut start_min: i32 = 0;
        let mut far_max: i32 = 0;
        let mut extent: BlockPos = BlockPos::ORIGIN;
        let mut placed = Vec::new();

        for layout in layouts {
            let size = signed(layout.size());
            let start = cursor;
            let far = start + unit.dot(size);
            cursor = far + gap;
            start_min = start_min.min(start);
            far_max = far_max.max(far);
            extent = extent.max(size);
            placed.push((layout, start, far));
        }

        let shift = -start_min;
        let mut starts = Vec::with_capacity(placed.len());
        let mut ends = Vec::with_capacity(placed.len());
        let mut reach = i32::MIN;
        let mut bands = Vec::with_capacity(placed.len());
        for (layout, start, far) in placed {
            let start = start + shift;
            let far = far + shift;
            reach = reach.max(far);
            starts.push(start);
            ends.push(reach);
            bands.push((layout, unit * start));
        }
        let ordered = starts.windows(2).all(|pair| pair[0] <= pair[1]);

        let span = far_max - start_min;
        let size = match axis {
            Axis::Easting => BlockPos::new(span, extent.y, extent.z),
            Axis::Elevation => BlockPos::new(extent.x, span, extent.z),
            Axis::Southing => BlockPos::new(extent.x, extent.y, span),
        };
        Self {
            bands,
            starts,
            ends,
            ordered,
            axis,
            size: size_of(size),
        }
    }
}

impl<L: Layout> Layout for ArrangedCombinator<L> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let along = self.axis.unit().dot(pos);
        let (first, last) = match self.ordered {
            true => (
                self.ends.partition_point(|&far| far <= along),
                self.starts.partition_point(|&start| start <= along),
            ),
            false => (0, self.bands.len()),
        };
        (first..last).rev().find_map(|index| {
            let (layout, anchor) = &self.bands[index];
            layout.get_block(pos - *anchor)
        })
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The union of every band's palette.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        for (layout, _) in &self.bands {
            layout.block_palette(out);
        }
    }
}

/// Like [`ArrangedCombinator`], but aligns sub-layouts by their far-edge on cross-axes.
pub struct EdgeArrangedCombinator<L>(ReverseCombinator<ArrangedCombinator<ReverseCombinator<L>>>);

impl<L> EdgeArrangedCombinator<L> {
    /// `align` is passed to both inner (per-sub-layout) and outer (whole) ReverseCombinator.
    pub fn new<I>(layouts: I, axis: Axis, gap: i32, align: Mask) -> Self
    where
        I: IntoIterator<Item = L>,
        L: Layout,
    {
        let reversed = layouts
            .into_iter()
            .map(|l| ReverseCombinator::new(l, align));
        let arranged = ArrangedCombinator::new(reversed, axis, gap);
        Self(ReverseCombinator::new(arranged, align))
    }
}

impl<L: Layout> Layout for EdgeArrangedCombinator<L> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.0.block_at(pos)
    }

    fn size(&self) -> BlockSize {
        self.0.size()
    }

    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.0.block_palette(out)
    }
}

// SequencedCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The spatial address scheme of a sequence of sub-layouts: given a position, it
/// yields the indices of the entries that may cover it, highest priority first.
///
/// Equal spacing, growing steps and grids are all just different schemes, so the
/// container below depends on nothing else. The indices are expected in range for
/// the items the container was given; a container skips the ones that are not.
pub trait Sequence {
    /// Indices that may cover `pos`, highest priority first.
    fn candidates(&self, pos: BlockPos) -> impl IntoIterator<Item = usize>;
}

/// Places each sub-layout at the anchor given with it, in the order its
/// [`Sequence`] yields them.
///
/// Anchors live in anchor space and may be negative; the box shifts so the least
/// anchor sits at the origin and spans the least size containing the origin and
/// every anchored item, and the sequence is asked in that same anchor space.
/// Query cost is O(k) with `k` the candidates a position yields, independent of
/// the item count.
pub struct SequencedCombinator<L, K> {
    /// Sub-layouts with the anchor each is placed at.
    items: Vec<(BlockPos, L)>,
    /// The spatial address scheme over those items.
    sequence: K,
    /// Anchor-space shift: added to a box position before the sequence is asked.
    origin: BlockPos,
    /// Bounding box size, zero when empty.
    size: BlockSize,
}

impl<L, K> SequencedCombinator<L, K> {
    /// Places `items` at their anchors, as `sequence` addresses them, over the
    /// least box containing the anchor-space origin and every anchored item.
    pub fn new<I>(items: I, sequence: K) -> Self
    where
        I: IntoIterator<Item = (BlockPos, L)>,
        L: Layout,
    {
        let items = Vec::from_iter(items);
        let (origin, far) = items
            .iter()
            .map(|(anchor, item)| (*anchor, *anchor + signed(item.size())))
            .fold(
                (BlockPos::ORIGIN, BlockPos::ORIGIN),
                |(anchor, far), (a, f)| (anchor.min(a), far.max(f)),
            );
        Self {
            items,
            sequence,
            origin,
            size: size_of(far - origin),
        }
    }
}

impl<L, K> Layout for SequencedCombinator<L, K>
where
    L: Layout,
    K: Sequence,
{
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let world = pos + self.origin;
        self.sequence.candidates(world).into_iter().find_map(|i| {
            let (anchor, item) = self.items.get(i)?;
            item.get_block(world - *anchor)
        })
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The union of every item's palette.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        for (_, item) in &self.items {
            item.block_palette(out);
        }
    }
}

// EvenlyArrangedCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// Evenly arranges sub-layouts along the direction of `pitch`: item `i` is
/// anchored at `i * pitch`, a monotone linear lattice of equal spacing.
///
/// Query cost is O(k) with `k` the candidate window width, independent of
/// the item count. The window is the least that still reaches every item's
/// covering cell, so `k` is minimal. `pitch` must be non-zero; an empty
/// arrangement covers nothing and reports zero size.
pub struct EvenlyArrangedCombinator<L> {
    /// Sub-layouts in lattice order; item `i` sits at `i * pitch`.
    items: Vec<L>,
    /// Non-zero step between item anchors.
    pitch: BlockPos,
    /// Shift so indices can go negative: `min(pitch, 0) * (len - 1)`.
    anchor: BlockPos,
    /// `pitch.dot(pitch)`, always positive.
    spacing: i32,
    /// Least `pitch.dot(local_pos - i * pitch)` over the integer points of one
    /// item box, so `top` never overshoots the highest covering item.
    bias: i32,
    /// Least candidate window width minus one that still reaches the highest
    /// covering item, `floor((L - M) / spacing)` with `L = |pitch|.extent` and
    /// `M = |pitch|.ones`.
    span: i32,
    /// Bounding box size: `pitch.abs() * (len - 1) + extent`, zero when empty.
    size: BlockSize,
}

impl<L> EvenlyArrangedCombinator<L> {
    /// Places item `i` at `i * pitch`, which must be non-zero.
    pub fn new<I>(items: I, pitch: BlockPos) -> Self
    where
        I: IntoIterator<Item = L>,
        L: Layout,
    {
        assert!(pitch != BlockPos::ORIGIN, "pitch must be non-zero");
        let items = Vec::from_iter(items);
        let extent = items
            .iter()
            .map(|item| signed(item.size()))
            .fold(BlockPos::ORIGIN, BlockPos::max);
        let far = (items.len() as i32 - 1).max(0);

        let inner = (extent - BlockPos::new(1, 1, 1)).max(BlockPos::ORIGIN);
        let fore = pitch.max(BlockPos::ORIGIN);
        let back = (-pitch).max(BlockPos::ORIGIN);
        let spacing = pitch.dot(pitch);

        let ahead = fore.dot(inner);
        let behind = back.dot(inner);
        Self {
            items,
            pitch,
            anchor: -(back * far),
            spacing,
            bias: -behind,
            span: (ahead + behind) / spacing,
            size: size_of(pitch.abs() * far + extent),
        }
    }
}

impl<L: Layout> Layout for EvenlyArrangedCombinator<L> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let local_pos = pos + self.anchor;
        let offset = self.pitch.dot(local_pos);
        let top = (offset - self.bias)
            .div_euclid(self.spacing)
            .min(self.items.len() as i32 - 1);
        let bottom = (top - self.span).max(0);
        (bottom..=top)
            .rev()
            .find_map(|i| self.items[i as usize].get_block(local_pos - self.pitch * i))
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The union of every item's palette.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        for item in &self.items {
            item.block_palette(out);
        }
    }
}

/// Borrows the items in lattice order.
impl<L> AsRef<[L]> for EvenlyArrangedCombinator<L> {
    fn as_ref(&self) -> &[L] {
        self.items.as_ref()
    }
}

// OverlaidCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// Overlaps two positioned sub-layouts, the first covering the second, where a
/// non-negative anchor is an offset from the origin and a negative one an
/// offset from `size + 1`.
pub struct OverlaidCombinator<A, B> {
    first: (BlockPos, A),
    second: (BlockPos, B),
    size: BlockSize,
}

impl<A, B> OverlaidCombinator<A, B> {
    /// Lays `first` over `second` at the given anchors; panics if one overflows `size`.
    pub fn new(
        first_anchor: BlockPos,
        first: A,
        second_anchor: BlockPos,
        second: B,
        size: BlockSize,
    ) -> Self
    where
        A: Layout,
        B: Layout,
    {
        fn anchor(anchor: BlockPos, inner: BlockSize, size: BlockSize) -> BlockPos {
            let (inner, size) = (signed(inner), signed(size));
            let axis = |a: i32, i: i32, s: i32| if a < 0 { s - i + a + 1 } else { a };
            let x = axis(anchor.x, inner.x, size.x);
            let y = axis(anchor.y, inner.y, size.y);
            let z = axis(anchor.z, inner.z, size.z);
            BlockPos::new(x, y, z)
        }
        fn fit(child: &str, anchor: BlockPos, inner: BlockSize, size: BlockSize) {
            let (start, inner, size) = (anchor, signed(inner), signed(size));
            let axes = [
                ("x", start.x, inner.x, size.x),
                ("y", start.y, inner.y, size.y),
                ("z", start.z, inner.z, size.z),
            ];
            let overflow = axes
                .into_iter()
                .find(|(_, start, span, bound)| *start < 0 || *start + *span > *bound);
            assert!(
                overflow.is_none(),
                "OverlaidCombinator {child} child overflows its box: {overflow:?}"
            );
        }
        let (first_size, second_size) = (first.size(), second.size());
        let first_anchor = anchor(first_anchor, first_size, size);
        let second_anchor = anchor(second_anchor, second_size, size);
        fit("first", first_anchor, first_size, size);
        fit("second", second_anchor, second_size, size);
        Self {
            first: (first_anchor, first),
            second: (second_anchor, second),
            size,
        }
    }
}

impl<A: Layout, B: Layout> Layout for OverlaidCombinator<A, B> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let (anchor, layout) = &self.first;
        layout.get_block(pos - *anchor).or_else(|| {
            let (anchor, layout) = &self.second;
            layout.get_block(pos - *anchor)
        })
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The union of both sub-layouts' palettes.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.first.1.block_palette(out);
        self.second.1.block_palette(out);
    }
}

// ReverseCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// Mirror-reverse a layout along given axes. Block facing unchanged:
/// the layout has no block-internal facing transform, so the block's own
/// orientation state is never dictated by it.
pub struct ReverseCombinator<L> {
    /// The wrapped layout; queries are mirrored into its local space.
    layout: L,
    /// Per-axis mirror offset `sign * (size - 1)`.
    bias: BlockPos,
    /// Per-axis mirror factor: `-1` on reversed axes, `+1` elsewhere.
    factor: BlockPos,
}

impl<L> ReverseCombinator<L> {
    /// Mirrors `layout` on the axes that `sign` marks.
    pub fn new(layout: L, sign: Mask) -> Self
    where
        L: Layout,
    {
        let bias = sign * (signed(layout.size()) - BlockPos::new(1, 1, 1));
        let factor = BlockPos::new(1, 1, 1) - sign * 2;
        Self {
            layout,
            bias,
            factor,
        }
    }
}

impl<L: Layout> Layout for ReverseCombinator<L> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let orig = BlockPos::new(
            self.bias.x + self.factor.x * pos.x,
            self.bias.y + self.factor.y * pos.y,
            self.bias.z + self.factor.z * pos.z,
        );
        self.layout.block_at(orig)
    }

    fn size(&self) -> BlockSize {
        self.layout.size()
    }

    /// The inner palette: mirroring moves cells, it draws no new block.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.layout.block_palette(out)
    }
}

// WithFloorCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A layout wrapper that adds a floor layer beneath another layout.
pub struct WithFloorCombinator<L> {
    layout: L,
    full_floor: bool,
}

impl<L> WithFloorCombinator<L> {
    /// Whether the floor fully covers the entire bounding box.
    /// When `false`, only positions with a gravity block above get a floor.
    pub fn new(layout: L, full_floor: bool) -> Self {
        Self { layout, full_floor }
    }
}

impl<L: Layout> Layout for WithFloorCombinator<L> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let inner = |pos: BlockPos| self.layout.block_at(pos);
        match pos.y {
            0 if self.full_floor => Some(floor_block()),
            0 => inner(pos)
                .filter(|b| b.needs_floor())
                .map(|_| floor_block()),
            _ => inner(BlockPos::new(pos.x, pos.y - 1, pos.z)),
        }
    }

    fn size(&self) -> BlockSize {
        let size = self.layout.size();
        BlockSize::new(size.x, size.y + 1, size.z)
    }

    /// The inner palette plus the floor block, the only block this wrapper adds
    /// on top of what the inner layout draws.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.layout.block_palette(out);
        out.insert(floor_block());
    }
}

/// Whether a block state is a gravity block that needs floor support.
pub trait NeedsFloor {
    /// Whether this block state needs a floor to hold it up.
    fn needs_floor(&self) -> bool;
}

impl NeedsFloor for BlockState {
    fn needs_floor(&self) -> bool {
        self.name == "minecraft:sand"
    }
}

// ClippedCombinator
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A layout wrapper that clips the inner layout along each axis by `clip`.
///
/// A non-negative component `n` shifts the inner layout by `n` and shrinks
/// the size by `n`; a negative component keeps the inner layout in place and
/// shrinks the size by `-n`. Clipping away more than the box holds leaves it
/// empty rather than reversed.
pub struct ClippedCombinator<L> {
    layout: L,
    anchor: BlockPos,
    size: BlockSize,
}

impl<L> ClippedCombinator<L> {
    /// Clips `layout` by `clip` on each axis.
    pub fn new(layout: L, clip: BlockPos) -> Self
    where
        L: Layout,
    {
        let anchor = clip.max(BlockPos::ORIGIN);
        let size = (signed(layout.size()) - clip.abs()).max(BlockPos::ORIGIN);

        Self {
            layout,
            anchor,
            size: size_of(size),
        }
    }
}

impl<L: Layout> Layout for ClippedCombinator<L> {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.layout.block_at(pos + self.anchor)
    }

    fn size(&self) -> BlockSize {
        self.size
    }

    /// The inner palette: clipping only drops cells, it draws no new block.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.layout.block_palette(out)
    }
}

// Helpers
//
// ++++++++++++============++++++++++++============++++++++++++============

fn floor_block() -> BlockState {
    BlockState {
        name: "minecraft:gray_stained_glass".into(),
        properties: Default::default(),
    }
}

// Tests
//
// ++++++++++++============++++++++++++============++++++++++++============

#[cfg(test)]
mod tests {
    use super::*;

    /// A solid cuboid filling its whole box.
    struct SolidLayout(BlockPos);

    impl Layout for SolidLayout {
        fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
            self.contains(pos).then_some(BlockState::AIR)
        }

        fn size(&self) -> BlockSize {
            size_of(self.0)
        }
    }

    fn build(
        sizes: &[(i32, i32, i32)],
        pitch: (i32, i32, i32),
    ) -> EvenlyArrangedCombinator<SolidLayout> {
        let items = sizes
            .iter()
            .map(|&(x, y, z)| SolidLayout(BlockPos::new(x, y, z)));
        EvenlyArrangedCombinator::new(items, BlockPos::new(pitch.0, pitch.1, pitch.2))
    }

    /// Whether any item covers `pos`, by scanning the whole lattice.
    fn covered(arranged: &EvenlyArrangedCombinator<SolidLayout>, pos: BlockPos) -> bool {
        let local = pos + arranged.anchor;
        arranged
            .items
            .iter()
            .enumerate()
            .any(|(i, item)| item.get_block(local - arranged.pitch * i as i32).is_some())
    }

    /// Pitch and item sizes sweeping positive, negative, mixed and overlapping
    /// lattices.
    const CASES: [(&[(i32, i32, i32)], (i32, i32, i32)); 10] = [
        (&[(5, 1, 1); 4], (2, 0, 0)),
        (&[(5, 1, 1); 4], (-2, 0, 0)),
        (&[(5, 5, 1); 4], (1, 1, 0)),
        (&[(3, 3, 2); 4], (0, 0, 2)),
        (&[(3, 3, 2); 4], (0, 0, -2)),
        (&[(2, 6, 2); 4], (0, 4, 0)),
        (&[(5, 1, 1), (3, 1, 1), (7, 1, 1), (2, 1, 1)], (3, 0, 0)),
        (&[(4, 4, 3); 4], (2, 3, -1)),
        (&[(4, 4, 3); 4], (-2, -3, 1)),
        (&[(2, 5, 2); 4], (-1, -1, 2)),
    ];

    /// Every cell any item covers is found, so the window never misses.
    #[test]
    fn window_covers_every_item() {
        for &(sizes, pitch) in &CASES {
            let arranged = build(sizes, pitch);
            for pos in arranged.size().cartesian_positions() {
                let hit = arranged.get_block(pos).is_some();
                assert_eq!(hit, covered(&arranged, pos), "{pos:?} at {pitch:?}");
            }
        }
    }

    /// A solid cuboid drawing a block under a chosen name.
    struct NamedLayout(BlockPos, &'static str);

    impl Layout for NamedLayout {
        fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
            self.contains(pos).then(|| BlockState {
                name: self.1.into(),
                properties: Default::default(),
            })
        }

        fn size(&self) -> BlockSize {
            size_of(self.0)
        }
    }

    fn arrange(sizes: &[(i32, i32, i32)], gap: i32) -> ArrangedCombinator<SolidLayout> {
        let items = sizes
            .iter()
            .map(|&(x, y, z)| SolidLayout(BlockPos::new(x, y, z)));
        ArrangedCombinator::new(items, Axis::Easting, gap)
    }

    /// A negative gap overlaps adjacent items, the later one winning, on every
    /// arrangement axis; a gap more negative than the item extent reverses the
    /// anchors into the same origin-anchored box.
    #[test]
    fn negative_gap_overlaps_and_shifts_into_the_box() {
        let items = [
            NamedLayout(BlockPos::new(5, 1, 1), "minecraft:stone"),
            NamedLayout(BlockPos::new(5, 1, 1), "minecraft:dirt"),
        ];
        let arranged = ArrangedCombinator::new(items, Axis::Easting, -2);
        let name = |x| {
            arranged
                .get_block(BlockPos::new(x, 0, 0))
                .map(|block| block.name)
        };
        assert_eq!(arranged.size(), BlockSize::new(8, 1, 1));
        assert_eq!(name(2), Some("minecraft:stone".into()));
        assert_eq!(name(3), Some("minecraft:dirt".into()));
        assert_eq!(name(7), Some("minecraft:dirt".into()));
        assert_eq!(name(8), None);

        let vertical = [
            SolidLayout(BlockPos::new(1, 3, 1)),
            SolidLayout(BlockPos::new(1, 2, 1)),
        ];
        let arranged = ArrangedCombinator::new(vertical, Axis::Elevation, -1);
        assert_eq!(arranged.size(), BlockSize::new(1, 4, 1));
        assert!(arranged.get_block(BlockPos::new(0, 3, 0)).is_some());
        assert!(arranged.get_block(BlockPos::new(0, 4, 0)).is_none());

        let southing = [
            SolidLayout(BlockPos::new(1, 1, 3)),
            SolidLayout(BlockPos::new(1, 1, 2)),
        ];
        let arranged = ArrangedCombinator::new(southing, Axis::Southing, -1);
        assert_eq!(arranged.size(), BlockSize::new(1, 1, 4));
        assert!(arranged.get_block(BlockPos::new(0, 0, 3)).is_some());
        assert!(arranged.get_block(BlockPos::new(0, 0, 4)).is_none());

        let reversed = arrange(&[(1, 1, 1); 2], -5);
        assert_eq!(reversed.size(), BlockSize::new(5, 1, 1));
        assert!(reversed.get_block(BlockPos::new(0, 0, 0)).is_some());
        assert!(reversed.get_block(BlockPos::new(4, 0, 0)).is_some());
        assert!(reversed.get_block(BlockPos::new(1, 0, 0)).is_none());
    }

    /// Every covered cell of a signed gap matches a naive placement over the
    /// whole bounding box, including overlaps, reversed anchors, and an empty
    /// arrangement.
    #[test]
    fn signed_gap_matches_naive_placement() {
        const CASES: [(&[(i32, i32, i32)], i32); 6] = [
            (&[(5, 1, 1); 4], 2),
            (&[(5, 1, 1); 4], -2),
            (&[(1, 1, 1); 3], -5),
            (&[(6, 2, 4), (1, 5, 2), (3, 1, 1)], -4),
            (&[(2, 2, 2); 3], 0),
            (&[(4, 1, 1), (1, 4, 1), (2, 3, 2)], -1),
        ];
        let covered = |pos: BlockPos, sizes: &[(i32, i32, i32)], anchors: &[i32], first: i32| {
            let (x, y, z) = (pos.x, pos.y, pos.z);
            sizes.iter().enumerate().any(|(i, &(sx, sy, sz))| {
                let start = anchors[i] - first;
                let inside_x = (start..start + sx).contains(&x);
                let inside_y = (0..sy).contains(&y);
                let inside_z = (0..sz).contains(&z);
                inside_x && inside_y && inside_z
            })
        };
        for &(sizes, gap) in &CASES {
            let arranged = arrange(sizes, gap);

            let mut anchors = Vec::new();
            let mut cursor = 0;
            for &(x, _, _) in sizes {
                anchors.push(cursor);
                cursor += x + gap;
            }
            let first = anchors.iter().copied().min().unwrap_or(0);
            let last = sizes
                .iter()
                .zip(&anchors)
                .map(|(&(x, _, _), &anchor)| anchor - first + x)
                .max()
                .unwrap_or(0);
            assert_eq!(arranged.size().x, last as u32, "{sizes:?} at {gap}");

            for pos in arranged.size().cartesian_positions() {
                let found = arranged.get_block(pos).is_some();
                let hit = covered(pos, sizes, &anchors, first);
                assert_eq!(found, hit, "{pos:?} in {sizes:?} at {gap}");
            }
        }

        let empty = ArrangedCombinator::<SolidLayout>::new([], Axis::Easting, -3);
        assert_eq!(empty.size(), BlockSize::new(0, 0, 0));
        assert!(empty.get_block(BlockPos::ORIGIN).is_none());
    }

    /// A sequence yielding every index, so a [`SequencedCombinator`] container over it
    /// behaves as a naive overlay: the lowest index wins.
    struct Wide(usize);

    impl Sequence for Wide {
        fn candidates(&self, _pos: BlockPos) -> impl IntoIterator<Item = usize> {
            0..self.0
        }
    }

    /// Each item lands at its own anchor, a negative anchor shifting the box in
    /// rather than being clipped away, and the first hit wins.
    #[test]
    fn sequenced_places_items_at_their_anchors() {
        let items = [
            (BlockPos::ORIGIN, SolidLayout(BlockPos::new(3, 1, 1))),
            (BlockPos::new(1, 0, 0), SolidLayout(BlockPos::new(2, 1, 1))),
        ];
        let arranged = SequencedCombinator::new(items, Wide(2));

        assert_eq!(arranged.size(), BlockSize::new(3, 1, 1));
        for x in 0..3 {
            assert!(arranged.get_block(BlockPos::new(x, 0, 0)).is_some(), "{x}");
        }
        assert!(arranged.get_block(BlockPos::new(3, 0, 0)).is_none());

        let shifted = [
            (BlockPos::new(-5, 0, 0), SolidLayout(BlockPos::new(5, 1, 1))),
            (BlockPos::new(3, 0, 0), SolidLayout(BlockPos::new(2, 1, 1))),
        ];
        let arranged = SequencedCombinator::new(shifted, Wide(2));

        assert_eq!(arranged.size(), BlockSize::new(10, 1, 1));
        for x in [0, 4, 8, 9] {
            assert!(arranged.get_block(BlockPos::new(x, 0, 0)).is_some(), "{x}");
        }
        for x in [5, 6, 7, 10] {
            assert!(arranged.get_block(BlockPos::new(x, 0, 0)).is_none(), "{x}");
        }
    }
}
