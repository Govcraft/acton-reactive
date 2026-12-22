//! One sky that two hosts look after together, each half of it.

mod roll;

use acton_test::prelude::*;
use roll::Roll;
use runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use runtime::time::sleep;
use starburst::dice::Dice;
use starburst::engine::{tend, Books, Dawn, Letter, Order, Report, Sighting, Watch};
use starburst::patch::Patch;
use starburst::space::{scatter, Care, Extent};
use starburst::stellar::Laws;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const PATIENT: Duration = Duration::from_secs(30);

/// One of the hosts, as whoever carries the letters knows it.
struct Host {
    orders: UnboundedSender<Order>,
    seen: UnboundedReceiver<Sighting>,
    reports: UnboundedReceiver<Report>,
    letters: UnboundedReceiver<(u32, Letter)>,
}

impl Host {
    fn begin(dawn: Dawn, laws: Laws) -> Self {
        let (watch, seen) = Watch::new();
        let (orders, desk) = unbounded_channel();
        let (reporter, reports) = unbounded_channel();
        let (post, letters) = unbounded_channel();
        runtime::spawn(tend(dawn, laws, watch, desk, reporter, post));
        Self {
            orders,
            seen,
            reports,
            letters,
        }
    }
}

/// Carries every letter to the host it is for, the way the page does.
fn carry(hosts: &mut [Host]) -> usize {
    let mut stars = 0;
    for from in 0..hosts.len() {
        while let Ok((to, letter)) = hosts[from].letters.try_recv() {
            stars += usize::from(matches!(letter, Letter::Star(_)));
            let read = Letter::read(&letter.written()).expect("it can be read");
            assert_eq!(read, letter);
            let to = usize::try_from(to).expect("a small number");
            assert_ne!(to, from);
            hosts[to]
                .orders
                .send(Order::Deliver(read))
                .expect("it is running");
        }
    }
    stars
}

/// What the books of all hosts come to.
async fn matter(hosts: &mut [Host]) -> (f64, Vec<Books>) {
    let mut all = Vec::new();
    for host in hosts {
        host.orders.send(Order::Audit).expect("it is running");
        loop {
            if let Some(Report::Books(books)) = host.reports.recv().await {
                all.push(books);
                break;
            }
        }
    }
    let sum = all.iter().map(|books| {
        let gas = books.medium.mass() + books.clouds.mass();
        gas + books.loose + books.counted
    });
    (sum.sum(), all)
}

#[acton_test]
async fn stars_cross_from_one_host_to_another_and_nothing_is_lost() {
    const STARS: u32 = 1200;
    let laws = Laws {
        giants: 0.4,
        wind: 0.02,
        rain: Duration::from_millis(200),
        ..Laws::default()
    };
    let extent = Extent::of(STARS, 1.6);
    let dawn = |nth: u32| Dawn {
        extent,
        stars: scatter(STARS, extent, &mut Dice::new(11)),
        care: Care::OneForOne,
        seed: 11,
        patch: Patch::new(nth, 2, 1),
    };
    let mut hosts = [Host::begin(dawn(0), laws), Host::begin(dawn(1), laws)];
    // What each star weighed at first, and who has told of it last.
    let mut first: BTreeMap<u32, f64> = BTreeMap::new();
    let mut keeper: BTreeMap<u32, usize> = BTreeMap::new();
    let mut roll = Roll::default();
    let (mut over, mut moved, mut merged, mut bursts) = (0, 0, 0, 0);
    let deadline = Instant::now() + PATIENT;
    // The first is to have less of the sky once some have crossed, and then
    // many of its stars are the other's.
    let mut borders = Patch::new(0, 2, 1).borders;
    let mut divided = false;
    while over < 200 || moved < 200 || merged < 60 || bursts < 5 {
        assert!(
            Instant::now() < deadline,
            "{over} crossed, {moved} seen there, {merged} met, {bursts} exploded"
        );
        for (nth, host) in hosts.iter_mut().enumerate() {
            while let Ok(sighting) = host.seen.try_recv() {
                roll.note(&sighting);
                match sighting {
                    Sighting::Seen { star, mass, .. } => {
                        first.entry(star).or_insert(mass);
                        let before = keeper.insert(star, nth);
                        moved += u32::from(before.is_some_and(|before| before != nth));
                    }
                    Sighting::Merged { .. } => merged += 1,
                    Sighting::Burst { .. } => bursts += 1,
                    _ => {}
                }
            }
        }
        over += carry(&mut hosts);
        if over >= 20 && !divided {
            divided = true;
            for _ in 0..5 {
                borders = borders.eased(&[1.0, 0.0], 2);
            }
            for host in &hosts {
                let order = Order::Divide(borders);
                host.orders.send(order).expect("it is running");
            }
        }
        sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(first.len(), usize::try_from(STARS).expect("few"));
    assert_eq!(roll.silent(), [], "nobody rings for these");
    let whole: f64 = first.values().sum();
    // What is on its way between two of them is in neither book, so this is
    // counted until nothing is.
    let calm = Laws {
        beat: Duration::from_hours(24),
        wind: 0.0,
        glow: 0.0,
        rain: Duration::from_hours(24),
        ..laws
    };
    for host in &hosts {
        host.orders
            .send(Order::Decree(calm))
            .expect("it is running");
    }
    let mut counts = Vec::new();
    for _ in 0..200 {
        carry(&mut hosts);
        let (count, books) = matter(&mut hosts).await;
        if (count - whole).abs() < 1e-6 {
            assert!(books.iter().all(|books| books.free > 0), "{books:?}");
            return;
        }
        counts.push(count);
        sleep(Duration::from_millis(20)).await;
    }
    panic!("there were {whole} suns, and then {counts:?}");
}
