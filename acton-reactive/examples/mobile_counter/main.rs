//! Run `cargo run -p acton-reactive --features wasm --example mobile_counter`.
//! The caller has the only initial binary. Its handle survives worker loss.
#[path = "../support/peers.rs"]
mod peers;
#[path = "../support/sites.rs"]
mod sites;

use acton_reactive::{
    distributed::{AgentUri, Node, RemoteMessage},
    fleet::{Phase, Placement},
    prelude::*,
};
use sites::Sites;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(15);

#[acton_message(wire)]
struct Add(u32);
impl Request for Add {
    type Response = u32;
}
impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "counter.add.v1";
}

#[acton_message(wire)]
struct Reset;
impl RemoteMessage for Reset {
    const MESSAGE_TYPE: &'static str = "counter.reset.v1";
}

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    // Local demonstration with ephemeral certificates and temporary files.
    let sites = Sites::start().await?;
    let [first, second] = sites.workers.each_ref().map(Node::id);
    let caller = sites.caller.id();
    let uri = AgentUri::parse("agent://demo.example/counters/mobile_01h455vb4pex5vsknk084sn02q")?;
    let plan = Placement::new(uri, "mobile.counter.v1", sites.ids)
        .wasm()
        .allow(caller)
        .admin(caller)
        .eligible(first)
        .eligible(second)
        .request::<Add>()?
        .message::<Reset>()?;
    let dir = tempfile::tempdir()?;
    let mut voters = Vec::new();
    for (index, node) in sites.voters.iter().enumerate() {
        voters.push(
            node.create_placement(&plan, dir.path().join(index.to_string()))
                .await?,
        );
    }
    let original = sites.workers[0].offer_wasm(&plan)?;
    let controller = sites.caller.deployment(&plan)?;
    let counter = sites.caller.placed_actor(&plan)?;
    controller
        .wait_for(WAIT, |s| s.phase == Phase::AwaitingModule)
        .await?;
    let code = wat::parse_str(include_str!("counter.wat"))?;
    controller.deploy(&code).await?;
    drop(code);
    let before = controller.wait_running(WAIT).await?;
    assert_eq!(before.worker, Some(first));
    counter.wait_available(WAIT).await?;
    let value = counter.ask(Add(37)).await?;
    assert_eq!(value, 37);
    println!("The first worker committed {value}.");

    // A new host starts without code. Once the first worker disappears
    // the controllers assign its replacement and restore the checkpoint.
    let replacement = sites.workers[1].offer_wasm(&plan)?;
    sites.workers[0].shutdown().await;
    let after = controller
        .wait_for(WAIT, |s| s.worker == Some(second))
        .await?;
    assert!(after.epoch > before.epoch);
    assert_eq!(original.epoch(), None);
    assert_eq!(replacement.epoch(), Some(after.epoch));
    counter.wait_available(WAIT).await?;
    let total = counter.ask(Add(5)).await?;
    assert_eq!(total, 42);
    println!("The replacement loaded the module and added five to reach {total}.");
    counter.send(Reset).await?;
    assert_eq!(counter.ask(Add(0)).await?, 0);
    controller.stop().await?;
    replacement.shutdown().await;
    for voter in voters {
        voter.shutdown().await;
    }
    sites.shutdown().await
}
