//! Tests of `region`.

use super::*;

fn r(x: i32, y: i32, w: i32, h: i32) -> IRect {
    IRect::new(x, y, w, h)
}

#[test]
fn keeps_three_separate_rects() {
    let mut region = Region::EMPTY;
    region.add(r(0, 0, 10, 10));
    region.add(r(100, 0, 10, 10));
    region.add(r(0, 100, 10, 10));
    assert_eq!(region.iter().count(), 3);
}

#[test]
fn overflowing_rect_merges_where_area_grows_least() {
    let mut region = Region::EMPTY;
    region.add(r(0, 0, 10, 10));
    region.add(r(500, 0, 10, 10));
    region.add(r(0, 500, 10, 10));
    for i in 3..MAX {
        region.add(r(1000, i as i32 * 100, 10, 10));
    }
    region.add(r(12, 0, 10, 10));
    let rects: Vec<_> = region.iter().copied().collect();
    assert!(rects.contains(&r(0, 0, 22, 10)), "{rects:?}");
    assert_eq!(rects.len(), MAX);
}

#[test]
fn overlapping_rects_merge_so_no_pixel_is_painted_twice() {
    let mut region = Region::EMPTY;
    region.add(r(0, 0, 10, 10));
    region.add(r(100, 0, 10, 10));
    region.add(r(5, 5, 100, 2));
    let rects: Vec<_> = region.iter().copied().collect();
    assert_eq!(rects, vec![r(0, 0, 110, 10)]);
}

#[test]
fn contained_rects_do_not_take_a_slot() {
    let mut region = Region::EMPTY;
    region.add(r(0, 0, 100, 100));
    region.add(r(10, 10, 5, 5));
    region.add(r(0, 0, 0, 5));
    assert_eq!(region.iter().count(), 1);
}

#[test]
fn rects_sharing_a_whole_edge_merge_into_one() {
    let mut region = Region::EMPTY;
    region.add(r(0, 0, 10, 4));
    region.add(r(0, 4, 10, 4));
    region.add(r(0, 8, 10, 4));
    assert_eq!(
        region.iter().copied().collect::<Vec<_>>(),
        vec![r(0, 0, 10, 12)]
    );
}

#[test]
fn rects_sharing_only_part_of_an_edge_stay_apart() {
    let mut region = Region::EMPTY;
    region.add(r(0, 0, 10, 10));
    region.add(r(0, 10, 4, 10));
    assert_eq!(region.iter().count(), 2);
}

#[test]
fn thin_selection_edges_leave_the_middle_clean() {
    let mut dirty = Region::EMPTY;
    for edge in
        [r(50, 80, 3200, 12), r(50, 80, 12, 1800), r(50, 1868, 3200, 12), r(3238, 80, 12, 1800)]
    {
        dirty.add(edge);
    }
    assert_eq!(dirty.area(), 3200 * 1800 - 3176 * 1776);
    assert!(dirty.iter().all(|edge| edge.intersect(r(62, 92, 3176, 1776)).is_empty()));
}

#[test]
fn overlap_and_rotation_cover_every_input_without_double_paint() {
    let mut dirty = Region::EMPTY;
    let mut seed = 92463u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 27) as i32
    };
    for _ in 0..128 {
        let mut other = Region::EMPTY;
        for _ in 0..7 {
            let item = r(next() * 64, next() * 64, 1 + next() * 19, 1 + next() * 17);
            other.add(item);
            let before = dirty;
            dirty.merge(&other);
            for &source in before.iter().chain(other.iter()).chain([&item]) {
                let covered: i64 = dirty.iter().map(|piece| area(piece.intersect(source))).sum();
                assert_eq!(covered, area(source));
            }
            for (i, &piece) in dirty.iter().enumerate() {
                assert!(dirty.iter().skip(i + 1).all(|p| p.intersect(piece).is_empty()));
            }
        }
        dirty = other;
    }
}
