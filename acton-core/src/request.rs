use core::{fmt, mem};

use maitake_sync::{blocking::Mutex, WaitQueue};

use crate::shared::{Generation, Shared};
use crate::{ActorHandle, AskError};

/// A command that expects one specific response type.
pub trait Request {
    /// Value returned to the caller.
    type Response;
}

/// A request paired with the only right to answer it.
///
/// Include this type in a message enum and implement [`From`] for that
/// variant. The request itself can be cloneable. The responder is move-only.
pub struct Call<'a, R: Request> {
    /// The original request.
    pub request: R,
    /// Send a response or drop this value to signal [`AskError::NoReply`].
    pub responder: Responder<'a, R::Response>,
}

impl<R: Request + fmt::Debug> fmt::Debug for Call<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call")
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

enum Status<T> {
    Free,
    Waiting,
    Answered(Result<T, AskError>),
}

struct State<T> {
    generation: Generation,
    status: Status<T>,
}

/// Storage for one in-flight request. Use one slot per concurrent caller.
///
/// A cancelled request releases its slot immediately. A late answer or
/// dropped responder from an earlier request cannot affect the next caller.
pub struct ReplySlot<T> {
    state: Mutex<State<T>>,
    answered: WaitQueue,
}

impl<T> ReplySlot<T> {
    /// Creates idle reply storage, suitable for a `static`.
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                generation: Generation::INITIAL,
                status: Status::Free,
            }),
            answered: WaitQueue::new(),
        }
    }

    fn reserve(&self) -> Result<Generation, AskError> {
        self.state.with_lock(|state| {
            if !matches!(state.status, Status::Free) {
                return Err(AskError::Busy);
            }
            let next = state.generation.next().ok_or(AskError::Exhausted)?;
            state.generation = next;
            state.status = Status::Waiting;
            Ok(next)
        })
    }

    fn finish(&self, generation: Generation, answer: Result<T, AskError>) -> Result<(), T> {
        let result = self.state.with_lock(|state| {
            if state.generation == generation && matches!(state.status, Status::Waiting) {
                state.status = Status::Answered(answer);
                Ok(())
            } else {
                Err(answer)
            }
        });
        match result {
            Ok(()) => {
                self.answered.wake_all();
                Ok(())
            }
            Err(Ok(value)) => Err(value),
            Err(Err(_)) => Ok(()),
        }
    }
}

impl<T> Default for ReplySlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// A consuming reply endpoint. Dropping it without answering wakes the caller.
pub struct Responder<'a, T> {
    slot: Shared<'a, ReplySlot<T>>,
    generation: Generation,
    answered: bool,
}

impl<T> Responder<'_, T> {
    /// Delivers the reply once, returning it if the caller already cancelled.
    pub fn reply(mut self, value: T) -> Result<(), T> {
        self.answered = true;
        self.slot.finish(self.generation, Ok(value))
    }
}

impl<T> Drop for Responder<'_, T> {
    fn drop(&mut self) {
        if !self.answered {
            let _ = self.slot.finish(self.generation, Err(AskError::NoReply));
        }
    }
}

struct Caller<'a, T> {
    slot: Shared<'a, ReplySlot<T>>,
    generation: Generation,
}

impl<T> Caller<'_, T> {
    async fn receive(&self) -> Result<T, AskError> {
        self.slot
            .answered
            .wait_for_value(|| {
                self.slot.state.with_lock(|state| {
                    if let Status::Answered(result) =
                        mem::replace(&mut state.status, Status::Waiting)
                    {
                        Some(result)
                    } else {
                        None
                    }
                })
            })
            .await
            .map_err(|_| AskError::NoReply)?
    }
}

impl<T> Drop for Caller<'_, T> {
    fn drop(&mut self) {
        // Drop an unconsumed response outside the lock. It may own another handle.
        let previous = self.slot.state.with_lock(|state| {
            if state.generation == self.generation {
                mem::replace(&mut state.status, Status::Free)
            } else {
                Status::Free
            }
        });
        drop(previous);
    }
}

impl<M, const N: usize> ActorHandle<'_, M, N> {
    /// Sends a request with caller-provided reply storage and awaits its answer.
    ///
    /// To set a deadline, wrap this entire future in the host's timeout. Dropping
    /// it after admission cancels interest in the answer. It cannot undo work
    /// the actor already received.
    pub async fn ask_in<'a, R: Request>(
        &self,
        request: R,
        slot: &'a ReplySlot<R::Response>,
    ) -> Result<R::Response, AskError>
    where
        M: From<Call<'a, R>>,
    {
        self.call(request, Shared::Borrowed(slot)).await
    }

    /// Sends a request using a fresh, shared reply slot for this call.
    #[cfg(feature = "alloc")]
    pub async fn ask<R: Request>(&self, request: R) -> Result<R::Response, AskError>
    where
        R::Response: 'static,
        M: From<Call<'static, R>>,
    {
        self.call(request, Shared::owned(ReplySlot::new())).await
    }

    async fn call<'a, R: Request>(
        &self,
        request: R,
        slot: Shared<'a, ReplySlot<R::Response>>,
    ) -> Result<R::Response, AskError>
    where
        M: From<Call<'a, R>>,
    {
        let generation = slot.reserve()?;
        let caller = Caller {
            slot: slot.clone(),
            generation,
        };
        let responder = Responder {
            slot,
            generation,
            answered: false,
        };
        self.send(Call { request, responder }.into())
            .await
            .map_err(|_| AskError::Closed)?;
        caller.receive().await
    }
}
