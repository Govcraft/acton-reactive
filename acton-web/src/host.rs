//! Schedules turns of the process-wide runtime on the JavaScript event loop.

use crate::plan::{self, Next};
use acton_executor::runtime::{self, task::JoinHandle, time::Instant};
use core::cell::{Cell, RefCell};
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

    // Only Node has this one.
    #[wasm_bindgen(js_name = setImmediate)]
    fn set_immediate(callback: &Closure<dyn FnMut()>);

    // What a host without one of these two has in its place is `None`.
    type Global;
    #[wasm_bindgen(thread_local_v2, js_name = setImmediate)]
    static IMMEDIATE: Option<Global>;
    #[wasm_bindgen(thread_local_v2, js_name = MessageChannel)]
    static CHANNEL: Option<Global>;

    type MessageChannel;
    #[wasm_bindgen(constructor)]
    fn new() -> MessageChannel;
    #[wasm_bindgen(method, getter)]
    fn port1(this: &MessageChannel) -> MessagePort;
    #[wasm_bindgen(method, getter)]
    fn port2(this: &MessageChannel) -> MessagePort;

    type MessagePort;
    #[wasm_bindgen(method, setter)]
    fn set_onmessage(this: &MessagePort, callback: &Closure<dyn FnMut()>);
    #[wasm_bindgen(method, js_name = postMessage)]
    fn post_message(this: &MessagePort, message: &JsValue);
}

/// How the host gives the thread away and gets it back at once.
///
/// Browsers hold back a `setTimeout` made by another one for 4 ms or more,
/// however short it is. That would leave a busy page a third of its time
/// unused, so a timeout is only the last resort.
enum Relay {
    /// Node runs this after the timers and the input that are due.
    Immediate,
    /// A message to oneself is a task like any other to a browser. The
    /// receiving end is kept, because without it no message arrives.
    Channel {
        send: MessagePort,
        _receive: MessagePort,
    },
    Timeout,
}

impl Relay {
    fn new(resume: &Closure<dyn FnMut()>) -> Self {
        // An open channel would keep a Node process alive that is done.
        if IMMEDIATE.with(Option::is_some) {
            return Self::Immediate;
        }
        if CHANNEL.with(Option::is_none) {
            return Self::Timeout;
        }
        let channel = MessageChannel::new();
        let receive = channel.port1();
        receive.set_onmessage(resume);
        Self::Channel {
            send: channel.port2(),
            _receive: receive,
        }
    }

    fn pass(&self, resume: &Closure<dyn FnMut()>) {
        match self {
            Self::Immediate => set_immediate(resume),
            Self::Channel { send, .. } => send.post_message(&JsValue::NULL),
            Self::Timeout => drop(set_timeout(resume, 0)),
        }
    }
}

struct Host {
    pump: Closure<dyn FnMut()>,
    timer: RefCell<Option<JsValue>>,
    resume: Closure<dyn FnMut()>,
    relay: Relay,
    // The thread was given away and is not back yet.
    passed: Cell<bool>,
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

    /// Lets the host do its own work before the next turn. A wake may take
    /// that turn first, so the thread is never passed on twice at a time.
    /// Every one of those would come back and pass it on again.
    fn pass(&self) {
        if !self.passed.replace(true) {
            self.relay.pass(&self.resume);
        }
    }
}

thread_local! {
    // JavaScript values belong to the thread that created them.
    static HOST: Host = {
        let resume = Closure::new(resume);
        Host {
            pump: Closure::new(pump),
            timer: RefCell::new(None),
            relay: Relay::new(&resume),
            resume,
            passed: Cell::new(false),
        }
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

/// The host has done its own work and the thread is back.
fn resume() {
    HOST.with(|host| host.passed.set(false));
    pump();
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
                // What comes back is a task of its own. Rendering, input
                // and other callbacks get to run before it.
                Next::Yield => break host.pass(),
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
/// call ever waits, and turns that go on for long are split up, so the page
/// stays responsive.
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
