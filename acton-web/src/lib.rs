#![forbid(unsafe_code, missing_docs)]

//! Runs Acton actors and futures on the JavaScript event loop.
//!
//! A browser page has one thread, and that thread must never wait. This
//! crate lets the page drive Acton's process-wide runtime in short turns
//! scheduled with `queueMicrotask`, `setTimeout` and, while there is more
//! to do, a `MessageChannel`. Tasks, actors and timers then make progress
//! between the page's own callbacks. It works the same in a Web Worker.
//!
//! Build for `wasm32-unknown-unknown` and call `acton_web::spawn` with the
//! application's async entry point. Call `acton_web::start` instead when
//! only futures owned by JavaScript use the runtime. On every other target
//! this crate is empty, because Acton's own threads drive the runtime.
//!
//! # Limits
//!
//! * `block_on` cannot wait in a browser. It panics when its future needs a
//!   timer or a later event. Spawn the future instead.
//! * A panic aborts the whole module. WebAssembly builds do not unwind, so
//!   a panicking handler cannot be caught or supervised.
//! * Tasks and actor state must be `Send`, which excludes `JsValue`.
//! * Sockets do not exist. The `ipc` and `distributed` features of
//!   `acton-reactive` do not build for this target.

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod host;
#[cfg(any(test, all(target_family = "wasm", target_os = "unknown")))]
mod plan;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub use host::{spawn, start};
