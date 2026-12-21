//! Run on the host or on QEMU's Cortex-M4. See the crate README for commands.

#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

use core::ops::ControlFlow;

use acton_core::{acton_actor, acton_message};
use acton_embassy::EmbassyInbox;
use acton_executor::{run_mailbox, TurnBudget};
use embassy_executor::Executor;
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal,
};
use static_cell::StaticCell;

#[cfg(target_os = "none")]
use cortex_m as _;
#[cfg(target_os = "none")]
use semihosting::{println, process};
#[cfg(not(target_os = "none"))]
use std::process;

#[acton_actor]
struct Counter {
    total: u32,
}

#[acton_message]
enum Command {
    Add(u32),
    Finish,
}

static INBOX: Channel<CriticalSectionRawMutex, Command, 4> = Channel::new();
static RESULT: Signal<CriticalSectionRawMutex, u32> = Signal::new();

#[embassy_executor::task]
async fn counter() {
    let mut state = Counter::default();
    let budget = TurnBudget::new(2).expect("nonzero turn budget");
    let result = run_mailbox(
        EmbassyInbox::new(INBOX.receiver()),
        budget,
        async move |message| match message {
            Command::Add(value) => {
                state.total += value;
                ControlFlow::Continue(())
            }
            Command::Finish => ControlFlow::Break(state.total),
        },
    )
    .await;
    if let Some(total) = result {
        RESULT.signal(total);
    }
}

#[cfg_attr(target_os = "none", cortex_m_rt::entry)]
fn main() -> ! {
    static EXECUTOR: StaticCell<Executor> = StaticCell::new();
    EXECUTOR.init_with(Executor::new).run(|spawner| {
        spawner.spawn(counter().expect("one counter task"));
        spawner.spawn(producer().expect("one producer task"));
    });
}

#[embassy_executor::task]
async fn producer() {
    for n in 1..=10 {
        INBOX.send(Command::Add(n)).await;
    }
    INBOX.send(Command::Finish).await;
    let total = RESULT.wait().await;
    assert_eq!(total, 55);
    println!("Counter processed 10 additions. Total = {total}");
    process::exit(0);
}
