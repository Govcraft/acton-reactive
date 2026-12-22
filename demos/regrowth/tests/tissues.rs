//! What a gut and the cysts of a testis do when they lose cells, from the
//! outside.

mod bench;

use acton_test::prelude::*;
use bench::{born, sorted, stopped, Bench};
use regrowth::growth::{gut, testis, Group};
use regrowth::tissue::Event;
use std::ops::Range;

/// Two villi, and where the cells of the first one are.
fn villi() -> (Group, Range<u32>) {
    (gut(&[30, 30]), 0..60)
}
const VILLUS: Range<u32> = 0..30;

fn cysts() -> (Group, Range<u32>) {
    (testis(&[16, 16, 16]), 0..48)
}
const CYST: Range<u32> = 16..32;

/// Hurts one cell of a grown tissue, and tells everything that happens
/// until these cells have grown again.
async fn hurt((tissue, all): (Group, Range<u32>), cell: u32, replaced: Range<u32>) -> Vec<Event> {
    let mut bench = Bench::new(tissue, all).await;
    bench.poke([cell]).await;
    let events = bench.grown(replaced.clone()).await;
    assert_eq!(events[0], Event::Hurt { cell });
    assert_eq!(born(&events), replaced.clone().collect::<Vec<_>>());
    assert_eq!(sorted(stopped(&events)), replaced.collect::<Vec<_>>());
    bench.end().await;
    events
}

/// Hurts all of these at once, checks that nothing else stopped but what is
/// in `touched`, and that each still answers to its supervisor.
async fn hurt_many((tissue, all): (Group, Range<u32>), cells: Range<u32>, touched: Range<u32>) {
    let mut bench = Bench::new(tissue, all).await;
    bench.poke(cells.clone()).await;
    let events = bench.grown(touched.clone()).await;
    assert_eq!(sorted(stopped(&events)), touched.collect::<Vec<_>>());
    let again = cells.start + 1;
    bench.poke([again]).await;
    bench.grown(again..again + 1).await;
    bench.end().await;
}

#[acton_test]
async fn a_lining_replaces_only_the_cell_that_was_hurt() {
    hurt(villi(), 7, 7..8).await;
}

#[acton_test]
async fn a_cyst_starts_again_with_all_its_cells_and_no_other_cyst_does() {
    let cell = CYST.start + 5;
    let events = hurt(cysts(), cell, CYST).await;
    let mut order = vec![cell];
    order.extend(CYST.rev().filter(|it| *it != cell));
    assert_eq!(stopped(&events), order);
}

#[acton_test]
async fn a_lining_replaces_many_cells_at_once() {
    hurt_many(villi(), 3..12, 3..12).await;
}

#[acton_test]
async fn a_cyst_that_loses_many_cells_at_once_starts_again() {
    hurt_many(cysts(), CYST.start + 2..CYST.start + 9, CYST).await;
}

#[acton_test]
async fn a_group_that_loses_one_cell_too_often_is_started_again_itself() {
    let (tissue, all) = villi();
    let mut bench = Bench::new(tissue, all).await;
    let cell = VILLUS.start + 3;
    for _ in 0..3 {
        bench.poke([cell]).await;
        let events = bench.grown(cell..cell + 1).await;
        assert_eq!(stopped(&events), [cell]);
    }
    bench.poke([cell]).await;
    let events = bench.grown(VILLUS).await;
    let gave_up = Event::GaveUp {
        first: VILLUS.start,
        cells: 30,
    };
    assert!(events.contains(&gave_up), "{events:?}");
    // The other groups never heard of it.
    assert_eq!(sorted(stopped(&events)), VILLUS.collect::<Vec<_>>());
    bench.end().await;
}
