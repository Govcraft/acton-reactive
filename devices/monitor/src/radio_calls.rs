//! Exchange one frame at a time with the board's nonblocking UDP pump.
//! A single deadline covers discovery and the actual threshold request.

use acton_core::{
    link::{self, Frame, MAX_FRAME_LEN},
    routing::{Error, Exchange},
};
use core::{
    cell::{Cell, RefCell},
    future::poll_fn,
    task::{Poll, Waker},
};

use crate::{Packet, Transport};

const CHECK_BUDGET_MS: u64 = 250;

enum Stage {
    Queued,
    Sent,
    Received,
}

struct Flight {
    bytes: [u8; MAX_FRAME_LEN],
    len: usize,
    stage: Stage,
    wake: Waker,
}

/// Shared between the scheduler and the board loop. No socket or timer is
/// borrowed while the client waits. Storage is reused for the response.
#[derive(Default)]
pub struct RadioCalls {
    session: Cell<Option<u32>>,
    now: Cell<u64>,
    deadline: Cell<u64>,
    flight: RefCell<Option<Flight>>,
}

impl RadioCalls {
    /// Supply monotonic milliseconds and the active DHCP session each tick.
    pub fn advance(&self, millis: u64, session: Option<u32>) {
        self.now.set(millis);
        let previous = self.session.replace(session);
        if (previous != session || millis >= self.deadline.get())
            && let Some(flight) = self.flight.borrow().as_ref()
        {
            flight.wake.wake_by_ref();
        }
    }

    /// Reserve half of one sampling period for the whole operation. The
    /// caller starts this clock once per reading, never per fragment.
    pub fn begin_check(&self) -> Option<u32> {
        self.deadline
            .set(self.now.get().saturating_add(CHECK_BUDGET_MS));
        self.session.get()
    }

    /// Call only when the UDP socket can send. A lost packet or failed send
    /// falls back to a local evaluation at the end of the check budget.
    pub fn next_packet<'a>(
        &self,
        transport: &mut Transport,
        output: &'a mut Packet,
    ) -> Result<Option<&'a [u8]>, link::Error> {
        let mut state = self.flight.borrow_mut();
        let Some(flight) = state.as_mut() else {
            return Ok(None);
        };
        if !matches!(flight.stage, Stage::Queued) || self.now.get() >= self.deadline.get() {
            return Ok(None);
        }
        let request = Frame::decode(&flight.bytes[..flight.len])?;
        if self.session.get() != Some(request.route().session()) {
            return Ok(None);
        }
        let packet = transport.seal_rpc(request, output)?;
        flight.stage = Stage::Sent;
        Ok(Some(packet))
    }

    /// Deliver only a matching response opened by the authenticated channel.
    pub fn reply(&self, response: Frame<'_>) -> Result<(), link::Error> {
        let mut state = self.flight.borrow_mut();
        let flight = state.as_mut().ok_or(link::Error::Stale)?;
        if !matches!(flight.stage, Stage::Sent)
            || !response.is_response_to(Frame::decode(&flight.bytes[..flight.len])?)
        {
            return Err(link::Error::Stale);
        }
        flight.len = response.encode(&mut flight.bytes)?;
        flight.stage = Stage::Received;
        flight.wake.wake_by_ref();
        Ok(())
    }
}

// Release the packet and task waker on completion, timeout or cancellation.
struct Reservation<'a>(&'a RadioCalls);

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.flight.take();
    }
}

impl Exchange for &RadioCalls {
    async fn exchange(
        &mut self,
        request: Frame<'_>,
        response: &mut [u8; MAX_FRAME_LEN],
    ) -> Result<usize, Error> {
        if self.flight.borrow().is_some() {
            return Err(Error::Busy);
        }
        let _reservation = Reservation(self);
        poll_fn(|cx| {
            if self.session.get() != Some(request.route().session()) {
                return Poll::Ready(Err(Error::Disconnected));
            }
            if self.now.get() >= self.deadline.get() {
                return Poll::Ready(Err(Error::Timeout));
            }
            let mut state = self.flight.borrow_mut();
            if let Some(flight) = state.as_mut() {
                if matches!(flight.stage, Stage::Received) {
                    response[..flight.len].copy_from_slice(&flight.bytes[..flight.len]);
                    return Poll::Ready(Ok(flight.len));
                }
                flight.wake.clone_from(cx.waker());
            } else {
                let mut bytes = [0; MAX_FRAME_LEN];
                let len = request.encode(&mut bytes)?;
                *state = Some(Flight {
                    bytes,
                    len,
                    stage: Stage::Queued,
                    wake: cx.waker().clone(),
                });
            }
            Poll::Pending
        })
        .await
    }
}
