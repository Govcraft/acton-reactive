use heapless::Vec;

use super::{
    image::{required, Image, Reader, Store, Writer},
    Error, Flash, Scope,
};

/// The next request and, when available, its saved reply.
///
/// Use the same sequence number and command on every retry. An absent
/// reply means that the outcome is unknown. The request might already have
/// run. A saved reply can be delivered to its local consumer while offline.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Pending<'a> {
    /// Nonzero delivery counter in this [`Scope`].
    pub sequence: u64,
    /// Original request bytes, independent of the current transport.
    pub command: &'a [u8],
    /// Committed response bytes. An empty reply differs from no reply.
    pub reply: Option<&'a [u8]>,
}

/// Committed progress of one [`Outbox`].
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct OutboxStatus {
    /// Sequences up to and including this one have been consumed locally.
    pub acknowledged: u64,
    /// Number of commands awaiting acknowledgement, including a saved reply.
    pub pending: usize,
    /// The first command has a locally stored reply.
    pub ready: bool,
}

/// A persistent FIFO for one authenticated caller and one logical destination.
///
/// `N` bounds the outstanding requests. `MAX` bounds each command and reply
/// in bytes. The bank size includes space for a full reply even when all
/// entries are occupied. Only the first command may be in flight. A fresh
/// queue starts at one. Acknowledging a reply never resets the counter.
///
/// Use [`Self::front`] to retry a command with the same sequence across
/// reconnects. Persist the reply with [`Self::record_reply`] before exposing
/// it to the consumer. Acknowledge only after the consumer has made its
/// result durable. Both the destination and the consumer must tolerate
/// duplicate delivery under the same scope and sequence. For an external
/// effect without deduplication, reconcile an uncertain attempt before retrying.
///
/// ```
/// use acton_core::storage::{Outbox, RamFlash, Scope};
///
/// let scope = Scope::new(*b"device01.read.v1");
/// let mut queue = Outbox::<_, 3, 32>::create(RamFlash::<256>::new(), scope).unwrap();
/// let sequence = queue.enqueue(b"read").unwrap();
/// let request = queue.front().unwrap().unwrap();
/// assert_eq!(request.command, b"read");
/// queue.record_reply(sequence, b"42").unwrap();
/// // A reset after recording but before consuming the answer.
/// let mut queue = Outbox::<_, 3, 32>::resume(queue.into_flash(), scope).unwrap();
/// let recovered = queue.front().unwrap().unwrap();
/// assert_eq!(recovered.reply, Some(b"42".as_slice()));
/// queue.acknowledge(recovered.sequence).unwrap();
/// assert_eq!(queue.front().unwrap(), None);
/// ```
pub struct Outbox<F, const N: usize, const MAX: usize>(Store<F, Queue<N, MAX>>);

impl<F: Flash, const N: usize, const MAX: usize> Outbox<F, N, MAX> {
    /// Minimum bytes per bank, or `None` for zero depth or unencodable bounds.
    pub fn required_bank_size() -> Option<usize> {
        required::<Queue<N, MAX>>()
    }

    /// Initialize a queue on a fresh pair of erased banks.
    pub fn create(flash: F, scope: Scope) -> Result<Self, Error<F::Error>> {
        let queue = Queue {
            through: 0,
            commands: Vec::new(),
            reply: None,
        };
        Store::create(flash, scope, queue).map(Self)
    }

    /// Resume a previously initialized queue and complete interrupted retirement.
    pub fn resume(flash: F, scope: Scope) -> Result<Self, Error<F::Error>> {
        Store::resume(flash, scope).map(Self)
    }

    /// Provisioned identity of this delivery stream.
    pub const fn scope(&self) -> Scope {
        self.0.scope()
    }

    /// Number and state of the retained requests.
    pub fn status(&self) -> Result<OutboxStatus, Error<F::Error>> {
        let queue = self.0.get()?;
        Ok(OutboxStatus {
            acknowledged: queue.through,
            pending: queue.commands.len(),
            ready: queue.reply.is_some(),
        })
    }

    /// Persist one command and return its sequence. After a storage
    /// failure, resume and inspect progress before attempting another enqueue.
    pub fn enqueue(&mut self, command: &[u8]) -> Result<u64, Error<F::Error>> {
        let seq = self
            .0
            .get()?
            .last()?
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        self.enqueue_at(seq, command)?;
        Ok(seq)
    }

    /// Persist the next contiguous sequence, or confirm an identical queued
    /// request. Use this to retry an enqueue whose commit was uncertain.
    /// Already acknowledged sequences are rejected.
    pub fn enqueue_at(&mut self, sequence: u64, command: &[u8]) -> Result<(), Error<F::Error>> {
        let queue = self.0.get()?;
        let distance = sequence.checked_sub(queue.through).ok_or(Error::Sequence)?;
        let index = distance.checked_sub(1).ok_or(Error::Sequence)?;
        let position = usize::try_from(index).map_err(|_| Error::Sequence)?;
        if let Some(previous) = queue.commands.get(position) {
            return same(previous, command);
        }
        if position != queue.commands.len() {
            return Err(Error::Sequence);
        }
        if queue.commands.is_full() {
            return Err(Error::Full);
        }
        // Leave enough generations for every pending reply and acknowledgement.
        let reserve = distance
            .checked_mul(2)
            .and_then(|n| n.checked_add(u64::from(queue.reply.is_none())))
            .ok_or(Error::Exhausted)?;
        if self.0.remaining_writes()? < reserve {
            return Err(Error::Exhausted);
        }
        let bytes = Vec::from_slice(command).map_err(|_| Error::TooLarge)?;
        self.0
            .change(|queue| queue.commands.push(bytes))?
            .map_err(|_| Error::Full)
    }

    /// Borrow the oldest retained command and its reply, if any.
    pub fn front(&self) -> Result<Option<Pending<'_>>, Error<F::Error>> {
        let queue = self.0.get()?;
        Ok(queue.commands.first().map(|command| Pending {
            sequence: queue.through + 1,
            command,
            reply: queue.reply.as_deref(),
        }))
    }

    /// Store the reply for the first command. Repeating the same reply
    /// succeeds without another write. A different reply is a conflict.
    pub fn record_reply(&mut self, sequence: u64, reply: &[u8]) -> Result<(), Error<F::Error>> {
        let queue = self.0.get()?;
        queue.check_front(sequence)?;
        if let Some(previous) = &queue.reply {
            return same(previous, reply);
        }
        let bytes = Vec::from_slice(reply).map_err(|_| Error::TooLarge)?;
        self.0.change(|queue| queue.reply = Some(bytes))
    }

    /// Remove the command and its reply after the caller consumed the result.
    /// Repeating the most recent acknowledgement is safe.
    pub fn acknowledge(&mut self, sequence: u64) -> Result<(), Error<F::Error>> {
        let queue = self.0.get()?;
        if sequence != 0 && sequence == queue.through {
            return Ok(());
        }
        queue.check_front(sequence)?;
        if queue.reply.is_none() {
            return Err(Error::NoReply);
        }
        self.0.change(|queue| {
            queue.commands.remove(0);
            queue.reply = None;
            queue.through = sequence;
        })
    }

    /// Return the driver, including after a failed write.
    pub fn into_flash(self) -> F {
        self.0.into_flash()
    }
}

fn same<E>(previous: &[u8], retry: &[u8]) -> Result<(), Error<E>> {
    if previous == retry {
        Ok(())
    } else {
        Err(Error::Conflict)
    }
}

// Contiguity makes every sequence recoverable from the last acknowledgement
// and its position, without storing an additional counter for each request.
struct Queue<const N: usize, const MAX: usize> {
    through: u64,
    commands: Vec<Vec<u8, MAX>, N>,
    reply: Option<Vec<u8, MAX>>,
}

impl<const N: usize, const MAX: usize> Queue<N, MAX> {
    fn last<E>(&self) -> Result<u64, Error<E>> {
        let count = u64::try_from(self.commands.len()).map_err(|_| Error::Exhausted)?;
        self.through.checked_add(count).ok_or(Error::Exhausted)
    }

    fn check_front<E>(&self, sequence: u64) -> Result<(), Error<E>> {
        if self.commands.is_empty() || self.through.checked_add(1) != Some(sequence) {
            return Err(Error::Sequence);
        }
        Ok(())
    }
}

impl<const N: usize, const MAX: usize> Image for Queue<N, MAX> {
    const FORMAT: [u8; 8] = *b"ACTNBOX1";

    fn max_bytes() -> Option<usize> {
        if N == 0 {
            return None;
        }
        // Last acknowledged sequence, count, reply length and up to MAX
        // reply bytes, followed by N length-prefixed commands.
        let commands = MAX.checked_add(4)?.checked_mul(N)?;
        commands.checked_add(MAX)?.checked_add(16)
    }

    fn encode<F: Flash>(&self, output: &mut Writer<'_, F>) -> Result<(), Error<F::Error>> {
        output.put(&self.through.to_le_bytes())?;
        output.put(&length(self.commands.len())?)?;
        if let Some(reply) = &self.reply {
            output.put(&length(reply.len())?)?;
            output.put(reply)?;
        } else {
            output.put(&u32::MAX.to_le_bytes())?;
        }
        for command in &self.commands {
            output.put(&length(command.len())?)?;
            output.put(command)?;
        }
        Ok(())
    }

    fn decode<F: Flash>(input: &mut Reader<'_, F>) -> Result<Self, Error<F::Error>> {
        let mut bytes = [0; 8];
        input.take(&mut bytes)?;
        let through = u64::from_le_bytes(bytes);
        let count = read_length(input)?;
        let size = read_length(input)?;
        if through.checked_add(u64::from(count)).is_none()
            || (count == 0 && size != u32::MAX)
            || usize::try_from(count).map_err(|_| Error::Corrupt)? > N
        {
            return Err(Error::Corrupt);
        }
        let reply = if size == u32::MAX {
            None
        } else {
            Some(read_value(input, size)?)
        };
        let mut commands = Vec::new();
        for _ in 0..count {
            let size = read_length(input)?;
            commands
                .push(read_value(input, size)?)
                .map_err(|_| Error::Corrupt)?;
        }
        Ok(Self {
            through,
            commands,
            reply,
        })
    }
}

fn length<E>(value: usize) -> Result<[u8; 4], Error<E>> {
    Ok(u32::try_from(value)
        .map_err(|_| Error::Capacity)?
        .to_le_bytes())
}

fn read_length<F: Flash>(input: &mut Reader<'_, F>) -> Result<u32, Error<F::Error>> {
    let mut size = [0; 4];
    input.take(&mut size)?;
    Ok(u32::from_le_bytes(size))
}

fn read_value<const MAX: usize, F: Flash>(
    input: &mut Reader<'_, F>,
    size: u32,
) -> Result<Vec<u8, MAX>, Error<F::Error>> {
    let mut data = Vec::new();
    let len = usize::try_from(size).map_err(|_| Error::Corrupt)?;
    data.resize_default(len).map_err(|_| Error::Corrupt)?;
    input.take(&mut data)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::{Error, Outbox, Queue, Scope, Vec};
    use crate::storage::{image::save, RamFlash};

    type TestOutbox = Outbox<RamFlash<160>, 2, 24>;
    const SCOPE: Scope = Scope::new([19; 16]);

    fn seeded(through: u64, generation: u64) -> TestOutbox {
        let queue = Queue::<2, 24> {
            through,
            commands: Vec::new(),
            reply: None,
        };
        let mut flash = RamFlash::new();
        save(&mut flash, SCOPE, generation, &queue).unwrap();
        TestOutbox::resume(flash, SCOPE).unwrap()
    }

    #[test]
    fn sequence_never_wraps_or_becomes_reusable() {
        let mut queue = seeded(u64::MAX - 1, 1);
        assert_eq!(queue.enqueue(b"last"), Ok(u64::MAX));
        assert_eq!(queue.enqueue(b"overflow"), Err(Error::Exhausted));
        let mut queue = TestOutbox::resume(queue.into_flash(), SCOPE).unwrap();
        assert_eq!(queue.front().unwrap().unwrap().sequence, u64::MAX);
        queue.record_reply(u64::MAX, b"saved").unwrap();
        queue.acknowledge(u64::MAX).unwrap();
        let mut queue = TestOutbox::resume(queue.into_flash(), SCOPE).unwrap();
        assert_eq!(queue.front(), Ok(None));
        assert_eq!(queue.status().unwrap().acknowledged, u64::MAX);
        assert_eq!(queue.enqueue(b"overflow"), Err(Error::Exhausted));
    }

    #[test]
    fn enqueue_reserves_writes_for_every_reply_and_acknowledgement() {
        let mut queue = seeded(0, u64::MAX - 3);
        assert_eq!(queue.enqueue(b"one"), Ok(1));
        assert_eq!(queue.enqueue(b"two"), Err(Error::Exhausted));
        queue.record_reply(1, b"done").unwrap();
        queue.acknowledge(1).unwrap();
        let mut queue = TestOutbox::resume(queue.into_flash(), SCOPE).unwrap();
        assert_eq!(queue.enqueue(b"two"), Err(Error::Exhausted));
        assert_eq!(queue.status().unwrap().acknowledged, 1);

        let mut queue = seeded(0, u64::MAX - 6);
        assert_eq!(queue.enqueue(b"one"), Ok(1));
        queue.record_reply(1, b"done").unwrap();
        assert_eq!(queue.enqueue(b"two"), Ok(2));
        queue.acknowledge(1).unwrap();
        queue.record_reply(2, b"done").unwrap();
        queue.acknowledge(2).unwrap();
        let queue = TestOutbox::resume(queue.into_flash(), SCOPE).unwrap();
        assert_eq!(queue.status().unwrap().acknowledged, 2);
    }
}
