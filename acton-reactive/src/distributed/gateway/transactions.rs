//! Stop-and-wait assembly and replay for one authenticated client.

use acton_core::{
    link::{Frame, Route},
    routing::{
        wire::{Fragment, Part, DIRECTORY, MAX_SELECTOR},
        Error,
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Verb {
    Resolve,
    Invoke,
    Deliver,
}

/// Only a pre-dispatch rejection authorizes re-resolution. A handler can
/// itself return Stale after doing work, which must remain a terminal error.
pub(super) enum Outcome {
    Receiving,
    Expired,
    Finished(Result<Vec<u8>, Error>),
}

/// A directory answer is at most 3 bytes. Application replies are bounded
/// by the gateway. Keep the previous input until a new operation begins so
/// that retries can only read a result for the exact same command.
pub(super) struct Transaction {
    pub route: Route,
    id: u32,
    pub verb: Verb,
    total: u16,
    pub input: Vec<u8>,
    pub outcome: Outcome,
}

#[derive(Default)]
pub(super) struct Transactions(Option<Transaction>);

pub(super) enum Action<'a> {
    Respond(Part<'a>),
    Execute(&'a mut Transaction),
}

impl Transactions {
    pub fn revoke(&mut self, alias: u8) {
        if let Some(tx) = self.0.as_mut() {
            if matches!(tx.route.alias(), DIRECTORY) || tx.route.alias() == alias {
                tx.outcome = Outcome::Finished(Err(Error::Stale));
                tx.input.clear();
            }
        }
    }

    pub fn accept(&mut self, frame: Frame<'_>, max: usize) -> Result<Action<'_>, Error> {
        let route = frame.route();
        let id = frame.correlation();
        let previous = self
            .0
            .as_ref()
            .map_or((0, 0), |tx| (tx.route.session(), tx.id));
        let now = (route.session(), id);
        if now < previous {
            return Err(Error::Stale);
        }
        let (verb, fragment) = match Part::decode(frame.payload())? {
            Part::Resolve(f) if route.alias() == DIRECTORY && route.generation() == 1 => {
                (Verb::Resolve, f)
            }
            Part::Invoke(f) if route.alias() < DIRECTORY - 1 => (Verb::Invoke, f),
            Part::Deliver(f) if route.alias() < DIRECTORY - 1 => (Verb::Deliver, f),
            Part::Fetch(offset) => return self.fetch(frame, offset).map(Action::Respond),
            _ => return Err(Error::Invalid),
        };
        if now > previous {
            if now.0 > previous.0 && verb != Verb::Resolve {
                return Err(Error::Stale);
            }
            if fragment.offset() != 0 {
                return Err(Error::OutOfOrder);
            }
            let limit = if verb == Verb::Resolve {
                MAX_SELECTOR
            } else {
                max
            };
            if usize::from(fragment.total()) > limit {
                return Err(Error::TooLarge);
            }
            self.0 = Some(Transaction {
                route,
                id,
                verb,
                total: fragment.total(),
                input: Vec::with_capacity(usize::from(fragment.total())),
                outcome: Outcome::Receiving,
            });
        }
        let tx = self.0.as_mut().ok_or(Error::Stale)?;
        if tx.route != route || tx.verb != verb || tx.total != fragment.total() {
            return Err(Error::Conflict);
        }
        tx.append(fragment)
    }

    fn fetch(&self, frame: Frame<'_>, offset: u16) -> Result<Part<'_>, Error> {
        let tx = self.0.as_ref().ok_or(Error::Stale)?;
        if tx.route != frame.route() || tx.id != frame.correlation() {
            return Err(Error::Stale);
        }
        tx.output(offset)
    }
}

impl Transaction {
    fn append(&mut self, fragment: Fragment<'_>) -> Result<Action<'_>, Error> {
        let start = usize::from(fragment.offset());
        let end = usize::from(fragment.end());
        if start > self.input.len() {
            return Err(Error::OutOfOrder);
        }
        if start < self.input.len() || !matches!(self.outcome, Outcome::Receiving) {
            if self.input.get(start..end) != Some(fragment.bytes()) {
                return Err(Error::Conflict);
            }
        } else {
            self.input.extend_from_slice(fragment.bytes());
        }
        if !fragment.is_last() {
            return Ok(Action::Respond(Part::Continue(fragment.end())));
        }
        if !matches!(self.outcome, Outcome::Receiving) {
            return self.output(0).map(Action::Respond);
        }
        // Set the terminal outcome before entering application code. A
        // cancelled or unwound handler must never be entered a second time.
        self.outcome = Outcome::Finished(Err(Error::Uncertain));
        Ok(Action::Execute(self))
    }

    pub fn output(&self, offset: u16) -> Result<Part<'_>, Error> {
        match &self.outcome {
            Outcome::Expired if offset == 0 => Ok(Part::Expired),
            Outcome::Receiving | Outcome::Expired => Err(Error::OutOfOrder),
            Outcome::Finished(Err(error)) => Err(*error),
            Outcome::Finished(Ok(bytes)) => Fragment::at(bytes, offset).map(Part::Output),
        }
    }
}
