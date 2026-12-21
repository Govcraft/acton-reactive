use core::{fmt, marker::PhantomData};

use super::{
    client::Transfer,
    wire::{self, RECEIPT_HEADER},
    Client, Error, Exchange, Payload, Rpc,
};
use crate::storage::{self, Flash, Outbox, OutboxStatus, Scope};

/// A failed request keeps its identity. After a flash error, resume the
/// partition before deciding whether to enqueue, deliver or consume again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError<E> {
    /// The command, grant, or transport failed.
    Routing(Error),
    /// The outbox cannot complete an operation.
    Storage(storage::Error<E>),
}

impl<E> From<Error> for QueueError<E> {
    fn from(e: Error) -> Self {
        Self::Routing(e)
    }
}

impl<E> From<storage::Error<E>> for QueueError<E> {
    fn from(e: storage::Error<E>) -> Self {
        Self::Storage(e)
    }
}

impl<E: fmt::Display> fmt::Display for QueueError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Routing(e) => e.fmt(f),
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for QueueError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Routing(e) => Some(e),
            Self::Storage(e) => Some(e),
        }
    }
}

/// A reply persisted on the device. Consume idempotently by scope and
/// sequence, then call [`DurableRef::acknowledge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt<T> {
    /// The provisioned caller, operation and destination.
    pub scope: Scope,
    /// The sequence assigned at enqueue.
    pub sequence: u64,
    /// The committed answer.
    pub reply: T,
}

/// A persistent queue for one logical actor and one operation.
///
/// `N` is the number of outstanding requests. `CAP` bounds a stored command
/// (3 length bytes, operation name, address and encoded input) or a reply.
/// It must also accommodate the encoded input plus the 24-byte wire header.
/// The client's `MAX` must fit that header and input, and the full reply.
/// Provision a unique stable [`Scope`] for this command stream. Give its
/// storage and sequence space to exactly one writer.
///
/// Store intent with [`enqueue`](Self::enqueue) even while disconnected.
/// On boot [`resume`](Self::resume) and [`deliver`](Self::deliver) the head.
/// Repeat delivery after uncertainty only through a gateway that commits
/// both state and reply under the same identity. Ordinary handlers cannot
/// accept a queued command. This does not deduplicate external side effects.
pub struct DurableRef<'a, R: Rpc, F, const N: usize, const CAP: usize> {
    uri: &'a str,
    queue: Outbox<F, N, CAP>,
    message: PhantomData<fn(R)>,
}

impl<'a, R: Rpc, F: Flash, const N: usize, const CAP: usize> DurableRef<'a, R, F, N, CAP> {
    /// Initialize an erased partition, beginning with sequence one.
    pub fn create(flash: F, scope: Scope, uri: &'a str) -> Result<Self, QueueError<F::Error>> {
        Self::validate(uri)?;
        Ok(Self {
            uri,
            queue: Outbox::create(flash, scope)?,
            message: PhantomData,
        })
    }

    /// Recover the original partition. Pending commands retain the exact
    /// destination and operation name across reconfiguration.
    pub fn resume(flash: F, scope: Scope, uri: &'a str) -> Result<Self, QueueError<F::Error>> {
        Self::validate(uri)?;
        let this = Self {
            uri,
            queue: Outbox::resume(flash, scope)?,
            message: PhantomData,
        };
        if let Some(entry) = this.queue.front()? {
            this.command(entry.command)?;
        }
        Ok(this)
    }

    fn validate(uri: &str) -> Result<(), Error> {
        wire::validate(uri, R::NAME)?;
        if CAP < (3 + uri.len() + R::NAME.len()).max(RECEIPT_HEADER) {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    fn encode<'b>(&self, request: &R, buf: &'b mut [u8; CAP]) -> Result<&'b [u8], Error> {
        let size = wire::selector(self.uri, R::NAME, &mut buf[2..])?;
        let header = size + 2;
        buf[..2].copy_from_slice(
            &u16::try_from(size)
                .map_err(|_| Error::TooLarge)?
                .to_le_bytes(),
        );
        let n = request.encode(&mut buf[header..])?;
        if n > CAP - header.max(RECEIPT_HEADER) || n > usize::from(u16::MAX) - RECEIPT_HEADER {
            return Err(Error::TooLarge);
        }
        Ok(&buf[..header + n])
    }

    fn command<'b>(&self, bytes: &'b [u8]) -> Result<&'b [u8], Error> {
        let (size, data) = bytes.split_first_chunk::<2>().ok_or(Error::Invalid)?;
        let (selector, command) = data
            .split_at_checked(usize::from(u16::from_le_bytes(*size)))
            .ok_or(Error::Invalid)?;
        if wire::read_selector(selector)? != (self.uri, R::NAME) {
            return Err(Error::Conflict);
        }
        Ok(command)
    }

    /// Persist a command before any transport I/O.
    pub fn enqueue(&mut self, request: &R) -> Result<u64, QueueError<F::Error>> {
        let mut bytes = [0; CAP];
        let entry = self.encode(request, &mut bytes)?;
        Ok(self.queue.enqueue(entry)?)
    }

    /// Idempotently persist the next sequence, including after a reset
    /// between saving a command and observing the successful write.
    pub fn enqueue_at(&mut self, sequence: u64, request: &R) -> Result<(), QueueError<F::Error>> {
        let mut bytes = [0; CAP];
        let entry = self.encode(request, &mut bytes)?;
        Ok(self.queue.enqueue_at(sequence, entry)?)
    }

    /// Inspect the pending count and acknowledgement watermark.
    pub fn status(&self) -> Result<OutboxStatus, storage::Error<F::Error>> {
        self.queue.status()
    }

    /// Read a saved reply without a connection, including after reboot.
    pub fn saved(&self) -> Result<Option<Receipt<R::Response>>, QueueError<F::Error>> {
        let Some(entry) = self.queue.front()? else {
            return Ok(None);
        };
        self.command(entry.command)?;
        let Some(bytes) = entry.reply else {
            return Ok(None);
        };
        Ok(Some(Receipt {
            scope: self.queue.scope(),
            sequence: entry.sequence,
            reply: R::Response::decode(bytes)?,
        }))
    }

    /// Deliver or recover the first command. The saved reply remains at
    /// the head until explicitly acknowledged. An empty queue returns `None`.
    pub async fn deliver<T: Exchange, const MAX: usize>(
        &mut self,
        client: &Client<T, MAX>,
    ) -> Result<Option<Receipt<R::Response>>, QueueError<F::Error>> {
        let Some(entry) = self.queue.front()? else {
            return Ok(None);
        };
        if entry.reply.is_some() {
            return self.saved();
        }
        let command = self.command(entry.command)?;
        let scope = self.queue.scope();
        let sequence = entry.sequence;
        let end = RECEIPT_HEADER + command.len();
        let mut input = [0; CAP];
        input[..16].copy_from_slice(scope.as_bytes());
        input[16..RECEIPT_HEADER].copy_from_slice(&sequence.to_le_bytes());
        input
            .get_mut(RECEIPT_HEADER..end)
            .ok_or(Error::TooLarge)?
            .copy_from_slice(command);
        let mut output = [0; CAP];
        let n = client
            .invoke(
                self.uri,
                R::NAME,
                &mut None,
                Transfer::Deliver,
                &input[..end],
                &mut output[..CAP.min(MAX)],
            )
            .await?;
        let reply = R::Response::decode(&output[..n])?;
        self.queue.record_reply(sequence, &output[..n])?;
        Ok(Some(Receipt {
            scope,
            sequence,
            reply,
        }))
    }

    /// Retire a saved reply after committing its local consumption.
    pub fn acknowledge(&mut self, sequence: u64) -> Result<(), storage::Error<F::Error>> {
        self.queue.acknowledge(sequence)
    }

    /// Recover the flash driver without erasing the queue.
    pub fn into_flash(self) -> F {
        self.queue.into_flash()
    }
}
