//! What a nerve does when it is cut, from the outside.

mod bench;

use acton_test::prelude::*;
use bench::{born, sorted, stopped, Bench};
use regrowth::growth::{nerve, Group, Stretch, GROWN};
use regrowth::tissue::Event;
use std::ops::Range;

// Two nerve cells. The fibre of the first one forks, and so does its first
// branch, twice over. It goes on through all three forks to the longer of
// the two tips, and what turns off at each of them is a side branch.
const TRUNK: Range<u32> = 0..30;
const BRANCH: Range<u32> = 30..50;
const TWIG: Range<u32> = 50..62;
const SIDE_TIP: Range<u32> = 62..70;
const TIP: Range<u32> = 70..80;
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
    cut(SIDE_TIP.start + 6, SIDE_TIP.end).await;
    cut(TIP.start + 6, TIP.end).await;
}

#[acton_test]
async fn the_nerve_stops_from_the_tip_and_grows_from_the_cut() {
    let at = TWIG.start + 4;
    let events = cut(at, TIP.end).await;
    // First the end of the fibre stops, segment by segment. The side branch
    // stops as one when it is its turn, and then the rest back to the cut.
    let order = stopped(&events);
    let (end, rest) = order[1..].split_at(TIP.len());
    let (side, rest) = rest.split_at(SIDE_TIP.len());
    assert_eq!(order[0], at);
    assert_eq!(end, TIP.rev().collect::<Vec<_>>());
    assert_eq!(sorted(side.to_vec()), SIDE_TIP.collect::<Vec<_>>());
    assert_eq!(rest, (at + 1..TWIG.end).rev().collect::<Vec<_>>());

    let begun = |cell: u32| {
        let grew = Event::Grew { cell, stage: 1 };
        events.iter().position(|event| *event == grew)
    };
    for cell in (at + 1..SIDE_TIP.end).chain(TIP.start + 1..TIP.end) {
        assert!(begun(cell - 1) < begun(cell), "{cell} grew too early");
    }
    assert!(begun(TWIG.end - 1) < begun(TIP.start));
}

#[acton_test]
async fn a_fibre_grows_to_its_end_however_often_it_forks() {
    // Far more forks one after another than supervisors can nest.
    let mut stretches = Vec::new();
    for _ in 0..30 {
        stretches.extend([(2, 2), (3, 0)]);
    }
    stretches.push((2, 0));
    let stretches = stretches.into_iter();
    let fibre: Vec<Stretch> = stretches
        .map(|(segments, branches)| Stretch { segments, branches })
        .collect();
    Bench::new(nerve(&fibre), 0..152).await.end().await;
}

#[acton_test]
async fn cuts_in_different_places_wear_nobody_out() {
    let mut bench = Bench::new(small(), ALL).await;
    // Each takes the stretch of the one before with it.
    for at in [
        SIDE_TIP.start + 3,
        TWIG.start + 3,
        BRANCH.start + 3,
        20,
        12,
        4,
    ] {
        bench.poke([at]).await;
        let events = bench.grown(at..SIDE_TIP.end).await;
        let tired = |event: &Event| matches!(event, Event::GaveUp { .. });
        assert!(!events.iter().any(tired), "{events:?}");
    }
    bench.end().await;
}

/// Cuts a nerve in one place until its supervisor gives up, and checks that
/// this costs exactly the segments in `path`.
async fn wear_out((nerve, all): (Group, Range<u32>), at: u32, end: u32, path: Range<u32>) {
    let mut bench = Bench::new(nerve, all).await;
    for _ in 0..3 {
        bench.poke([at]).await;
        let events = bench.grown(at..end).await;
        assert_eq!(stopped(&events).len(), (at..end).len());
    }
    bench.poke([at]).await;
    let events = bench.grown(path.clone()).await;
    let gave_up = Event::GaveUp {
        first: path.start,
        cells: path.end - path.start,
    };
    assert!(events.contains(&gave_up), "{events:?}");
    let lost: Vec<u32> = path.collect();
    assert_eq!(sorted(stopped(&events)), lost);
    let whole =
        |event: &&Event| matches!(event, Event::Grew { stage, .. } if *stage == u32::from(GROWN));
    assert_eq!(events.iter().filter(whole).count(), lost.len());
    bench.end().await;
}

#[acton_test]
async fn a_side_branch_cut_in_one_place_too_often_grows_anew() {
    // What it turned off from never hears of it.
    wear_out((small(), ALL), SIDE_TIP.start + 4, SIDE_TIP.end, SIDE_TIP).await;
}

#[acton_test]
async fn a_fibre_cut_in_one_place_too_often_grows_anew() {
    wear_out((small(), ALL), TWIG.start + 6, TIP.end, 0..OTHER_BRANCH.end).await;
}

#[acton_test]
async fn a_side_branch_that_grows_anew_costs_none_at_the_same_fork() {
    let stretch = |segments, branches| Stretch { segments, branches };
    // The longest branch goes on, and the other two turn off together.
    let three = nerve(&[stretch(5, 3), stretch(9, 0), stretch(6, 0), stretch(6, 0)]);
    wear_out((three, 0..26), 16, 20, 14..20).await;
}
