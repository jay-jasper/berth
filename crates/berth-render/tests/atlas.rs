use berth_render::atlas::ShelfPacker;

#[test]
fn packs_along_a_shelf_with_one_pixel_gaps() {
    let mut p = ShelfPacker::new(32, 32);
    assert_eq!(p.insert(10, 8), Some((1, 1)));
    assert_eq!(p.insert(10, 6), Some((12, 1)));
}

#[test]
fn opens_a_new_shelf_when_the_row_is_full() {
    let mut p = ShelfPacker::new(32, 32);
    assert_eq!(p.insert(20, 8), Some((1, 1)));
    assert_eq!(p.insert(20, 8), Some((1, 10)));
}

#[test]
fn reuses_a_shelf_that_is_tall_enough() {
    let mut p = ShelfPacker::new(64, 64);
    assert_eq!(p.insert(10, 12), Some((1, 1)));
    assert_eq!(p.insert(50, 4), Some((1, 14)));
    assert_eq!(p.insert(10, 10), Some((12, 1)));
}

#[test]
fn rejects_what_does_not_fit_and_clear_resets() {
    let mut p = ShelfPacker::new(16, 16);
    assert_eq!(p.insert(15, 4), None);
    assert_eq!(p.insert(14, 14), Some((1, 1)));
    assert_eq!(p.insert(2, 2), None);
    p.clear();
    assert_eq!(p.insert(14, 14), Some((1, 1)));
}

#[test]
fn zero_sized_rects_take_no_space() {
    let mut p = ShelfPacker::new(16, 16);
    assert_eq!(p.insert(0, 0), Some((0, 0)));
    assert_eq!(p.insert(14, 14), Some((1, 1)));
}
