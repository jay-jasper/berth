use berth_app::smoke::{all_presented, mask};
use berth_shell::types::SlotId;

#[test]
fn mask_sets_one_bit_per_slot() {
    assert_eq!(mask(&[SlotId(1), SlotId(2)]), 0b110);
}

#[test]
fn all_presented_needs_every_slot() {
    let slots = [SlotId(1), SlotId(2)];
    assert!(!all_presented(0b010, &slots));
    assert!(all_presented(0b110, &slots));
    assert!(all_presented(0b111, &slots));
}
