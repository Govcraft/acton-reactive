//! Local sends transfer ownership. A broadcast or an erased IPC delivery
//! can already have other owners, so preserve its original allocation.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use inline_dyn::{inline_dyn_try, InlineDyn};

use crate::traits::ActonMessage;

type Message = dyn ActonMessage + Send + Sync;
// Two eight-byte words fit alongside the type metadata without increasing
// the size of a queued envelope on our 64-bit hosts.
type SmallMessage = InlineDyn<Message, 16, 8>;

/// Keep small messages in the queue itself. Larger or over-aligned values
/// follow the same path as messages that arrive with an existing owner.
pub enum Payload {
    Inline(SmallMessage),
    Shared(Arc<Message>),
}

// The mailbox moves values freely. It never projects a pin to a message.
impl Unpin for Payload {}

impl Payload {
    pub(crate) fn local<M: ActonMessage>(value: M) -> Self {
        let attempt: Result<SmallMessage, M> = inline_dyn_try!(value);
        match attempt {
            Ok(inline) => Self::Inline(inline),
            Err(large) => Self::Shared(Arc::new(large)),
        }
    }

    /// A mismatch preserves the original value for reply diagnostics.
    pub(crate) fn into_value<M: ActonMessage + Clone>(self) -> Result<M, Self> {
        match self {
            Self::Inline(value) => value.downcast().map_err(Self::Inline),
            Self::Shared(value) if value.as_ref().as_any().is::<M>() => {
                let erased: Arc<dyn Any + Send + Sync> = value;
                Ok(Arc::unwrap_or_clone(
                    erased.downcast::<M>().expect("type checked"),
                ))
            }
            other @ Self::Shared(_) => Err(other),
        }
    }
}

impl AsRef<Message> for Payload {
    fn as_ref(&self) -> &Message {
        match self {
            Self::Inline(value) => value.get_ref(),
            Self::Shared(value) => value.as_ref(),
        }
    }
}

impl fmt::Debug for Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_ref().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_messages_fit_inline_and_remain_downcastable() {
        let mail = Payload::local(u64::MAX);
        assert!(matches!(mail, Payload::Inline(_)));
        assert_eq!(
            mail.as_ref().as_any().downcast_ref::<u64>(),
            Some(&u64::MAX)
        );
        let mismatch = mail.into_value::<i64>().unwrap_err();
        assert_eq!(mismatch.into_value::<u64>().unwrap(), u64::MAX);
        Payload::local(()).into_value::<()>().unwrap();
        let pair = Payload::local([4_u64, 9]);
        assert!(matches!(pair, Payload::Inline(_)));
        assert_eq!(pair.into_value::<[u64; 2]>().unwrap(), [4, 9]);
        assert!(matches!(Payload::local([0_u8; 17]), Payload::Shared(_)));
    }

    #[test]
    fn moving_or_discarding_an_inline_arc_releases_exactly_one_owner() {
        let actual = Arc::new(9_u32);
        let mail = Payload::local(actual.clone());
        assert!(matches!(mail, Payload::Inline(_)));
        let value = mail.into_value::<Arc<u32>>().unwrap();
        assert!(Arc::ptr_eq(&value, &actual));
        assert_eq!(Arc::strong_count(&actual), 2);
        drop(Payload::local(value));
        assert_eq!(Arc::strong_count(&actual), 1);
    }

    #[test]
    fn a_shared_mismatch_keeps_the_original_allocation_for_the_recipient() {
        let original = Arc::new(vec![5_u8; 48]);
        let mail = Payload::Shared(original.clone());
        let mail = mail.into_value::<u16>().unwrap_err();
        assert_eq!(Arc::strong_count(&original), 2);
        let copy = mail.into_value::<Vec<u8>>().unwrap();
        assert_eq!(copy, *original);
        assert_ne!(copy.as_ptr(), original.as_ptr());
        assert_eq!(Arc::strong_count(&original), 1);
    }

    #[test]
    fn large_and_overaligned_messages_keep_their_original_values() {
        #[derive(Debug, Clone)]
        #[repr(align(64))]
        struct Aligned;
        let mail = Payload::local(Aligned);
        assert!(matches!(mail, Payload::Shared(_)));
        mail.into_value::<Aligned>().unwrap();

        let bytes = vec![42_u8; 4096];
        let original = bytes.as_ptr();
        let mail = Payload::local(bytes);
        assert!(matches!(mail, Payload::Shared(_)));
        let mismatch = mail.into_value::<u64>().unwrap_err();
        let value = mismatch.into_value::<Vec<u8>>().unwrap();
        assert_eq!(original, value.as_ptr());
    }
}
