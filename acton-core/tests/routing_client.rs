//! Polling the client by hand makes timeouts and cancellation deterministic.

use std::{
    future::{pending, ready, Future},
    marker::PhantomData,
    pin::pin,
    sync::Mutex,
    task::{Context, Poll, Waker},
};

use acton_core::{
    link::{Frame, Route, MAX_FRAME_LEN, MAX_PAYLOAD_LEN},
    routing::{
        wire::{Fragment, Part, DIRECTORY},
        ActorRef, Client, DurableRef, Error, Exchange, Payload, QueueError, Rpc,
    },
    storage::{RamFlash, Scope},
    Actor, Call, Control, Mailbox, ReplySlot, Request,
};

const URI: &str = "agent://lab.example/peak_01h455vb4pex5vsknk084sn02q";

struct Increment(u8);

impl Request for Increment {
    type Response = u8;
}
impl Payload for Increment {
    fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        self.0.encode(out)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        u8::decode(bytes).map(Self)
    }
}
impl Rpc for Increment {
    const NAME: &'static str = "inc.v1";
}

struct Local<'a>(PhantomData<&'a ()>);
impl<'a> Actor for Local<'a> {
    type Message = Call<'a, Increment>;
    fn handle(&mut self, call: Self::Message) -> impl Future<Output = Control> {
        call.responder.reply(call.request.0 + 1).unwrap();
        ready(Control::Continue)
    }
}

#[derive(Clone, Copy, Default)]
enum Fault {
    #[default]
    None,
    Stale,
    Expired,
    Wait,
    Timeout,
    WrongReply,
    Excess,
}
#[derive(Default)]
struct Cell<T>(Mutex<T>);

impl<T: Copy + Default> Cell<T> {
    fn get(&self) -> T {
        *self.0.lock().unwrap()
    }
    fn set(&self, value: T) {
        *self.0.lock().unwrap() = value;
    }
    fn take(&self) -> T {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[derive(Default)]
struct Link {
    fault: Cell<Fault>,
    resolves: Cell<u32>,
    calls: Cell<u32>,
}

impl Exchange for &Link {
    async fn exchange(
        &mut self,
        mut request: Frame<'_>,
        response: &mut [u8; MAX_FRAME_LEN],
    ) -> Result<usize, Error> {
        let mut payload = [0; MAX_PAYLOAD_LEN];
        let mut value = [0; 3];
        let part = match Part::decode(request.payload())? {
            Part::Resolve(f) => {
                assert_eq!(request.route().alias(), DIRECTORY);
                self.resolves.set(self.resolves.get() + 1);
                if f.is_last() {
                    Part::Output(Fragment::at(&[1, 1, 0], 0)?)
                } else {
                    Part::Continue(f.end())
                }
            }
            Part::Deliver(f) => {
                assert!(f.is_last());
                let (scope, sequence, input) = acton_core::routing::wire::read_delivery(f.bytes())?;
                assert_eq!(scope, SCOPE);
                self.calls.set(self.calls.get() + 1);
                if matches!(self.fault.take(), Fault::Timeout) {
                    return Err(Error::Timeout);
                }
                value[0] = u8::decode(input)? + u8::try_from(sequence).unwrap();
                Part::Output(Fragment::at(&value[..1], 0)?)
            }
            Part::Invoke(f) => {
                assert_eq!(
                    request.route(),
                    Route::new(request.route().session(), 1, 1)?
                );
                self.calls.set(self.calls.get() + 1);
                match self.fault.take() {
                    Fault::Wait => pending().await,
                    Fault::Timeout => return Err(Error::Timeout),
                    Fault::Stale => Part::Failed(Error::Stale),
                    Fault::Expired => Part::Expired,
                    Fault::Excess => return Ok(response.len() + 1),
                    fault => {
                        if matches!(fault, Fault::WrongReply) {
                            request =
                                Frame::request(request.route(), request.correlation() + 1, &[])?;
                        }
                        value[0] = u8::decode(f.bytes())? + 1;
                        Part::Output(Fragment::at(&value[..1], 0)?)
                    }
                }
            }
            _ => return Err(Error::Invalid),
        };
        Ok(request.reply(part.encode(&mut payload))?.encode(response)?)
    }
}

fn finish<T>(f: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = pin!(f).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("unexpected suspension")
    };
    value
}

#[test]
fn one_call_site_works_before_during_and_after_a_remote_binding() {
    let link = Link::default();
    let client = Client::<_, 8>::new(&link, 1).unwrap();
    let slot = ReplySlot::new();
    let mailbox = Mailbox::<Call<'_, Increment>, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut local = Local(PhantomData);
    let mut run = pin!(inbox.run(&mut local));
    let mut actor = ActorRef::local(&handle, &slot);
    let mut cx = Context::from_waker(Waker::noop());
    for i in 1..=3 {
        if i == 2 {
            actor.bind_remote(&client, URI).unwrap();
        }
        if i == 3 {
            actor.bind_local(&handle, &slot);
        }
        let mut call = pin!(actor.ask(Increment(i)));
        if i != 2 {
            assert!(call.as_mut().poll(&mut cx).is_pending());
            assert!(run.as_mut().poll(&mut cx).is_pending());
        }
        assert_eq!(call.poll(&mut cx), Poll::Ready(Ok(i + 1)));
    }
    assert_eq!(link.calls.get(), 1);
}

#[test]
fn warm_route_re_resolves_only_for_pre_dispatch_expiry_or_new_session() {
    let link = Link::default();
    let client = Client::<_, 8>::new(&link, 7).unwrap();
    let mut actor = ActorRef::<Increment, _, 8>::remote(&client, URI).unwrap();
    assert_eq!(finish(actor.ask(Increment(4))), Ok(5));
    assert_eq!(finish(actor.ask(Increment(6))), Ok(7));
    assert_eq!(link.resolves.get(), 1);
    link.fault.set(Fault::Expired);
    assert_eq!(finish(actor.ask(Increment(2))), Ok(3));
    assert_eq!(link.resolves.get(), 2);
    assert_eq!(link.calls.get(), 4);
    assert_eq!(client.reconnect(7), Err(Error::Stale));
    client.reconnect(8).unwrap();
    assert_eq!(finish(actor.ask(Increment(7))), Ok(8));
    assert_eq!(link.resolves.get(), 3);
    assert_eq!(actor.bind_remote(&client, "bad"), Err(Error::Invalid));
    for (fault, error) in [
        (Fault::Timeout, Error::Timeout),
        (Fault::Stale, Error::Stale),
        (Fault::WrongReply, Error::Stale),
        (Fault::Excess, Error::TooLarge),
    ] {
        let before = link.calls.get();
        link.fault.set(fault);
        assert_eq!(finish(actor.ask(Increment(1))), Err(error));
        assert_eq!(link.calls.get(), before + 1);
    }
    assert_eq!(link.resolves.get(), 3);
}

#[test]
fn cancellation_releases_a_busy_session() {
    let link = Link::default();
    let client = Client::<_, 8>::new(&link, 1).unwrap();
    link.fault.set(Fault::Wait);
    {
        let mut wait = pin!(client.ask(URI, Increment(1)));
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert_eq!(client.reconnect(2), Err(Error::Busy));
        assert_eq!(finish(client.ask(URI, Increment(2))), Err(Error::Busy));
    }
    assert_eq!(finish(client.ask(URI, Increment(3))), Ok(4));
    assert_eq!(link.calls.get(), 2);
}

const SCOPE: Scope = Scope::new([42; 16]);
type Queue = DurableRef<'static, Increment, RamFlash<512>, 2, 128>;

#[test]
fn queued_commands_keep_their_address_and_identity_across_resets() {
    let link = Link::default();
    let client = Client::<_, 64>::new(&link, 1).unwrap();
    let mut queue = Queue::create(RamFlash::new(), SCOPE, URI).unwrap();
    assert_eq!(finish(queue.deliver(&client)).unwrap(), None);
    assert_eq!(queue.enqueue(&Increment(7)).unwrap(), 1);
    queue.enqueue_at(1, &Increment(7)).unwrap();
    queue.enqueue_at(2, &Increment(40)).unwrap();
    link.fault.set(Fault::Timeout);
    assert_eq!(
        finish(queue.deliver(&client)),
        Err(QueueError::Routing(Error::Timeout))
    );
    let flash = queue.into_flash();
    assert!(matches!(
        Queue::resume(
            flash.clone(),
            SCOPE,
            "agent://lab.example/alt_01h455vb4pex5vsknk084sn02q"
        ),
        Err(QueueError::Routing(Error::Conflict))
    ));
    let mut queue = Queue::resume(flash, SCOPE, URI).unwrap();
    client.reconnect(2).unwrap();
    let receipt = finish(queue.deliver(&client)).unwrap().unwrap();
    assert_eq!(
        (receipt.scope, receipt.sequence, receipt.reply),
        (SCOPE, 1, 8)
    );
    let mut queue = Queue::resume(queue.into_flash(), SCOPE, URI).unwrap();
    assert_eq!(queue.saved().unwrap(), Some(receipt));
    assert_eq!(finish(queue.deliver(&client)).unwrap(), Some(receipt));
    assert_eq!(link.calls.get(), 2);
    queue.acknowledge(1).unwrap();
    let receipt = finish(queue.deliver(&client)).unwrap().unwrap();
    assert_eq!((receipt.sequence, receipt.reply), (2, 42));
    queue.acknowledge(2).unwrap();
    assert_eq!(queue.status().unwrap().pending, 0);
}

#[test]
fn malformed_durable_headers_and_short_buffers_do_not_send() {
    for len in 0..=24 {
        assert_eq!(
            acton_core::routing::wire::read_delivery(&[0; 24][..len]),
            Err(Error::Invalid)
        );
    }
    let link = Link::default();
    let client = Client::<_, 24>::new(&link, 1).unwrap();
    let mut queue = Queue::create(RamFlash::new(), SCOPE, URI).unwrap();
    queue.enqueue(&Increment(7)).unwrap();
    assert_eq!(
        finish(queue.deliver(&client)),
        Err(QueueError::Routing(Error::TooLarge))
    );
    assert_eq!(link.calls.get(), 0);
    assert_eq!(link.resolves.get(), 0);
    assert!(matches!(
        DurableRef::<Increment, _, 1, 16>::create(RamFlash::<256>::new(), SCOPE, URI),
        Err(QueueError::Routing(Error::TooLarge))
    ));
}
