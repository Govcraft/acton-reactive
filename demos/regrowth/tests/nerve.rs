//! What a nerve does when it is cut, from the outside.

mod bench;

use acton_test::prelude::*;
use bench::{born, sorted, stopped, Bench};
use regrowth::growth::{nerve, Group, Stretch, GROWN};
use regrowth::tissue::Event;
use std::ops::Range;

// Two nerve cells. The fibre of the first one forks, and so does its first
// branch, twice over.
const TRUNK: Range<u32> = 0..30;
const BRANCH: Range<u32> = 30..50;
const TWIG: Range<u32> = 50..62;
const TIPS: Range<u32> = 62..80;
const OTHER_TWIG: Range<u32> = 80..95;
const OTHER_BRANCH: Range<u32> = 95..120;
const ALL: Range<u32> = 0..160;

fn small() -> Group {
    let stretch = |segments, branches| Stretch { segments, branches };
    nerve(&[
        stretch(30, 2),
        stretch(20, 2),
        stretch(12, 2),
        stretch(8, 0),
        stretch(10, 0),
        stretch(15, 0),
        stretch(25, 0),
        stretch(40, 0),
    ])
}

/// Cuts a grown nerve here, and checks that this stops and starts exactly
/// the segments up to `end`.
async fn cut(at: u32, end: u32) -> Vec<Event> {
    let mut bench = Bench::new(small(), ALL).await;
    bench.poke([at]).await;
    let events = bench.grown(at..end).await;
    let lost: Vec<u32> = (at..end).collect();
    assert_eq!(events[0], Event::Hurt { cell: at });
    assert_eq!(sorted(stopped(&events)), lost);
    assert_eq!(born(&events), lost);
    bench.end().await;
    events
}

#[acton_test]
async fn a_cut_takes_all_that_goes_on_from_there_and_no_other_nerve() {
    cut(TRUNK.start + 10, OTHER_BRANCH.end).await;
}

#[acton_test]
async fn a_cut_branch_costs_neither_its_neighbour_nor_what_it_came_from() {
    cut(BRANCH.start + 5, OTHER_TWIG.end).await;
}

#[acton_test]
async fn a_cut_near_a_tip_costs_only_the_tip() {
    cut(TIPS.start + 6, TIPS.start + 8).await;
}

#[acton_test]
async fn the_nerve_stops_from_the_tips_and_grows_from_the_cut() {
    let events = cut(TWIG.start + 4, TIPS.end).await;
    // What goes on from the fork stops as one, and then the stretch itself
    // does, segment by segment, back to the cut.
    let order = stopped(&events);
    let (beyond, stretch) = order[1..].split_at(TIPS.len());
    assert_eq!(order[0], TWIG.start + 4);
    assert_eq!(sorted(beyond.to_vec()), TIPS.collect::<Vec<_>>());
    let back: Vec<u32> = (TWIG.start + 5..TWIG.end).rev().collect();
    assert_eq!(stretch, back);

    let begun = |cell: u32| {
        let grew = Event::Grew { cell, stage: 1 };
        events.iter().position(|event| *event == grew)
    };
    for cell in TWIG.start + 5..TIPS.start + 8 {
        assert!(begun(cell - 1) < begun(cell), "{cell} grew too early");
    }
    assert!(begun(TWIG.end - 1) < begun(TIPS.start + 8));
}

#[acton_test]
async fn cuts_in_different_places_wear_nobody_out() {
    let mut bench = Bench::new(small(), ALL).await;
    // Each takes the stretch of the one before with it.
    for at in [TIPS.start + 3, TWIG.start + 3, BRANCH.start + 3, 20, 12, 4] {
        bench.poke([at]).await;
        let events = bench.grown(at..TIPS.start + 8).await;
        let tired = |event: &Event| matches!(event, Event::GaveUp { .. });
        assert!(!events.iter().any(tired), "{events:?}");
    }
    bench.end().await;
}

#[acton_test]
async fn a_stretch_that_is_cut_in_one_place_too_often_grows_anew() {
    let mut bench = Bench::new(small(), ALL).await;
    let at = TWIG.start + 6;
    for _ in 0..3 {
        bench.poke([at]).await;
        let events = bench.grown(at..TIPS.end).await;
        assert_eq!(stopped(&events).len(), (at..TIPS.end).len());
    }
    bench.poke([at]).await;
    let events = bench.grown(TWIG.start..TIPS.end).await;
    let gave_up = Event::GaveUp {
        first: TWIG.start,
        cells: TIPS.end - TWIG.start,
    };
    assert!(events.contains(&gave_up), "{events:?}");
    // What it grew from never heard of it, nor did its neighbours.
    let lost: Vec<u32> = (TWIG.start..TIPS.end).collect();
    assert_eq!(sorted(stopped(&events)), lost);
    let whole =
        |event: &&Event| matches!(event, Event::Grew { stage, .. } if *stage == u32::from(GROWN));
    assert_eq!(events.iter().filter(whole).count(), lost.len());
    bench.end().await;
}
