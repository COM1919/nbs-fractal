use counter::Counter;
use rsnbs::note::{Note, NoteStreamExt, Notes, Tone};
use rsnbs::song::Song;
use rsnbs::types::{LayerAnchor, Position, Tick, TimeAnchor};

use crate::layout::Layout;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::{iter::repeat, num::NonZero};

//
//
// ++++++++++++============++++++++++++============++++++++++++============

type Multiset<T> = BTreeMap<T, NonZero<usize>>;

// A note point in the (tick, tone) plane of the score
type Point = (Tick, Tone);

#[test]
fn test_deconvolve_m1() {
    let song = Song::open_nbs("../rsnbs/fixtures/source.nbs").unwrap();

    let loop_length = song.len();
    let half_loop = loop_length / 2;

    let points: Vec<Point> = song
        .notes
        .iter()
        .map(|(pos, note)| (pos.into_tick(), note.tone))
        .collect();

    let pairs = points
        .iter()
        .enumerate()
        .flat_map(|(i, r)| points[..i].iter().map(move |l| (l, r)));

    // left point of translation `{offset: {&tone: [&tick]}}`
    let mut offsets: HashMap<Tick, HashMap<&Tone, Multiset<&Tick>>>;

    offsets = pairs.fold(Default::default(), |mut acc, pair| {
        let (left @ &(tl, nl), right @ &(tr, nr)) = pair;
        let offset = match nr == nl {
            true => tr - tl,
            false => return acc,
        };
        let ((tick, tone), offset) = match offset <= half_loop {
            true => (left, offset),
            false => (right, loop_length - offset),
        };
        acc.entry(offset)
            .or_default()
            .entry(tone)
            .or_default()
            .entry(tick)
            .and_modify(|c| *c = c.saturating_add(1))
            .or_insert(NonZero::new(1).unwrap());
        acc
    });

    // 过滤自重叠
    for (offset, multiset) in offsets
        .iter_mut()
        .flat_map(|(&offset, tones)| tones.values_mut().map(move |m| (offset, m)))
    {
        let old = std::mem::take(multiset);
        let mut mset: Multiset<&Tick> = Default::default();
        for (&tick, count) in &old {
            let pred = (loop_length + tick - offset) % loop_length;
            let base = mset.get(&pred).map(|&c| c.get()).unwrap_or_default();
            let kept = count.get().saturating_sub(base);
            let _ = NonZero::new(kept).map(|k| mset.insert(tick, k));
        }
        *multiset = mset;
    }

    todo!()
}

//
//
// ++++++++++++============++++++++++++============++++++++++++============

#[test]
fn test_analyze_transposition_equivalence() {
    let mut song = Song::open_nbs("../rsnbs/fixtures/source.nbs").unwrap();

    // params
    let song_length: Tick = song.notes.iter().map(|(p, _)| p.into_tick()).max().unwrap() + 1;

    // Plane-form notes multiset [note: (x: tick, y: tone), ...]
    let mut notes_multiset: Vec<Point> = song
        .notes
        .into_iter()
        .map(|(p, n)| (p.into_tick(), n.tone))
        .collect();
    notes_multiset.sort_unstable();

    // Left point of translation {offset: [note_point, ...], ...}
    let offsets: HashMap<Tick, Vec<Point>> = notes_multiset
        .iter()
        .enumerate()
        .flat_map(|(i, r)| notes_multiset[..i].iter().map(move |l| (l, r)))
        .fold(Default::default(), |mut acc, ((tl, nl), (tr, nr))| {
            let offset = match nr == nl {
                true => (tr - tl).min(song_length - (tr - tl)),
                false => return acc,
            };
            acc.entry(offset).or_default().push((*tl, *nl));
            acc
        });

    let mut offset_counts: Vec<(usize, Tick)> = offsets
        .into_iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|(k, v)| (v.len(), k))
        .collect();
    offset_counts.sort_unstable_by(|a, b| b.cmp(&a));

    // TEST: This theory is unstable

    let mut subset: Counter<Point> = Default::default();
    let mut pattern: HashSet<Tick> = From::from([0]);

    for &(count, offset) in &offset_counts {
        // if count < subset.len() {
        //     continue;
        // }

        let pat = {
            let mut pat = pattern.clone();
            pat.insert(offset);
            pat
        };
        let sub = satisfy_constraints(
            &mut notes_multiset.iter().copied().collect(),
            &pat,
            song_length,
        );
        if sub.len() >= subset.len() {
            subset = sub;
            pattern = pat;

            print!(
                "offset {}: count {}, pattern: {:?}, subset:",
                offset, count, pattern
            );
            for ((tick, _), cnt) in &subset {
                print!(" ({}: {}),", tick, cnt);
            }
            println!("");
        }
    }

    // Collect matched subset and remaining notes into slices
    let mut subset_counts: HashMap<Point, usize> = subset.iter().map(|(&p, &c)| (p, c)).collect();
    let mut matched_notes: Vec<(Tick, Note)> = Vec::new();
    let mut remaining_notes: Vec<(Tick, Note)> = Vec::new();

    for &(tick, tone) in &notes_multiset {
        let note: Note = tone.into();
        if let Some(count) = subset_counts.get_mut(&(tick, tone)) {
            if *count > 0 {
                matched_notes.push((tick, note));
                *count -= 1;
                continue;
            }
        }
        remaining_notes.push((tick, note));
    }

    let matched: Notes<Position, Note> = matched_notes.into_iter().pack_layers().collect();
    let remaining: Notes<Position, Note> = remaining_notes.into_iter().pack_layers().collect();
    song.notes = Notes::from_iter([matched, remaining].into_iter().concat());
    song.header.is_loop = true;
    song.save_nbs("../rsnbs/fixtures/transposition.nbs")
        .unwrap();
}

/// Approximate Minkowski sum decomposition via conflict resolution for noisy data.
///
/// Find all possible positions for the `pattern`,
/// then iteratively select the group with the least conflict.
///
/// Suppose multiset = [0, 1, 2, 3, 3, 5, 6], pattern = [0, 1, 3], Then:
///
/// | 0^1 | 1^1 | 2^1 | 3^2 | 5^1 | 6^1 |
/// |-----|-----|-----|-----|-----|-----|
/// | A0  | A1  |     | A3  |     |     |
/// |     | B0  | B1  |     | B3  |     |
/// |     |     | C0  | C1  |     | C3  |
///
/// Group A overlap degree: 4 (1/1 + 2/1 + 2/2)
/// Group B overlap degree: 5 (2/1 + 2/1 + 1/1)
/// Group C overlap degree: 4 (2/1 + 2/2 + 1/1)
pub fn satisfy_constraints(
    multiset: &mut Counter<Point>,
    pattern: &HashSet<Tick>,
    song_length: Tick,
) -> Counter<Point> {
    debug_assert!(pattern.len() > 1);
    debug_assert!(pattern.get(&0).is_some());
    // if cfg!(debug_assertions) {
    //     print!("multiset:");
    //     for (point, count) in multiset.iter() {
    //         let (tick, (inst, key)) = point;
    //         print!(" ({}: {}, {}, x{})", tick, inst, key, count);
    //     }
    //     println!();
    //     println!("pattern: {:?}", pattern);
    //     println!("song_length: {:?}", song_length);
    //     println!();
    // }

    // Any positions satisfying the matching pattern
    let find_groups = |multiset: &Counter<Point>| -> Option<Vec<BTreeSet<Point>>> {
        let groups: Vec<BTreeSet<Point>> = multiset
            .keys()
            .filter_map(|&(anchor, tone)| {
                let map_pat = |pat: &Tick| ((anchor + pat) % song_length, tone);
                let has_stock = |pp: &Point| multiset.contains_key(pp);
                let group: BTreeSet<Point> = pattern.iter().map(map_pat).collect();
                group.iter().all(has_stock).then_some(group)
            })
            .collect();
        (!groups.is_empty()).then_some(groups)
    };

    // Matched multiset
    let mut result: Counter<Point> = Default::default();

    while let Some(groups) = find_groups(&multiset) {
        // Count how many groups cover each point (multiplicity)
        let multiplicity: Counter<Point> = groups.iter().flat_map(|g| g).copied().collect();

        // Least conflict; tie-break by smallest point
        let chosen_group = groups
            .into_iter()
            .min_by_key(|group| {
                let score: f32 = group
                    .iter()
                    .map(|&pp| multiplicity[&pp] as f32 / multiset[&pp] as f32)
                    .sum();
                (score.to_bits(), group.first().copied())
            })
            .unwrap();

        // Move the chosen group to result
        multiset.subtract(chosen_group.iter().copied());
        result.extend(chosen_group);
    }
    result
}

//
//
// ++++++++++++============++++++++++++============++++++++++++============

#[test]
pub fn test_deconvolve_d1() {
    // TODO: 优化空间巨大，但先验证理论模型
    //       开放性问题，评价模型尚不完善

    /// find best pattern arrangement via backtracking
    fn deconvolve(points_mset: &Vec<Point>, loop_len: Tick) -> Vec<Point> {
        let mut result: Vec<Point> = Default::default();
        let mut candidate: Vec<Point>;
        // stack
        let mut task = vec![points_mset.iter()];
        let mut pattern: Vec<Point> = vec![];
        let mut base_size: Vec<usize> = vec![0];

        while !task.is_empty() {
            // backtrack
            let Some(p) = task.last_mut().unwrap().next() else {
                task.pop();
                pattern.pop();
                base_size.pop();
                continue;
            };
            // matchs
            pattern.push(*p);
            candidate = place_pattern(points_mset, &pattern, loop_len);

            if candidate.len() >= *base_size.last().unwrap() {
                // recurse
                task.push(task.last().unwrap().clone());
                base_size.push(candidate.len());
                // elected
                if candidate.len() > result.len() {
                    result = candidate;
                } // TODO: tie-break if equal
            } else {
                pattern.pop();
            }
        }
        result
    }

    /// sequential matching. sensitive to input, prone to local optima
    fn place_pattern(points_mset: &[Point], pattern: &[Point], loop_len: Tick) -> Vec<Point> {
        let mut points: Counter<Point> = points_mset.iter().copied().collect();
        let pattern: Counter<Point> = pattern.iter().copied().collect();
        let mut result = Vec::with_capacity(points.len());

        for i in 0..loop_len {
            let offset_pattern: Counter<Point> = pattern
                .iter()
                .map(|(&(t, n), &c)| (((t + i) % loop_len, n), c))
                .collect();

            if offset_pattern
                .iter()
                .all(|(p, &c)| points.get(p).copied().unwrap_or(0) >= c)
            {
                for (p, &c) in &offset_pattern {
                    *points.get_mut(p).unwrap() -= c;
                    result.extend(repeat(*p).take(c));
                }
            }
        }
        result
    }

    //

    let mut song = Song::open_nbs("../rsnbs/fixtures/source.nbs").unwrap();

    // params
    let song_length: Tick = song.notes.iter().map(|(p, _)| p.into_tick()).max().unwrap() + 1;

    // 构建点集 multiset
    let points_mset: Vec<Point> = song
        .notes
        .iter()
        .map(|(pos, note)| (pos.into_tick(), note.tone))
        .collect();

    // 找到最大重复模式
    let pattern = deconvolve(&points_mset, song_length);

    // 将音符分为模式匹配部分和剩余部分
    let mut pattern_counter: Counter<Point> = pattern.iter().copied().collect();
    let mut matched: Vec<(Tick, Note)> = Vec::new();
    let mut remaining: Vec<(Tick, Note)> = Vec::new();

    for (pos, note) in &song.notes {
        let p = (pos.into_tick(), note.tone);
        if pattern_counter.get(&p).copied().unwrap_or(0) > 0 {
            *pattern_counter.get_mut(&p).unwrap() -= 1;
            matched.push((pos.into_tick(), note.clone()));
        } else {
            remaining.push((pos.into_tick(), note.clone()));
        }
    }

    let matched: Notes<Position, Note> = matched.into_iter().pack_layers().collect();
    let remaining: Notes<Position, Note> = remaining.into_iter().pack_layers().collect();
    song.notes = Notes::from_iter([matched, remaining].into_iter().concat());
    song.header.is_loop = true;
    song.save_nbs("../rsnbs/fixtures/deconvolve.nbs").unwrap();
}

#[test]
pub fn test_deconvolve() {
    fn deconvolve(points_mset: &[Point], loop_len: Tick) -> Vec<Point> {
        let points: Counter<Point> = points_mset.iter().copied().collect();
        let mut local_points: HashMap<Point, Counter<Tick>> = points
            .keys()
            .map(|&(tick, note)| {
                let offset_by_tick = |(&(ti, _), &c)| ((ti + loop_len - tick) % loop_len, c);
                ((tick, note), points.iter().map(offset_by_tick).collect())
            })
            .collect();
        // let mut local_points: HashMap<Point, HashSet<Tick>> = points.keys()
        //     .map(|&(tick, note)| {
        //         let offset_by_tick = |&(ti, _)| (ti + loop_len - tick) % loop_len;
        //         ((tick, note), points.keys().map(offset_by_tick).collect())
        //     }).collect();

        // {N} -> {{K}} * {T} = {{M}} - residual
        let mut note_palette: HashSet<Tone> = Default::default();
        let mut time_pattern: HashSet<Tick> = Default::default();
        let mut conv_kernel: Counter<Tick> = Default::default();

        // TODO: 1. 建立初始值
        //       2. 迭代贪婪的匹配，消耗 loval_points 对 conv_kernel 做不缩小匹配
        //       3. 重建为整体返回

        while !local_points.is_empty() {
            //
        }

        todo!()
    }

    fn seed_best<'a, I: IntoIterator<Item = (&'a Point, &'a Counter<Tick>)>>(
        local_points: I,
    ) -> Counter<Tick> {
        let local_points = Vec::from_iter(local_points);
        // local_points.sort_unstable_by_key(|(p, _)| *p);
        let mut best_size: usize = Default::default();
        let mut best: Counter<Tick> = Default::default();

        // TODO: 先比较最多的两个局部坐标系的交集作为迭代初始值。
        // TODO: 一个音在时间上的图案，不随时间变化而变化，而只是位移。
        //       同种音和不同音的匹配行为应该有区分。
        for ((&(_tkl, _ntl), cntl), (&(_tkr, _ntr), cntr)) in local_points
            .iter()
            .enumerate()
            .flat_map(|(i, r)| local_points[..i].iter().map(move |l| (*l, *r)))
        {
            // if ntl == ntr {}

            let candidate: Counter<Tick> = cntl
                .iter()
                .filter_map(|(&t, &cnt)| {
                    cntr.get(&t)
                        .map(|&cr| cnt.min(cr))
                        .filter(|&c| c > 0)
                        .map(|c| (t, c))
                })
                .collect();

            let candidate_size = candidate.values().sum();
            if candidate_size > best_size {
                best_size = candidate_size;
                best = candidate;
            }
        }
        best
    }

    /// sequential matching. sensitive to input, prone to local optima
    fn place_pattern(points_mset: &[Point], pattern: &[Point], loop_len: Tick) -> Vec<Point> {
        let mut points: Counter<Point> = points_mset.iter().copied().collect();
        let pattern: Counter<Point> = pattern.iter().copied().collect();
        let mut result = Vec::with_capacity(points.len());

        for i in 0..loop_len {
            let offset_pattern: Counter<Point> = pattern
                .iter()
                .map(|(&(t, n), &c)| (((t + i) % loop_len, n), c))
                .collect();

            if offset_pattern
                .iter()
                .all(|(p, &c)| points.get(p).copied().unwrap_or(0) >= c)
            {
                for (p, &c) in &offset_pattern {
                    *points.get_mut(p).unwrap() -= c;
                    result.extend(repeat(*p).take(c));
                }
            }
        }
        result
    }

    //

    let mut song = Song::open_nbs("../rsnbs/fixtures/source.nbs").unwrap();

    // params
    let song_length: Tick = song.notes.iter().map(|(p, _)| p.into_tick()).max().unwrap() + 1;

    // 构建点集 multiset
    let points_mset: Vec<Point> = song
        .notes
        .iter()
        .map(|(pos, note)| (pos.into_tick(), note.tone))
        .collect();

    // 找到最大重复模式
    let pattern = deconvolve(&points_mset, song_length);

    // 将音符分为模式匹配部分和剩余部分
    let mut pattern_counter: Counter<Point> = pattern.iter().copied().collect();
    let mut matched: Vec<(Tick, Note)> = Vec::new();
    let mut remaining: Vec<(Tick, Note)> = Vec::new();

    for (pos, note) in &song.notes {
        let p = (pos.into_tick(), note.tone);
        if pattern_counter.get(&p).copied().unwrap_or(0) > 0 {
            *pattern_counter.get_mut(&p).unwrap() -= 1;
            matched.push((pos.into_tick(), note.clone()));
        } else {
            remaining.push((pos.into_tick(), note.clone()));
        }
    }

    let matched: Notes<Position, Note> = matched.into_iter().pack_layers().collect();
    let remaining: Notes<Position, Note> = remaining.into_iter().pack_layers().collect();
    song.notes = Notes::from_iter([matched, remaining].into_iter().concat());
    song.header.is_loop = true;
    song.save_nbs("../rsnbs/fixtures/deconvolve.nbs").unwrap();
}

// Schematic generation
//
// ++++++++++++============++++++++++++============++++++++++++============

#[test]
fn dump_litematic() {
    use crate::BlockPos;
    use litematica::model::document::Document;
    use litematica::task::decompress::gzip_with_limit;

    let raw = std::fs::read("../rsnbs/fixtures/Unnamed.litematic").unwrap();
    let nbt = gzip_with_limit(&raw, 1 << 30).unwrap();
    let document = Document::parse(&nbt).unwrap();
    for (i, region) in document.regions.iter().enumerate() {
        println!("=== Region {}: {} ===", i, region.name);
        println!("Position: {:?}, Size: {:?}", region.position, region.size());
        let size = region.size();
        for y in 0..size.y {
            println!("--- Layer y={} ---", y);
            for z in 0..size.z {
                for x in 0..size.x {
                    let pos = BlockPos::new(x as i32, y as i32, z as i32);
                    let block = region.state_at(pos).expect("position is in bounds");
                    if block.name != "minecraft:air" {
                        println!("{:#?}", block);
                    }
                }
                println!();
            }
        }
    }
    panic!("stop here");
}

#[test]
fn test_linear_layout() {
    use crate::layout::linear::MultiLinearLayout;

    let song = Song::open_nbs("../rsnbs/fixtures/source.nbs").unwrap();
    let scale = (20.0 / song.header.tempo).round() as u32;
    let song_length = song.header.song_length * scale.max(1);
    let notes: Notes = song
        .notes
        .into_iter()
        .map(|(pos, note)| {
            let tick = match scale > 1 {
                true => pos.into_tick() * scale,
                false => pos.into_tick(),
            };
            (Position::new(tick, pos.into_layer()), note)
        })
        .collect();
    let tracks = notes.split_by_layer_gaps();
    let layout = MultiLinearLayout::new(tracks, 0, song_length);
    let metadata = crate::layout::Metadata {
        name: "Note Block Track Schematic",
        description: "Linear from source.nbs",
        author: "rustnbs",
    };
    let file = std::fs::File::create("../rsnbs/fixtures/generated_linear.litematic").unwrap();
    layout.as_litematic(metadata, file).unwrap();
}

#[test]
fn test_restore_roundtrip() {
    use crate::analysis::{BoundedTec, TePlane, TransEqClass};
    use std::collections::BTreeSet;
    use std::num::NonZero;

    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..2000 {
        let mut scatter: BTreeSet<NonZero<u32>> = BTreeSet::new();
        for t in 1..7u32 {
            if xorshift(&mut state) % 2 == 0 {
                scatter.insert(NonZero::new(t).unwrap());
            }
        }
        let mut points: Vec<(u32, u8)> = Vec::new();
        for tone in 0..3u8 {
            let base = (xorshift(&mut state) % 4) as u32;
            for t in 0..5u32 {
                if xorshift(&mut state) % 3 != 0 {
                    let mult = 1 + (xorshift(&mut state) % 2) as usize;
                    for _ in 0..mult {
                        points.push((base + t, tone));
                    }
                }
            }
        }
        let kernel: TePlane<u8> = points.into_iter().collect();
        let tec = TransEqClass::new(scatter, kernel);
        let plane = tec.expand();
        let restored = BoundedTec::restore(&plane);
        let expanded = restored.into_inner().expand();
        assert_eq!(expanded, plane);
    }
}
