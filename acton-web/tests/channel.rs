//! The adapter as a browser sees it: a host without `setImmediate`, in
//! which turns that go on for long pass through a `MessageChannel`.
#![cfg(all(target_family = "wasm", target_os = "unknown"))]

use acton_reactive::runtime::mpsc;
use acton_reactive::runtime::task::{yield_now, JoinError};
use js_sys::Date;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

/// Turns Node into such a host, and counts the timeouts it is asked for.
///
/// To a browser every message is a task of its own. Node hands over up to a
/// thousand in a row before it looks at its timers, so its own channel
/// cannot take a browser's place here.
const BROWSER: &str = "
    const [immediate, timeout] = [setImmediate, setTimeout];
    delete globalThis.setImmediate;
    globalThis.timeouts = 0;
    globalThis.setTimeout = (...asked) => {
        globalThis.timeouts += 1;
        return timeout(...asked);
    };
    globalThis.MessageChannel = class {
        port1 = { onmessage: null };
        port2 = { postMessage: (data) => immediate(() => this.port1.onmessage({ data })) };
    };
";

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &JsValue, millis: i32) -> JsValue;
}

/// Resolves from a JavaScript timer. The Acton clock is not involved.
async fn host_sleep(millis: i32) {
    let (done, mut fired) = mpsc::channel::<()>(1);
    {
        let callback = Closure::once_into_js(move || {
            done.try_send(()).ok();
        });
        set_timeout(&callback, millis);
    }
    fired.recv().await.expect("the host ran its timer");
}

/// Browsers hold back a timeout that another one made for 4 ms or more.
/// Turns that go on for long must not wait for that.
#[wasm_bindgen_test]
async fn busy_turns_share_the_thread_without_waiting_for_a_timeout() {
    js_sys::eval(BROWSER).expect("Node becomes a browser");

    let polls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&polls);
    let spinner = acton_web::spawn(async move {
        loop {
            count.fetch_add(1, Ordering::Relaxed);
            yield_now().await;
        }
    });

    // The host's own timers still fire while the task never parks.
    let began = Date::now();
    for _ in 0..10 {
        host_sleep(1).await;
    }
    let took = Date::now() - began;
    assert!(took < 2_000.0, "ten timers of 1 ms took {took} ms");
    let spins = polls.load(Ordering::Relaxed);
    assert!(spins > 1_000, "{spins} polls in {took} ms");
    // Each of those ten asked for one, and the turns between them for none.
    let timeouts = js_sys::eval("timeouts").expect("they are counted");
    assert_eq!(timeouts.as_f64(), Some(10.0));

    spinner.abort();
    assert_eq!(spinner.await, Err(JoinError::Cancelled));
    let stopped = polls.load(Ordering::Relaxed);
    host_sleep(30).await;
    assert_eq!(polls.load(Ordering::Relaxed), stopped);
}
