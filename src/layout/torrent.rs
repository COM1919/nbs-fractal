//! Torrent layout for NBS song projection.

use super::Layout;
use super::base::{signed, size_of};
use super::blocks::{Facing, WireConn, chain_block, inst_block, note_block, repeater, wire_state};
use super::compose::{EvenlyArrangedCombinator, OverlaidCombinator};
use crate::{BlockPos, BlockSize, BlockState, playable};
use litematica::{model::document::Document, task::decompress::gzip_with_limit};
use rsnbs::note::{Note, Tone};
use rsnbs::types::TimeAnchor;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::iter;
use std::sync::{Arc, LazyLock};

/// The track centres a slice is read against.
type Tracks = Vec<(i32, i32)>;

// Layout: TorrentLayout
//
// A torrent reads as a tunnel built from a series of slices rather than a
// single row: every tick lays a whole slice, and silent ticks keep their slice
// so the tunnel stays evenly spaced. The tunnel is read from one fixed
// viewpoint, so each voice is placed by where it is heard. The whole torrent
// fires from one fixed startup.
//
// ++++++++++++============++++++++++++============++++++++++++============

/// A tunnel of slices with pan and volume: whole slices laid tick by tick, read
/// from one fixed viewpoint, so a voice lands where it is heard.
pub struct TorrentLayout {
    inner: OverlaidCombinator<LinkageTemplate, EvenlyArrangedCombinator<Template>>,
}

impl TorrentLayout {
    /// The slice as a picture: one row per layer from the top down, one character per
    /// grid step from the left across, `#` a track centre and `.` an empty cell. The
    /// grid spans x = 1, 5, …, 97.
    const SLICE: [&'static str; 18] = [
        "..#.........#.........#..",
        ".##.......#####.......##.",
        ".###...##...#...##...###.",
        "..###.####.....####.###..",
        "#...####.........####...#",
        "###...................###",
        "########.........########",
        "####....#...#...#....####",
        "......#############......",
        "....####...###...####....",
        ".######..#..#..#..######.",
        ".####....#..#..#....####.",
        "..##....##..#..##....##..",
        "...#....##..#..##....#...",
        ".......##..###..##.......",
        ".......##..###..##.......",
        "......###..###..###......",
        "........#.#####.#........",
    ];

    /// The slice's pivot: the central track, as the listener's place in the slice's
    /// own plane.
    const AXIS: (i32, i32) = (49, 46);

    /// Places a track's axis-relative centre back into the slice's own plane, where
    /// east is negative x and up is positive y, so the origin maps to `AXIS`.
    fn absolute(track: (i32, i32)) -> (i32, i32) {
        (Self::AXIS.0 - track.0, Self::AXIS.1 + track.1)
    }

    /// The built-in track centres, read off `SLICE` and held relative to `AXIS`: east
    /// is negative x and up is positive y, so every track sits on the four-step grid
    /// around the origin.
    pub const DEFAULT_TRACKS: [(i32, i32); 176] = Self::tracks();

    /// Reads `SLICE` back onto the slice's four-step grid, relative to `AXIS`. Every
    /// cell writes the next track and only a mark advances the cursor, so an empty
    /// cell is simply overwritten by the mark that follows it.
    const fn tracks() -> [(i32, i32); 176] {
        let mut tracks = [(0, 0); 176];
        let (rows, cols) = (Self::SLICE.len(), Self::SLICE[0].len());
        let (mut n, mut k) = (0, 0);
        while k < rows * cols && n < 176 {
            let (r, x) = (k / cols, k % cols);
            let (tx, ty) = (x as i32 * 4 + 1, (rows - 1 - r) as i32 * 4 + 2);
            tracks[n] = (Self::AXIS.0 - tx, ty - Self::AXIS.1);
            n += (Self::SLICE[r].as_bytes()[x] == b'#') as usize;
            k += 1;
        }
        tracks
    }

    /// Builds the tunnel from a note stream: fills every track, lays the fixed
    /// startup in front, and steps the slices evenly two deep behind it. Tracks
    /// are axis-relative, as `DEFAULT_TRACKS` and `--track` give them; with
    /// `omit_empty`, a track that never sounds is dropped.
    pub fn new<Trk, A, T, Trks>(notes: Trk, tracks: Trks, omit_empty: bool) -> Self
    where
        Trk: IntoIterator<Item = (A, T)>,
        A: TimeAnchor,
        T: Into<Note>,
        Trks: IntoIterator<Item = (i32, i32)>,
    {
        let tracks: Vec<(i32, i32)> = tracks.into_iter().map(Self::absolute).collect();
        let (tracks, slices) = Self::fill(notes, tracks, omit_empty);
        let tracks: Arc<Tracks> = Arc::new(tracks);
        let linkage = LinkageTemplate::new();
        let linkage_size = signed(linkage.size());
        let anchor = BlockPos::new(0, 0, linkage_size.z - 1);
        let slices = slices.into_iter().map(|slots| {
            let tracks = Arc::clone(&tracks);
            Template { slots, tracks }
        });
        let slices = EvenlyArrangedCombinator::new(slices, BlockPos::new(0, 0, 2));
        let slices_size = signed(slices.size());

        let span = linkage_size.max(signed(Template::SIZE));
        let root = BlockPos::new(span.x, span.y, anchor.z + slices_size.z);
        let slices_anchor = BlockPos::new(0, 0, anchor.z);
        let inner = OverlaidCombinator::new(
            BlockPos::ORIGIN,
            linkage,
            slices_anchor,
            slices,
            size_of(root),
        );
        Self { inner }
    }

    /// Fills the sounding tracks and one voice map per tick from absolute track
    /// centres, routing every voice to the free slot that hears it nearest. With
    /// `omit_empty`, a track that never sounds is dropped; the rest come back
    /// sorted so the layout can look them up by key.
    fn fill<Trk, A, T>(
        notes: Trk,
        mut tracks: Vec<(i32, i32)>,
        omit_empty: bool,
    ) -> (Vec<(i32, i32)>, Vec<BTreeMap<(i32, i32, i32), Tone>>)
    where
        Trk: IntoIterator<Item = (A, T)>,
        A: TimeAnchor,
        T: Into<Note>,
    {
        let slots = Self::slots(&tracks);
        let mut notes = notes
            .into_iter()
            .map(|(anchor, note)| (anchor.into_tick(), note.into()))
            .peekable();
        let mut slices = Vec::new();
        while let Some(&(next, _)) = notes.peek() {
            slices.resize_with(slices.len().max(next as usize), Default::default);
            let voices = iter::from_fn(|| notes.next_if(|&(t, _)| t == next).map(|(_, note)| note));
            slices.push(Self::place(voices, &slots));
        }
        slices.resize_with(slices.len().max(1), Default::default);

        if omit_empty {
            let keys = slices.iter().flat_map(|slice| slice.keys());
            let used: BTreeSet<(i32, i32)> = keys.map(|&(x, y, _)| (x, y)).collect();
            tracks.retain(|track| used.contains(track));
        }
        // Slots keep their input order, but the layout looks tracks up by key.
        tracks.sort_unstable();
        (tracks, slices)
    }

    /// Sounds one tick's voices, each on the free slot that hears it nearest. A
    /// voice the slice cannot sound is skipped, so it never crowds out a voice
    /// that does; a voice with no free slot left goes silent.
    fn place<I: IntoIterator<Item = Note>>(
        notes: I,
        slots: &[((i8, u8), (i32, i32, i32))],
    ) -> BTreeMap<(i32, i32, i32), Tone> {
        let mut free = slots.to_vec();
        let mut placed = BTreeMap::new();
        for note in playable(notes) {
            let heard = (note.panning.get(), note.velocity.get());
            let near = free.iter().enumerate();
            let pick = near.min_by_key(|(_, (at, _))| Self::score(heard, *at));
            let Some(hit) = pick else { break };
            let (i, &(_, place)) = hit;
            free.swap_remove(i);
            placed.insert(place, note.tone);
        }
        placed
    }

    /// Listens to the whole slice from four blocks straight out in front of
    /// `AXIS`, reading it back as slots keyed by the panning and volume each is
    /// heard at. Every track gives three slots, at its own x and the cells either
    /// side, each keyed by `(track_x, track_y, local_x)`.
    ///
    /// A track's volume falls off linearly with its planar distance from the
    /// axis. The listener stands four blocks in front, but that standoff shifts
    /// the heard gain by well under a decibel across the field, so the planar
    /// distance is a close enough read of the 3D one. NBS velocity is a linear
    /// playback gain, and the game attenuates a note block linearly, so a slot
    /// `d` blocks out is heard at `100 * (48 - d) / 48` — the same scale
    /// `layer_volume * note_velocity / 100` uses.
    ///
    /// A track's panning is read from the horizontal angle it makes with the
    /// listener, leaning left as it gains x.
    fn slots(tracks: &[(i32, i32)]) -> Vec<((i8, u8), (i32, i32, i32))> {
        let (cx, cy) = Self::AXIS;
        let mut slots = Vec::with_capacity(tracks.len() * 3);
        let cells = tracks.iter().flat_map(|&t| [0, -1, 1].map(move |c| (t, c)));
        for ((tx, ty), cell) in cells {
            let (dx, dy) = (tx + cell - cx, ty - cy);
            let d = (dx * dx + dy * dy).isqrt();
            let lin = if d > 48 { 0 } else { 48 - d };
            let volume = lin * 100 / 48;
            let panning = -dx * 100 / (dx * dx + 16).isqrt();
            slots.push(((panning as i8, volume as u8), (tx, ty, cell)));
        }
        slots
    }

    /// Scores how alike two heard positions are, so a voice can be matched to the
    /// slot that hears it nearest: zero when they coincide and larger as they
    /// drift apart in panning and volume. Panning covers twice volume's range, so
    /// the volume term is doubled, leaving panning twice as heavy overall.
    ///
    /// Panning and volume carry no settled meaning yet, so this may move onto a
    /// dedicated type once one exists; for now the pair stays a plain tuple.
    fn score(a: (i8, u8), b: (i8, u8)) -> i32 {
        let dp = i32::from(a.0) - i32::from(b.0);
        let dv = i32::from(a.1) - i32::from(b.1);
        dp * dp + dv * dv * 2
    }
}

impl Layout for TorrentLayout {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.inner.block_at(pos)
    }

    fn size(&self) -> BlockSize {
        self.inner.size()
    }

    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        self.inner.block_palette(out)
    }
}

// Templates: Template & LinkageTemplate
//
// LinkageTemplate is the fixed front that sets every track running together; Template
// is one slice of the tunnel, rendering the voices the reel filed for its tick.
// Every slot is heard at a panning and volume, so a voice lands on the slot
// that hears it nearest.
//
// ++++++++++++============++++++++++++============++++++++++++============

/// The built-in startup projection, embedded beside this file as written.
const LINKAGE_BYTES: &[u8] = include_bytes!("torrent_linkage.litematic");

/// The fixed startup that sets every track running together: the distribution
/// network and its per-track risers, confirmed on a real build and embedded here
/// whole as a projection, read back block by block.
///
/// The buffer is decompressed once for the whole process into a static, so the
/// borrowing [`Document`] outlives the call that loads it without any leak;
/// every later read is a compact random access into the packed palette
/// identifiers.
struct LinkageTemplate(Document<'static>);

/// The built-in projection's decompressed NBT, shared by every [`LinkageTemplate`].
static LINKAGE_NBT: LazyLock<Vec<u8>> = LazyLock::new(|| {
    gzip_with_limit(LINKAGE_BYTES, LinkageTemplate::LIMIT).expect("built-in linkage is valid")
});

impl LinkageTemplate {
    /// Caps the decompressed size of the built-in projection.
    const LIMIT: u64 = 64 * 1024 * 1024;

    /// Loads the built-in startup from the projection embedded beside this file.
    fn new() -> Self {
        Self(Document::parse(&LINKAGE_NBT).expect("built-in linkage is valid"))
    }
}

impl Layout for LinkageTemplate {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.0.regions[0].state_at(pos).cloned()
    }

    fn size(&self) -> BlockSize {
        self.0.regions[0].size()
    }

    /// The embedded projection's own palette, read straight back out.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        out.extend(self.0.regions[0].palette().states().iter().cloned());
    }
}

/// One slice of the tunnel: the voices it carries, keyed by
/// `(track_x, track_y, local_x)`, read against the track table it owns. Its box
/// is the fixed auditory field, so every slice stays aligned even when silent
/// tracks are dropped.
struct Template {
    slots: BTreeMap<(i32, i32, i32), Tone>,
    /// The effective track centres every slice is read against.
    tracks: Arc<Tracks>,
}

impl Template {
    /// The slice's fixed auditory field: 99 across, 71 up, two deep.
    const SIZE: BlockSize = BlockSize::new(99, 71, 2);
}

impl Layout for Template {
    fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        let tracks = &self.tracks[..];
        // The nearest track whose cell covers this position: within `±1` in x and
        // `[-2, 0]` in y. The table need not be evenly spaced, so choose the
        // closest candidate rather than assuming one x column is the only one.
        let lo = tracks.partition_point(|&(tx, _)| tx < pos.x - 1);
        let hi = tracks.partition_point(|&(tx, _)| tx <= pos.x + 1);
        let near = tracks[lo..hi]
            .iter()
            .filter(|&&(_, ty)| ty >= pos.y && ty <= pos.y + 2)
            .min_by_key(|&&(tx, ty)| (pos.x - tx).abs() + (pos.y - ty).abs());
        let &(tx, ty) = near?;
        let (lx, ly) = (pos.x - tx, pos.y - ty);

        // z = 0: the drive row, one repeater on each track's centre.
        if pos.z == 0 {
            let drive = (lx == 0 && ly == 0).then_some(drive_repeater());
            let scaffold = (lx == 0 && ly != 0).then_some(barrier());
            return drive.or(scaffold);
        }
        debug_assert!(pos.z == 1);

        // z = 1: the note row. The slot key names the track cell, and the layer
        // the position sits on picks the block.
        let voice = self.slots.get(&(tx, ty, lx));
        match (voice, ly) {
            (Some(tone), 0) => return Some(note_block(Some(tone), || BlockState::AIR)),
            (Some(tone), -1) => return Some(inst_block(Some(tone), || BlockState::AIR)),
            (Some(_), -2) => return Some(barrier()),
            _ => { /* nothing */ }
        }
        if lx != 0 {
            return None;
        }
        if ly != 0 {
            return Some(barrier());
        }

        // Provide circuit support for note blocks on the sides
        use WireConn::*;
        let west = self.slots.contains_key(&(tx, ty, -1));
        let east = self.slots.contains_key(&(tx, ty, 1));
        match west || east {
            true => Some(chain_block()),
            false => Some(wire_state(Idle, Idle, Side, Side, "0")),
        }
    }

    fn size(&self) -> BlockSize {
        Self::SIZE
    }

    /// The blocks a slice can draw: the fixed circuit row plus one note and one
    /// instrument block per stored voice.
    fn block_palette(&self, out: &mut HashSet<BlockState>) {
        use WireConn::*;
        out.extend([
            drive_repeater(),
            barrier(),
            chain_block(),
            wire_state(Idle, Idle, Side, Side, "0"),
        ]);
        for tone in self.slots.values() {
            out.insert(note_block(Some(tone), || BlockState::AIR));
            out.insert(inst_block(Some(tone), || BlockState::AIR));
        }
    }
}

/// The drive repeater that sets a track's note row going.
fn drive_repeater() -> BlockState {
    repeater("1", Facing::South, false, false)
}

/// The barrier that scaffolds a track.
fn barrier() -> BlockState {
    BlockState {
        name: "minecraft:barrier".into(),
        properties: From::from([("waterlogged".into(), "false".into())]),
    }
}
