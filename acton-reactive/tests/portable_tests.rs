//! Exercise the opt-in portable API from an ordinary managed actor.
#![cfg(feature = "portable")]

use std::future::{ready, Future};
use std::time::Duration;

use acton_reactive::{portable, prelude::*};

#[acton_message]
struct Add(u32);

#[acton_message]
#[derive(PartialEq, Eq)]
struct Total(u32);

impl Request for Add {
    type Response = Total;
}

impl portable::Request for Add {
    type Response = Total;
}

#[acton_actor]
struct Counter(u32);

impl portable::Actor for Counter {
    type Message = portable::Call<'static, Add>;

    fn handle(&mut self, call: Self::Message) -> impl Future<Output = portable::Control> {
        self.0 += call.request.0;
        call.responder.reply(Total(self.0)).unwrap();
        ready(portable::Control::Continue)
    }
}

#[acton_actor]
struct Gateway;

#[acton_test::prelude::acton_test(flavor = "current_thread")]
async fn managed_actor_can_forward_a_request_to_a_portable_actor() {
    runtime::time::timeout(
        Duration::from_secs(5),
        Box::pin(async {
            let (counter, inbox) = portable::channel::<_, 2>();
            let worker = runtime::spawn(async move { inbox.run(&mut Counter::default()).await });
            let mut app = ActonApp::launch_async().await;
            let mut gateway = app.new_actor::<Gateway>();
            let worker_address = counter.clone();
            gateway.mutate_on::<Add>(move |_, ctx| {
                let request = ctx.message().clone();
                let target = worker_address.clone();
                let reply = ctx.reply_envelope();
                Reply::pending(async move {
                    reply.send(target.ask(request).await.unwrap()).await;
                })
            });
            let handle = gateway.start().await;
            assert_eq!(handle.ask(Add(2)).await.unwrap(), Total(2));
            assert_eq!(handle.ask(Add(5)).await.unwrap(), Total(7));
            handle.stop().await.unwrap();
            counter.stop().await;
            assert_eq!(worker.await.unwrap(), portable::Exit::Drained);
            app.shutdown_all().await.unwrap();
        }),
    )
    .await
    .expect("both actors must respond and shut down");
}
