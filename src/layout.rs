//! Projection layouts: the note-to-block arrangement a song projects into.

pub mod bamboo;
pub mod blocks;
pub mod compact;
pub mod compose;
pub mod copper;
pub mod fishbone;
pub mod linear;
pub mod tap;
pub mod tapped;
pub mod torrent;
pub use base::{Axis, Layout, Mask};
pub use events::Events;
pub use litematic::Metadata;

mod base {
    //! The layout query traits and the primitives they are read with.

    use super::litematic::{Metadata, write};
    use crate::{BlockPos, BlockSize, BlockState};
    use std::collections::HashSet;
    use std::io::{self, Write};

    // Layout
    //
    // ++++++++++++============++++++++++++============++++++++++++============

    /// A finished layout: an immutable description of a box of blocks.
    ///
    /// # Layout tree
    ///
    /// A layout tree has three node kinds: composition layouts arrange
    /// arbitrary structures, structural layouts organize structures logically,
    /// and template structures are leaves that draw blocks.
    ///
    /// A layout is complete when it is built. [`size`](Self::size) and
    /// [`block_at`](Self::block_at) are two views of the same box, so a block
    /// outside `size()` is a bug. `size()` may over-approximate, but it must
    /// contain every block the layout can draw. No context is passed at query
    /// time: shared read-only content is owned by the node, through an `Arc`
    /// where ownership is shared, and is never lent per query.
    pub trait Layout {
        /// Block at the given world position, assumed in bounds.
        fn block_at(&self, pos: BlockPos) -> Option<BlockState>;

        /// Extent of the bounding box.
        fn size(&self) -> BlockSize;

        /// Block at the given world position; `None` when it misses the bounding box.
        fn get_block(&self, pos: BlockPos) -> Option<BlockState> {
            match self.contains(pos) {
                true => self.block_at(pos),
                false => None,
            }
        }

        /// Block at the given world position, or air where the layout is empty.
        fn get_block_or_air(&self, pos: BlockPos) -> BlockState {
            self.get_block(pos).unwrap_or(BlockState::AIR)
        }

        /// Whether `pos` is inside the bounding box.
        fn contains(&self, pos: BlockPos) -> bool {
            self.size().contains(pos)
        }

        /// Adds every block state this instance owns to `out`: every state that
        /// [`block_at`](Self::block_at) can return, empty cells counted as air.
        ///
        /// The writer alone fixes the id order, so the set need not be ordered.
        /// A layout may over-approximate, so declaring it spares the writer a
        /// whole-box discovery walk; the default does exactly that walk via
        /// [`get_block_or_air`](Self::get_block_or_air). A container forwards to
        /// its children instead, so a whole tree fills the caller's one set rather
        /// than building a set per node and copying it upward.
        fn block_palette(&self, out: &mut HashSet<BlockState>) {
            // Insert one by one: `collect` would reserve the box's whole volume
            // from the iterator's size hint, however few blocks it ends up holding.
            for pos in self.size().cartesian_positions() {
                out.insert(self.get_block_or_air(pos));
            }
        }

        /// Writes this layout to `sink` as a gzip-compressed litematic projection,
        /// described by `metadata`.
        fn as_litematic<W: Write>(&self, metadata: Metadata, sink: W) -> io::Result<()>
        where
            Self: Sized,
        {
            write(self, metadata, sink)
        }
    }

    impl Layout for () {
        fn block_at(&self, _pos: BlockPos) -> Option<BlockState> {
            None
        }

        fn size(&self) -> BlockSize {
            BlockSize::new(0, 0, 0)
        }
    }

    impl Layout for Box<dyn Layout + '_> {
        fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
            self.as_ref().block_at(pos)
        }

        fn size(&self) -> BlockSize {
            self.as_ref().size()
        }

        fn block_palette(&self, out: &mut HashSet<BlockState>) {
            self.as_ref().block_palette(out)
        }
    }

    /// Implements [`Layout`] on a wrapper by forwarding every query to one of its
    /// fields: the first, `.0`, unless a field name or index is given.
    ///
    /// Rust rejects the blanket impl that would make this automatic: it cannot rule
    /// out a downstream impl overlapping a hand-written one, however private the
    /// wrapper, so each wrapper states its delegation here in one line.
    ///
    /// Exported for downstream crates, which use it the same way:
    /// `forward_layout!(MyWrapper);` forwards to `.0` and
    /// `forward_layout!(MyWrapper, inner);` to `inner`.
    #[macro_export]
    macro_rules! forward_layout {
        ($ty:ty) => {
            $crate::forward_layout!($ty, 0);
        };
        ($ty:ty, $field:tt) => {
            impl $crate::layout::Layout for $ty {
                fn block_at(&self, pos: $crate::BlockPos) -> Option<$crate::BlockState> {
                    self.$field.block_at(pos)
                }

                fn size(&self) -> $crate::BlockSize {
                    self.$field.size()
                }

                fn block_palette(&self, out: &mut ::std::collections::HashSet<$crate::BlockState>) {
                    self.$field.block_palette(out)
                }
            }
        };
    }

    // Axis
    //
    // ++++++++++++============++++++++++++============++++++++++++============

    /// Which spatial direction sub-layouts are placed along.
    #[derive(Clone, Copy)]
    pub enum Axis {
        /// East-west axis (X).
        Easting,
        /// Vertical axis (Y).
        Elevation,
        /// South-north axis (Z).
        Southing,
    }

    impl Axis {
        /// Unit mask vector for this axis.
        pub fn unit(self) -> Mask {
            match self {
                Axis::Easting => Mask::new(BlockPos::new(1, 0, 0)).unwrap(),
                Axis::Elevation => Mask::new(BlockPos::new(0, 1, 0)).unwrap(),
                Axis::Southing => Mask::new(BlockPos::new(0, 0, 1)).unwrap(),
            }
        }
    }

    // Mask
    //
    // ++++++++++++============++++++++++++============++++++++++++============

    /// Component-wise mask (0 or 1 on each axis) for BlockPos operations.
    ///
    /// Unlike `BlockPos * BlockPos` (cross product), `Mask * BlockPos` is component-wise.
    #[derive(Clone, Copy)]
    pub struct Mask(BlockPos);

    impl Mask {
        /// A mask from a component vector, or `None` unless every component is 0 or
        /// 1.
        pub fn new(sign: BlockPos) -> Option<Self> {
            match (sign.x == 0 || sign.x == 1)
                && (sign.y == 0 || sign.y == 1)
                && (sign.z == 0 || sign.z == 1)
            {
                true => Some(Self(sign)),
                false => None,
            }
        }

        /// Unwrap into the underlying [`BlockPos`].
        pub fn into_inner(self) -> BlockPos {
            self.0
        }

        /// The scalar projection onto this mask.
        pub fn dot(self, v: BlockPos) -> i32 {
            self.0.dot(v)
        }
    }

    impl std::ops::Mul<BlockPos> for Mask {
        type Output = BlockPos;

        fn mul(self, rhs: BlockPos) -> BlockPos {
            self.0.component_mul(rhs)
        }
    }

    impl std::ops::Mul<i32> for Mask {
        type Output = BlockPos;

        fn mul(self, rhs: i32) -> BlockPos {
            self.0 * rhs
        }
    }

    // Helpers
    //
    // ++++++++++++============++++++++++++============++++++++++++============

    /// A box extent from the counts a layout reports.
    ///
    /// A span has no direction, so a negative count means the layout mis-measured
    /// itself; that is reported rather than folded into a positive count.
    pub(crate) fn counts(x: i32, y: i32, z: i32) -> BlockSize {
        let axis = |value: i32| u32::try_from(value).expect("layout size must not be negative");
        BlockSize::new(axis(x), axis(y), axis(z))
    }

    /// A box extent from the signed size a layout computes.
    pub(crate) fn size_of(span: BlockPos) -> BlockSize {
        counts(span.x, span.y, span.z)
    }

    /// The signed view of a span, for geometry that offsets a position by it.
    ///
    /// A layout never spans more cells than a [`BlockPos`] can name, so a span
    /// that does not fit is a bug rather than a runtime condition.
    pub(crate) fn signed(size: BlockSize) -> BlockPos {
        size.to_declared()
            .expect("layout size exceeds what a BlockPos can name")
    }
}

mod events {
    //! The note stream adapter the packed line layouts read.

    use crate::RedStoneTick;
    use rsnbs::note::Tone;
    use std::iter::{self, Peekable};

    // Events
    //
    // ++++++++++++============++++++++++++============++++++++++++============

    /// An iterator adapter over the note stream that turns grouped notes into
    /// atomic events: a tick of time or a single note.
    pub struct Events<I: Iterator> {
        /// The groups still to read, as `(tick, note)` pairs in the order given.
        notes: Peekable<I>,
        /// Ticks left to wait before the next cached note is due.
        wait: RedStoneTick,
        /// Notes of the current group, yielded one per `Some` item.
        cache: Vec<Tone>,
        /// Tick of the group last read, from which the next wait is measured.
        last: RedStoneTick,
    }

    impl<I: Iterator<Item = (RedStoneTick, T)>, T: Into<Tone>> Events<I> {
        /// Reads the groups from `notes`, measuring the first wait from `last`.
        pub fn new(notes: Peekable<I>, last: RedStoneTick) -> Self {
            let mut this = Self {
                notes,
                last,
                wait: 0,
                cache: Vec::new(),
            };
            this.refresh();
            this
        }

        /// The wait before the cached group and how many notes it holds, if any
        /// are cached.
        pub fn pending(&self) -> Option<(RedStoneTick, usize)> {
            (!self.cache.is_empty()).then_some((self.wait, self.cache.len()))
        }

        /// Whether any group is still to read.
        pub fn has_next_group(&mut self) -> bool {
            self.notes.peek().is_some()
        }

        /// Spends `ticks` waits, advancing the stream past that many empty events.
        pub fn take_waits(&mut self, ticks: RedStoneTick) {
            for _ in 0..ticks {
                let event = self.next();
                debug_assert!(event == Some(None));
            }
        }

        /// Takes the next cached note, which must be due.
        pub fn take_note(&mut self) -> Tone {
            match self.next() {
                Some(Some(note)) => note,
                _ => unreachable!(),
            }
        }

        /// Takes up to `N` notes, leaving the rest in the stream.
        pub fn take_notes<const N: usize>(&mut self, count: usize) -> [Option<Tone>; N] {
            let mut cap = [None; N];
            for slot in cap.iter_mut().take(count.min(N)) {
                *slot = Some(self.take_note());
            }
            cap
        }

        fn refresh(&mut self) -> Option<()> {
            debug_assert!(self.cache.is_empty() && self.wait == 0);
            let (tick, notes) = Self::load(&mut self.notes)?;
            self.wait = tick.wrapping_sub(self.last);
            self.last = tick;
            self.cache.extend(notes);
            Some(())
        }

        fn load(
            notes: &mut Peekable<I>,
        ) -> Option<(RedStoneTick, impl Iterator<Item = Tone> + '_)> {
            let (tick, note) = notes.next()?;
            let rest =
                iter::from_fn(move || notes.next_if(|&(t, _)| t == tick).map(|(_, n)| n.into()));
            Some((tick, iter::once(note.into()).chain(rest)))
        }
    }

    impl<I: Iterator<Item = (RedStoneTick, T)>, T: Into<Tone>> Iterator for Events<I> {
        type Item = Option<Tone>;

        fn next(&mut self) -> Option<Self::Item> {
            if self.wait > 0 {
                self.wait -= 1;
                return Some(None);
            }
            let note = self.cache.pop()?;
            if self.cache.is_empty() {
                self.refresh();
            }
            Some(Some(note))
        }
    }
}

mod litematic {
    //! Projection output: metadata and the adapter to the litematica writer.

    use super::base::Layout;
    use crate::{BlockPos, BlockSize, BlockState};
    use litematica::task::writer::{self, WriteOptions};
    use std::collections::HashSet;
    use std::io::{self, Write};

    // Litematic
    //
    // ++++++++++++============++++++++++++============++++++++++++============

    /// Target Minecraft data version written into the file.
    const MINECRAFT_DATA_VERSION: i32 = 2975;

    /// The metadata of a written projection: its name, description, and author.
    pub struct Metadata<'a> {
        /// Name of the schematic and of its single region.
        pub name: &'a str,
        /// Free-form description.
        pub description: &'a str,
        /// Author credited in the header.
        pub author: &'a str,
    }

    /// Writes `layout` to `sink` as a gzip-compressed litematic projection,
    /// described by `metadata`.
    pub(super) fn write<L: Layout, W: Write>(
        layout: &L,
        metadata: Metadata,
        sink: W,
    ) -> io::Result<()> {
        let mut options = WriteOptions::new(metadata.name, MINECRAFT_DATA_VERSION);
        options.description = metadata.description.to_owned();
        options.author = metadata.author.to_owned();
        let layout = Adapted { layout };
        writer::write(&layout, &options, sink).map_err(io::Error::other)
    }

    /// Adapts this crate's [`Layout`] to the [`litematica`] writer's trait.
    ///
    /// The blocks and the span pass through unchanged: both sides already speak
    /// [`BlockSize`] for a span and [`BlockPos`] for a coordinate. The wrapper
    /// itself is needed for coherence, the writer's trait being foreign.
    struct Adapted<'a, L> {
        layout: &'a L,
    }

    impl<L: Layout> writer::Layout for Adapted<'_, L> {
        fn size(&self) -> BlockSize {
            self.layout.size()
        }

        fn position(&self) -> BlockPos {
            BlockPos::ORIGIN
        }

        fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
            self.layout.get_block(pos)
        }

        fn block_palette(&self) -> HashSet<BlockState> {
            let mut out = HashSet::new();
            self.layout.block_palette(&mut out);
            out
        }
    }
}
