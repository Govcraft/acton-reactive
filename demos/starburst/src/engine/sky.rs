//! The sky as a whole: starting it, and answering whoever looks at it.

use super::abroad::{ferry, Letter};
use super::fabric::Fabric;
use super::messages::{
    Aftershock, Audit, Decree, Describe, Divide, Enrol, Find, FirstLight, Found, Pour, Survey,
};
use super::region::{regional, First, Making, Region, TICK};
use super::star::{habits, newborn};
use super::watch::{Books, Dawn, Order, Report, Sighting, Watch};
use super::{tell, Trouble};
use crate::dice::Dice;
use crate::matter::Matter;
use crate::space::{Bulk, Currents};
use crate::stellar::{Kind, Laws};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::{UnboundedReceiver, UnboundedSender};
use acton_reactive::runtime::sync::watch::Sender;
use std::time::Duration;

/// Where what is meant for other hosts goes: which patch it is for, and
/// what it says.
pub type Post = UnboundedSender<(u32, Letter)>;

/// Starts the sky, then every star it begins with, for as long as
/// someone is there to give it orders.
async fn begin(
    app: &mut ActorRuntime,
    dawn: &Dawn,
    laws: Laws,
    watch: &Watch,
    orders: &UnboundedReceiver<Order>,
    post: &Post,
) -> Result<ActorHandle, Trouble> {
    let making = Making {
        care: dawn.care,
        broker: app.broker(),
        watch: watch.clone(),
        habits: habits(watch),
    };
    // The stars of the open sky have nothing to do with each other.
    let config = regional(ActorConfig::new_with_name("sky")?)
        .with_supervision_strategy(SupervisionStrategy::OneForOne);
    let mut sky = app.new_supervisor_with_config::<Region>(config);
    sky.model.first = Some(First::default());
    sky.model.fabric = Some(Sender::new(Fabric::default()));
    sky.model.extent = dawn.extent;
    sky.model.seed = dawn.seed;
    sky.model.laws = laws;
    let own = u64::from(dawn.patch.nth) << 40;
    sky.model.dice = Dice::new(u64::from(dawn.seed) ^ 0x5350_4143_4500_0000 ^ own);
    sky.model.patch = dawn.patch;
    sky.model.founded = dawn.patch.first();
    for other in dawn.patch.others() {
        let ferry = ferry(app, other, post.clone(), watch).await?;
        sky.model.ferries.insert(other, ferry);
    }
    let mut dice = Dice::new(u64::from(dawn.seed) ^ 0x4441_574e_0000_0000);
    let currents = Currents::new(dawn.extent, &mut dice);
    sky.model.currents = currents.clone();
    making.equip(&mut sky);
    sky.after_start(move |actor| {
        drop(actor.handle().send_after(Survey, TICK));
        async {}
    });
    let sky = sky.start().await;

    let mut stars = 0;
    for (index, at) in dawn.stars.iter().enumerate() {
        if orders.is_closed() {
            return Ok(sky.into());
        }
        let star = u32::try_from(index)?;
        let matter = Matter::pristine(laws.appetite(dice.roll()));
        if dawn.patch.of(*at, dawn.extent) != dawn.patch.nth {
            // Another host starts it.
            continue;
        }
        let enrol = Enrol {
            star,
            life: 0,
            kind: Kind::Star,
            bulk: Bulk {
                matter,
                heat: newborn(matter),
                at: *at,
                speed: currents.at(*at),
                ghost: 0.0,
                swell: 0.0,
                ash: 0.0,
            },
        };
        tell(&sky, enrol).await;
        stars += 1;
    }
    sky.ask_with_timeout(FirstLight(stars), Duration::from_secs(60))
        .await?;
    watch.report(Sighting::Ready(stars));
    Ok(sky.into())
}

/// Asks the sky and every cluster for their books and adds them up.
async fn audit(sky: &ActorHandle) -> Result<Books, Trouble> {
    let ledger = sky.ask(Audit).await?;
    let mut books = Books {
        medium: ledger.gas,
        free: ledger.members,
        loose: ledger.stars,
        bound: ledger.bound,
        clusters: u32::try_from(ledger.clusters.len())?,
        ..Books::default()
    };
    for cluster in &ledger.clusters {
        // One that dissolved since then has given its gas away.
        let Ok(ledger) = cluster.ask(Audit).await else {
            continue;
        };
        books.clouds += ledger.gas;
        books.counted += ledger.stars;
    }
    Ok(books)
}

/// Finds a star, wherever it is now, and asks it to describe itself.
async fn inspect(sky: &ActorHandle, star: u32) -> Result<Report, Trouble> {
    let found = match sky.ask(Find(star)).await? {
        // The cluster may have dissolved just now.
        Found::Within(cluster) => cluster.ask(Find(star)).await.unwrap_or(Found::Nobody),
        found => found,
    };
    let Found::Star(handle) = found else {
        return Ok(Report::Nobody(star));
    };
    // A star that stopped a moment ago cannot answer.
    let portrait = handle
        .ask_with_timeout(Describe, Duration::from_millis(300))
        .await;
    Ok(portrait.map_or(Report::Nobody(star), Report::Portrait))
}

/// Runs a sky until the sender of `orders` is dropped, then shuts every
/// actor down.
///
/// # Errors
///
/// Fails when an actor cannot be started or stops answering.
pub async fn tend(
    dawn: Dawn,
    laws: Laws,
    watch: Watch,
    mut orders: UnboundedReceiver<Order>,
    reports: UnboundedSender<Report>,
    post: Post,
) -> Result<(), Trouble> {
    let mut app = ActonApp::launch_async().await;
    let sky = begin(&mut app, &dawn, laws, &watch, &orders, &post).await?;
    while let Some(order) = orders.recv().await {
        match order {
            Order::Deliver(Letter::News(news)) => tell(&sky, news).await,
            Order::Deliver(Letter::Star(star)) => tell(&sky, star).await,
            Order::Deliver(Letter::Blast(blast)) => tell(&sky, Aftershock(blast)).await,
            Order::Deliver(Letter::Fall(fall)) => tell(&sky, fall).await,
            Order::Divide(borders) => tell(&sky, Divide(borders)).await,
            Order::Heat(stars, heat) => tell(&sky, Pour { stars, heat }).await,
            Order::Decree(laws) => {
                // Every region passes them on before it does anything else,
                // so the next order finds them in force everywhere.
                sky.ask(Decree(laws)).await?;
            }
            Order::Inspect(star) => {
                reports.send(inspect(&sky, star).await?).ok();
            }
            Order::Audit => {
                reports.send(Report::Books(audit(&sky).await?)).ok();
            }
        }
    }
    app.shutdown_all().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::messages::{Enrol, Find, Found, Gone, Left};
    use super::{begin, tell, Bulk, Dawn, Kind, Laws, Matter, Sighting, Watch};
    use crate::space::{Care, Extent};
    use acton_reactive::prelude::{ActonApp, ActorHandle, ActorHandleInterface};
    use acton_reactive::runtime::mpsc::unbounded_channel;
    use acton_test::prelude::*;

    /// The actor that is this star now, for the region that supervises it.
    async fn who(region: &ActorHandle, star: u32) -> Option<ActorHandle> {
        match region.ask(Find(star)).await {
            Ok(Found::Star(handle)) => Some(handle),
            _ => None,
        }
    }

    #[acton_test]
    async fn a_star_that_comes_back_is_not_taken_for_the_one_it_was() {
        let mut app = ActonApp::launch_async().await;
        let (watch, mut seen) = Watch::new();
        let (_orders, desk) = unbounded_channel();
        let dawn = Dawn {
            extent: Extent::default(),
            stars: vec![(0.2, 0.2), (0.8, 0.8)],
            care: Care::OneForOne,
            seed: 7,
            ..Dawn::default()
        };
        let (post, _) = unbounded_channel();
        let sky = begin(&mut app, &dawn, Laws::default(), &watch, &desk, &post)
            .await
            .expect("the sky starts");
        let formed = Sighting::Formed { star: 0, life: 0 };
        while seen.recv().await.expect("it forms") != formed {}
        let before = who(&sky, 0).await.expect("it is there");
        // It moves away and is back before its first actor has ended.
        let left = Left {
            star: 0,
            actor: before.id(),
            cluster: Some(9),
        };
        tell(&sky, left.clone()).await;
        assert!(who(&sky, 0).await.is_none());
        let back = Enrol {
            star: 0,
            life: 0,
            kind: Kind::Star,
            bulk: Bulk {
                matter: Matter::pristine(0.5),
                at: (0.4, 0.4),
                ..Bulk::default()
            },
        };
        tell(&sky, back).await;
        while seen.recv().await.expect("it forms again") != formed {}
        let after = who(&sky, 0).await.expect("it is back");
        assert_ne!(after.id(), before.id());
        // What is still on its way about the first does not touch it.
        tell(&sky, left).await;
        let gone = Gone {
            star: 0,
            cluster: Some(9),
        };
        tell(&sky, gone).await;
        let still = who(&sky, 0).await.expect("it stays");
        assert_eq!(still.id(), after.id());
        app.shutdown_all().await.expect("the sky ends");
    }
}
