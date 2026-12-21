//! A bounded, crash-recoverable input queue for one ordered caller.

use super::{
    journal::Journal,
    outbox::MAX_REQUEST,
    shared::{bytes, digest, invalid, value},
    store::{acquire, Start},
    DurableActor, DurableClient, DurableRequest,
};
use crate::{distributed::DeliveryError, runtime::task::spawn_blocking};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fmt, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const CAPACITY: usize = 64;

/// A failure before input admission, while persisting a transition, or
/// after an attempted delivery. Reopen the journal after a storage error.
#[derive(Debug)]
pub enum InboxError {
    /// Local queue validation or a remote error. A timeout leaves the outcome uncertain.
    Delivery(DeliveryError),
    /// The local record could not be read or committed.
    Storage(io::Error),
}

impl fmt::Display for InboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Delivery(err) => err.fmt(f),
            Self::Storage(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for InboxError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Delivery(err) => err,
            Self::Storage(err) => err,
        })
    }
}

impl From<DeliveryError> for InboxError {
    fn from(error: DeliveryError) -> Self {
        Self::Delivery(error)
    }
}

impl From<io::Error> for InboxError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

/// Last local checkpoint for an input queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboxStatus {
    /// Through this sequence, callers have consumed and acknowledged replies.
    pub acknowledged: u64,
    /// Entries in the queue, including a reply awaiting acknowledgement.
    pub pending: usize,
    /// A committed reply is available locally even if all replicas are offline.
    pub ready: bool,
}

/// Single-writer queue for a caller and a fixed destination.
///
/// Reserve this pair's entire sequence for the inbox. Enqueue commands in
/// order starting at one, drain with [`next`](Self::next) and acknowledge
/// each consumed reply. On cancellation, retry the same operation and
/// sequence. External side effects at the consumer still need deduplication.
pub struct DurableInbox<A: DurableActor> {
    client: DurableClient<A>,
    writer: Arc<Mutex<Writer>>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    binding: [u8; 32],
    through: u64,
    entries: VecDeque<DurableRequest<Value>>,
    reply: Option<Value>,
}

fn decode<T: DeserializeOwned + Serialize>(data: &Value) -> Result<T, DeliveryError> {
    let decoded: T =
        serde_json::from_value(data.clone()).map_err(|_| DeliveryError::InvalidMessage)?;
    if value(&decoded)? != *data {
        return Err(DeliveryError::InvalidMessage);
    }
    Ok(decoded)
}

impl Image {
    fn validate<A: DurableActor>(&self, binding: [u8; 32]) -> Result<(), DeliveryError> {
        if self.binding != binding || self.entries.len() > CAPACITY {
            return Err(DeliveryError::Denied);
        }
        if let Some(reply) = &self.reply {
            if self.entries.is_empty() {
                return Err(DeliveryError::Protocol);
            }
            decode::<A::Reply>(reply)?;
        }
        let mut previous = self.through;
        for entry in &self.entries {
            if previous.checked_add(1) != Some(entry.sequence)
                || entry.target.is_some()
                || bytes(entry)?.len() > MAX_REQUEST
            {
                return Err(DeliveryError::Protocol);
            }
            decode::<A::Command>(&entry.command)?;
            previous = entry.sequence;
        }
        Ok(())
    }

    fn enqueue(&mut self, request: DurableRequest<Value>) -> Result<(), DeliveryError> {
        if let Some(existing) = self.entries.iter().find(|r| r.sequence == request.sequence) {
            return if *existing == request {
                Ok(())
            } else {
                Err(DeliveryError::Conflict)
            };
        }
        if self
            .entries
            .back()
            .map_or(self.through, |r| r.sequence)
            .checked_add(1)
            != Some(request.sequence)
        {
            return Err(DeliveryError::OutOfOrder);
        }
        if self.entries.len() >= CAPACITY {
            return Err(DeliveryError::Busy);
        }
        self.entries.push_back(request);
        Ok(())
    }

    fn complete(&mut self, sequence: u64, reply: Value) -> Result<(), DeliveryError> {
        if self.entries.front().is_none_or(|r| r.sequence != sequence) {
            return Err(DeliveryError::OutOfOrder);
        }
        if self
            .reply
            .as_ref()
            .is_some_and(|existing| *existing != reply)
        {
            return Err(DeliveryError::Conflict);
        }
        self.reply = Some(reply);
        Ok(())
    }

    fn acknowledge(&mut self, sequence: u64) -> Result<(), DeliveryError> {
        if self.through == sequence && sequence != 0 {
            return Ok(());
        }
        if self.reply.is_none() || self.entries.front().is_none_or(|r| r.sequence != sequence) {
            return Err(DeliveryError::OutOfOrder);
        }
        self.through = sequence;
        self.entries.pop_front();
        self.reply = None;
        Ok(())
    }
}

struct Writer {
    journal: Journal,
    image: Image,
    failed: bool,
}

impl<A: DurableActor> DurableClient<A> {
    /// Create a fresh input queue, even when the group is unreachable.
    /// Supply a new file path in an existing, application-owned directory.
    pub async fn create_inbox(&self, path: impl AsRef<Path>) -> io::Result<DurableInbox<A>> {
        self.open_inbox(path.as_ref().to_owned(), Start::Create)
            .await
    }

    /// Recover queued commands and the current unconsumed result. The caller,
    /// target URI, schema and voting identities must match the original queue.
    pub async fn resume_inbox(&self, path: impl AsRef<Path>) -> io::Result<DurableInbox<A>> {
        self.open_inbox(path.as_ref().to_owned(), Start::Resume)
            .await
    }

    async fn open_inbox(&self, path: PathBuf, start: Start) -> io::Result<DurableInbox<A>> {
        let binding =
            digest(&bytes(&("acton.inbox.v1", self.caller, self.target)).map_err(invalid)?);
        let writer = spawn_blocking(move || -> io::Result<Writer> {
            let (mut journal, previous) = acquire(&path, start)?;
            let image = if let Some(data) = previous {
                let image: Image = serde_json::from_slice(&data).map_err(invalid)?;
                image.validate::<A>(binding).map_err(invalid)?;
                image
            } else {
                let fresh = Image {
                    binding,
                    through: 0,
                    entries: VecDeque::new(),
                    reply: None,
                };
                journal.commit(&bytes(&fresh).map_err(invalid)?)?;
                fresh
            };
            Ok(Writer {
                journal,
                image,
                failed: false,
            })
        })
        .await
        .map_err(io::Error::other)??;
        Ok(DurableInbox {
            client: self.clone(),
            writer: Arc::new(Mutex::new(writer)),
        })
    }
}

impl<A: DurableActor> DurableInbox<A> {
    // Mutate memory and disk on the same blocking worker under the same
    // lock. Cancelling the awaiting future cannot leave them out of sync.
    async fn access<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Writer) -> Result<T, InboxError> + Send + 'static,
    ) -> Result<T, InboxError> {
        let writer = self.writer.clone();
        spawn_blocking(move || {
            let mut current = writer
                .lock()
                .map_err(|_| io::Error::other("inbox writer failed"))?;
            if current.failed {
                return Err(io::Error::other("reopen inbox after storage failure").into());
            }
            let result = operation(&mut current);
            drop(current);
            result
        })
        .await
        .map_err(io::Error::other)?
    }

    async fn change(
        &self,
        operation: impl FnOnce(&mut Image) -> Result<(), DeliveryError> + Send + 'static,
    ) -> Result<(), InboxError> {
        self.access(move |writer| {
            let mut next = writer.image.clone();
            operation(&mut next)?;
            if writer.image != next {
                let data = bytes(&next)?;
                writer.failed = true;
                writer.journal.commit(&data)?;
                writer.image = next;
                writer.failed = false;
            }
            Ok(())
        })
        .await
    }

    /// Inspect the durable queue without contacting a replica.
    pub async fn status(&self) -> Result<InboxStatus, InboxError> {
        self.access(|writer| {
            Ok(InboxStatus {
                acknowledged: writer.image.through,
                pending: writer.image.entries.len(),
                ready: writer.image.reply.is_some(),
            })
        })
        .await
    }

    /// Persist one command locally. Exact retries of queued commands are
    /// idempotent. A full queue of 64 commands reports [`DeliveryError::Busy`].
    pub async fn enqueue(
        &mut self,
        request: &DurableRequest<A::Command>,
    ) -> Result<(), InboxError> {
        let command = value(&request.command)?;
        decode::<A::Command>(&command)?;
        let entry = DurableRequest::new(request.sequence, command).with_input(request.input);
        if bytes(&entry)?.len() > MAX_REQUEST {
            return Err(DeliveryError::TooLarge.into());
        }
        self.change(move |image| image.enqueue(entry)).await
    }

    /// Return the stored reply or submit the head and persist its reply.
    /// An empty inbox returns `None`. The timeout bounds network delivery.
    /// Until acknowledged, the same reply is returned on every call.
    pub async fn next(&mut self, timeout: Duration) -> Result<Option<(u64, A::Reply)>, InboxError> {
        let (entry, cached) = self
            .access(|writer| {
                Ok((
                    writer.image.entries.front().cloned(),
                    writer.image.reply.clone(),
                ))
            })
            .await?;
        let Some(entry) = entry else {
            return Ok(None);
        };
        let sequence = entry.sequence;
        if let Some(reply) = cached {
            return Ok(Some((sequence, decode(&reply)?)));
        }
        let request =
            DurableRequest::new(sequence, decode(&entry.command)?).with_input(entry.input);
        let reply = self.client.ask(request, timeout).await?;
        let stored = value(&reply)?;
        decode::<A::Reply>(&stored)?;
        self.change(move |image| image.complete(sequence, stored))
            .await?;
        Ok(Some((sequence, reply)))
    }

    /// Remove the head after its stored reply has been consumed.
    pub async fn acknowledge(&mut self, sequence: u64) -> Result<(), InboxError> {
        self.change(move |image| image.acknowledge(sequence)).await
    }
}
