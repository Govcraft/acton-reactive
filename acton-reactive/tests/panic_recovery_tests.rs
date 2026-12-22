/*
 * Copyright (c) 2024. Govcraft
 *
 * Licensed under either of
 *   * Apache License, Version 2.0 (the "License");
 *     you may not use this file except in compliance with the License.
 *     You may obtain a copy of the License at http://www.apache.org/licenses/LICENSE-2.0
 *   * MIT license: http://opensource.org/licenses/MIT
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the applicable License for the specific language governing permissions and
 * limitations under that License.
 */

//! Tests for panic recovery in message handlers.
//!
//! These tests verify that panics in message handlers are caught and the actor
//! continues processing subsequent messages without crashing.
//!
//! These tests only run when the `catch-handler-panics` feature is enabled,
//! since without it panics propagate and abort the actor task.
#![cfg(feature = "catch-handler-panics")]
//!
//! Each test intentionally triggers a panic to verify the handler contract.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use acton_reactive::prelude::*;

/// Test actor state for panic recovery tests
#[derive(Debug, Default, Clone)]
struct PanicTestActor;

/// Message that triggers a panic in the handler
#[acton_message]
struct PanicMessage;

/// Message that triggers a panic with a custom string payload
#[acton_message]
struct PanicWithMessage {
    message: String,
}

/// Normal message that increments a counter
#[acton_message]
struct IncrementCounter;

/// Message for read-only handler that panics
#[acton_message]
struct ReadOnlyPanicMessage;

/// Message for read-only handler that succeeds
#[acton_message]
struct ReadOnlySuccessMessage;

/// Test that an actor continues processing messages after a mutable handler panics.
#[acton_test::prelude::acton_test(flavor = "current_thread", allow_panics)]
async fn test_actor_continues_after_mutable_handler_panic() -> anyhow::Result<()> {
    let mut runtime = ActonApp::launch_async().await;
    let counter = Arc::new(AtomicU32::new(0));
    let counter_clone = counter.clone();

    let mut actor = runtime.new_actor::<PanicTestActor>();
    actor
        .mutate_on::<PanicMessage>(|_actor, _ctx| {
            panic!("Intentional test panic in mutable handler");
        })
        .mutate_on::<IncrementCounter>(move |_actor, _ctx| {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Reply::ready()
        });

    let handle = actor.start().await;

    // Send panic-triggering message
    handle.send(PanicMessage).await;

    // Give time for the panic to be processed
    runtime::time::sleep(Duration::from_millis(50)).await;

    // Actor should still be alive and process subsequent messages
    handle.send(IncrementCounter).await;
    handle.send(IncrementCounter).await;

    runtime::time::sleep(Duration::from_millis(50)).await;

    // Verify actor continued processing after panic
    assert_eq!(
        counter.load(Ordering::SeqCst),
        2,
        "Actor should have processed 2 IncrementCounter messages after panic"
    );

    handle.stop().await?;
    Ok(())
}

/// Test that read-only handlers continue after one panics.
#[acton_test::prelude::acton_test(flavor = "current_thread", allow_panics)]
async fn test_readonly_handlers_continue_after_panic() -> anyhow::Result<()> {
    let mut runtime = ActonApp::launch_async().await;
    let success_counter = Arc::new(AtomicU32::new(0));
    let success_counter_clone = success_counter.clone();

    let mut actor = runtime.new_actor::<PanicTestActor>();
    actor
        .act_on::<ReadOnlyPanicMessage>(|_actor, _ctx| {
            panic!("Intentional test panic in read-only handler");
        })
        .act_on::<ReadOnlySuccessMessage>(move |_actor, _ctx| {
            success_counter_clone.fetch_add(1, Ordering::SeqCst);
            Reply::ready()
        });

    let handle = actor.start().await;

    // Send panic-triggering message
    handle.send(ReadOnlyPanicMessage).await;

    // Give time for the panic to be processed
    runtime::time::sleep(Duration::from_millis(50)).await;

    // Actor should still process subsequent read-only messages
    handle.send(ReadOnlySuccessMessage).await;
    handle.send(ReadOnlySuccessMessage).await;

    runtime::time::sleep(Duration::from_millis(50)).await;

    // Verify actor continued processing after panic
    assert_eq!(
        success_counter.load(Ordering::SeqCst),
        2,
        "Actor should have processed 2 ReadOnlySuccessMessage messages after panic"
    );

    handle.stop().await?;
    Ok(())
}

#[acton_test::prelude::acton_test(flavor = "current_thread", allow_panics)]
async fn a_panic_after_suspension_does_not_break_the_read_barrier() -> anyhow::Result<()> {
    let mut system = ActonApp::launch_async().await;
    let mut actor = system.new_actor::<PanicTestActor>();
    let completed = Arc::new(AtomicU32::new(0));
    let seen = completed.clone();
    let after_barrier = completed.clone();
    actor.act_on::<ReadOnlyPanicMessage>(|_, _| {
        Reply::pending(async {
            runtime::task::yield_now().await;
            panic!("panic on a later poll");
        })
    });
    actor.act_on::<ReadOnlySuccessMessage>(move |_, _| {
        let seen = seen.clone();
        Reply::pending(async move {
            runtime::task::yield_now().await;
            seen.fetch_add(1, Ordering::Relaxed);
        })
    });
    actor.mutate_on_sync::<IncrementCounter>(move |_, _| {
        // This only reaches two if the read finished before the mutation ran.
        let _ = after_barrier.compare_exchange(1, 2, Ordering::Relaxed, Ordering::Relaxed);
    });
    let handle = actor.start().await;
    handle.send(ReadOnlyPanicMessage).await;
    handle.send(ReadOnlySuccessMessage).await;
    handle.send(IncrementCounter).await;
    runtime::time::timeout(Duration::from_secs(5), handle.stop()).await??;
    assert_eq!(completed.load(Ordering::Relaxed), 2);
    system.shutdown_all().await?;
    Ok(())
}

/// Test that panic message content is preserved (verifiable via logs).
#[acton_test::prelude::acton_test(flavor = "current_thread", allow_panics)]
async fn test_panic_with_custom_message() -> anyhow::Result<()> {
    let mut runtime = ActonApp::launch_async().await;
    let counter = Arc::new(AtomicU32::new(0));
    let counter_clone = counter.clone();

    let mut actor = runtime.new_actor::<PanicTestActor>();
    actor
        .mutate_on::<PanicWithMessage>(|_actor, ctx| {
            let msg = ctx.message().message.clone();
            panic!("Custom panic: {msg}");
        })
        .mutate_on::<IncrementCounter>(move |_actor, _ctx| {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Reply::ready()
        });

    let handle = actor.start().await;

    // Send panic-triggering message with custom content
    handle
        .send(PanicWithMessage {
            message: "test panic payload".to_string(),
        })
        .await;

    runtime::time::sleep(Duration::from_millis(50)).await;

    // Actor should still be alive
    handle.send(IncrementCounter).await;

    runtime::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(
        counter.load(Ordering::SeqCst),
        1,
        "Actor should continue after custom panic message"
    );

    handle.stop().await?;
    Ok(())
}

/// Test multiple panics don't crash the actor.
#[acton_test::prelude::acton_test(flavor = "current_thread", allow_panics)]
async fn test_multiple_panics_handled() -> anyhow::Result<()> {
    let mut runtime = ActonApp::launch_async().await;
    let counter = Arc::new(AtomicU32::new(0));
    let counter_clone = counter.clone();

    let mut actor = runtime.new_actor::<PanicTestActor>();
    actor
        .mutate_on::<PanicMessage>(|_actor, _ctx| {
            panic!("Repeated panic");
        })
        .mutate_on::<IncrementCounter>(move |_actor, _ctx| {
            counter_clone.fetch_add(1, Ordering::SeqCst);
            Reply::ready()
        });

    let handle = actor.start().await;

    // Send multiple panic messages
    handle.send(PanicMessage).await;
    handle.send(IncrementCounter).await;
    handle.send(PanicMessage).await;
    handle.send(IncrementCounter).await;
    handle.send(PanicMessage).await;
    handle.send(IncrementCounter).await;

    runtime::time::sleep(Duration::from_millis(100)).await;

    // All IncrementCounter messages should be processed despite panics
    assert_eq!(
        counter.load(Ordering::SeqCst),
        3,
        "Actor should process all increment messages despite panics"
    );

    handle.stop().await?;
    Ok(())
}
