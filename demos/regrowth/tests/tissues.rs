//! What each tissue does when it loses cells, from the outside.

mod bench;

use acton_test::prelude::*;
use bench::{born, sorted, stopped, Bench};
use regrowth::growth::{slide, Sizes};
use regrowth::tissue::Event;
use std::ops::Range;

// Where the cells of a small slide are.
const VILLUS: Range<u32> = 0..30;
const CYST: Range<u32> = 60..76;
const ARM: Range<u32> = 92..292;
const FINGER: Range<u32> = 292..312;
const ALL: Range<u32> = 0..332;

fn small() -> Sizes {
    Sizes {
        villi: vec![30, 30],
        cysts: vec![16, 16],
        arm: 200,
        fingers: vec![20, 20],
        row: 10,
        finger_row: 3,
    }
}

/// Hurts one cell of a grown slide, and tells everything that happens until
/// these cells have grown again.
async fn hurt(cell: u32, replaced: Range<u32>) -> Vec<Event> {
    let mut bench = Bench::new(slide(&small()), ALL).await;
    bench.poke([cell]).await;
    let events = bench.grown(replaced.clone()).await;
    assert_eq!(events[0], Event::Hurt { cell });
    assert_eq!(born(&events), replaced.clone().collect::<Vec<_>>());
    assert_eq!(sorted(stopped(&events)), replaced.collect::<Vec<_>>());
    bench.end().await;
    events
}

#[acton_test]
async fn a_lining_replaces_only_the_cell_that_was_hurt() {
    hurt(VILLUS.start + 7, VILLUS.start + 7..VILLUS.start + 8).await;
}

#[acton_test]
async fn a_cyst_starts_again_with_all_its_cells_and_no_other_cyst_does() {
    let cell = CYST.start + 5;
    let events = hurt(cell, CYST).await;
    let mut order = vec![cell];
    order.extend(CYST.rev().filter(|it| *it != cell));
    assert_eq!(stopped(&events), order);
}

#[acton_test]
async fn an_arm_regrows_what_was_beyond_the_cut_with_the_whole_hand() {
    let cut = ARM.start + 120;
    let events = hurt(cut, cut..ALL.end).await;
    // No finger grows before the whole arm has begun to.
    let last =
        |event: &Event| matches!(event, Event::Grew { cell, stage: 1 } if ARM.contains(cell));
    let first = |event: &Event| matches!(event, Event::Grew { cell, .. } if *cell >= ARM.end);
    assert!(events.iter().rposition(last) < events.iter().position(first));
}

#[acton_test]
async fn a_cut_finger_costs_no_other_finger() {
    hurt(FINGER.start + 12, FINGER.start + 12..FINGER.end).await;
}

#[acton_test]
async fn everything_grows_back_when_many_cells_are_hurt_at_once() {
    let mut bench = Bench::new(slide(&small()), ALL).await;
    let cut = ARM.start + 80;
    let wounds = (VILLUS.start + 3..VILLUS.start + 12)
        .chain(CYST.start + 2..CYST.start + 9)
        .chain((cut..cut + 30).rev())
        .chain(FINGER.start + 4..FINGER.start + 9);
    bench.poke(wounds).await;
    let events = bench.grown(cut..ALL.end).await;
    // What is nearer the body stays, and so do the other groups.
    let touched = |cell: &u32| {
        (VILLUS.start + 3..VILLUS.start + 12).contains(cell) || CYST.contains(cell) || *cell >= cut
    };
    let strangers: Vec<u32> = stopped(&events)
        .into_iter()
        .filter(|cell| !touched(cell))
        .collect();
    assert_eq!(strangers, []);

    // All of them still answer to their supervisors.
    for cell in [VILLUS.start + 5, CYST.start + 3, cut + 10] {
        bench.poke([cell]).await;
        bench.grown(cell..cell + 1).await;
    }
    bench.end().await;
}

#[acton_test]
async fn a_group_that_loses_one_cell_too_often_is_started_again_itself() {
    let mut bench = Bench::new(slide(&small()), ALL).await;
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
