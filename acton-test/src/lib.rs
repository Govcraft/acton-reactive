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

//! An isolated Acton runtime for each asynchronous test.

pub use acton_executor::runtime;

pub mod prelude {
    pub use crate::runtime;
    pub use acton_test_macro::acton_test;
    pub use parking_lot;
    pub use tracing;
}

#[doc(hidden)]
pub mod support {
    use super::runtime::{Builder, ContextGuard, ThreadContext};
    use parking_lot::Mutex;
    use std::cell::RefCell;
    use std::future::Future;
    use std::panic;
    use std::sync::{Arc, Once};

    // A process has one panic hook. Install it once and route each panic to
    // the test driving that thread, even when two tests have identical names.
    type Report = Arc<Mutex<Option<String>>>;

    thread_local! {
        static ACTIVE: RefCell<Option<Report>> = const { RefCell::new(None) };
    }

    struct TestContext(Report);
    struct Restore(Option<Report>);

    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.replace(self.0.take());
        }
    }

    impl ThreadContext for TestContext {
        fn enter(&self) -> Box<dyn ContextGuard + '_> {
            Box::new(Restore(ACTIVE.replace(Some(Arc::clone(&self.0)))))
        }
    }

    fn install_hook() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            let previous = panic::take_hook();
            panic::set_hook(Box::new(move |info| {
                let _ = ACTIVE.try_with(|slot| {
                    if let Some(report) = slot.borrow().as_ref() {
                        report.lock().get_or_insert_with(|| info.to_string());
                    }
                });
                previous(info);
            }));
        });
    }

    pub fn run<F: Future>(
        name: &'static str,
        builder: Builder,
        allow_panics: bool,
        test: F,
    ) -> F::Output {
        let report = Report::default();
        let builder = if allow_panics {
            builder
        } else {
            install_hook();
            builder.thread_context(TestContext(Arc::clone(&report)))
        };
        let runtime = builder
            .thread_name(format!("acton-test-{name}"))
            .build()
            .expect("could not start Acton test runtime");
        let _span = tracing::info_span!("acton_test", name).entered();
        let output = runtime.block_on(test);
        // A worker may still be reporting a panic as the root returns.
        drop(runtime);
        let failure = report.lock().take();
        if let Some(message) = failure {
            panic!("Acton test {name} observed a task panic: {message}");
        }
        output
    }
}
