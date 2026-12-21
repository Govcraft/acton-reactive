//! Schedules turns of the process-wide runtime on the JavaScript event loop.

use crate::plan::{self, Next};
use acton_executor::runtime::{self, task::JoinHandle, time::Instant};
use core::cell::RefCell;
use core::future::Future;
use core::sync::atomic::{AtomicBool, Ordering};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = queueMicrotask)]
    fn queue_microtask(callback: &Closure<dyn FnMut()>);

    // A browser returns a number and Node returns an object.
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &Closure<dyn FnMut()>, millis: i32) -> JsValue;

    #[wasm_bindgen(js_name = clearTimeout)]
    fn clear_timeout(timer: &JsValue);
}

struct Host {
    pump: Closure<dyn FnMut()>,
    timer: RefCell<Option<JsValue>>,
}

impl Host {
    fn cancel_timer(&self) {
        if let Some(timer) = self.timer.take() {
            clear_timeout(&timer);
        }
    }

    fn pump_after(&self, millis: i32) {
        self.timer.replace(Some(set_timeout(&self.pump, millis)));
    }
}

thread_local! {
    // JavaScript values belong to the thread that created them.
    static HOST: Host = Host {
        pump: Closure::new(pump),
        timer: RefCell::new(None),
    };
}

static STARTED: AtomicBool = AtomicBool::new(false);
// A turn is already on the microtask queue.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// Asks for a turn once the code that is running now returns to JavaScript.
fn request() {
    if !QUEUED.swap(true, Ordering::Relaxed) {
        HOST.with(|host| queue_microtask(&host.pump));
    }
}

/// Takes turns until the runtime is idle or its slice is spent, then
/// arranges the next call.
fn pump() {
    QUEUED.store(false, Ordering::Relaxed);
    HOST.with(|host| {
        host.cancel_timer();
        let started = Instant::now();
        loop {
            match plan::next(runtime::turn(), started.elapsed(), plan::SLICE) {
                Next::Again => {}
                // A timer callback is a task of its own. Rendering, input
                // and other callbacks run before it.
                Next::Yield => break host.pump_after(0),
                Next::Timer(millis) => break host.pump_after(millis),
                Next::Rest => break,
            }
        }
    });
}

/// Connects Acton's process-wide runtime to the JavaScript event loop.
///
/// After this call, tasks made with [`spawn`] or `runtime::spawn` run in
/// turns scheduled with `queueMicrotask` and `setTimeout`. Timers such as
/// `runtime::time::sleep` and `send_after` fire from the same turns. No
/// call ever waits, so the page stays responsive.
///
/// Calling it again does nothing. [`spawn`] calls it for you. Call it
/// yourself before a future run by `wasm_bindgen_futures::spawn_local`
/// awaits an Acton timer or talks to an actor.
///
/// ```no_run
/// use wasm_bindgen::prelude::*;
///
/// #[wasm_bindgen(start)]
/// fn main() {
///     acton_web::start();
/// }
/// ```
pub fn start() {
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    runtime::on_wake(request);
    // Tasks and timers that predate the callback were never announced.
    request();
}

/// Starts a future on the process-wide runtime and makes sure the
/// JavaScript event loop is driving it.
///
/// This is the entry point of a browser application. The future must be
/// `Send`, like every Acton task. It can launch an actor system and await
/// handles, requests and timers. Dropping the returned handle detaches
/// the task.
///
/// Values that hold a `JsValue` are not `Send`. Keep them in a future run
/// by `wasm_bindgen_futures::spawn_local` and exchange messages with the
/// actors through their handles.
///
/// ```no_run
/// use acton_executor::runtime::time::sleep;
/// use std::time::Duration;
/// use wasm_bindgen::prelude::*;
///
/// #[wasm_bindgen(start)]
/// fn main() {
///     drop(acton_web::spawn(async {
///         sleep(Duration::from_millis(250)).await;
///         // Launch actors here.
///     }));
/// }
/// ```
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    start();
    runtime::spawn(future)
}
