use crate::id::ReplicaId;

const BITS: usize = 64;
const WORDS: usize = 4;

/// Fixed-size set spanning every possible [`ReplicaId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Roster {
    bits: [u64; WORDS],
}

impl Roster {
    /// Construct an empty set.
    #[must_use]
    pub const fn empty() -> Self {
        Self { bits: [0; WORDS] }
    }

    /// Construct the set of the first consecutive identities starting at zero.
    #[must_use]
    pub fn contiguous(replicas: u8) -> Self {
        Self::from_ids((0..replicas).map(ReplicaId))
    }

    /// Build a sorted set, removing repeated identities.
    #[must_use]
    pub fn from_ids(ids: impl IntoIterator<Item = ReplicaId>) -> Self {
        let mut roster = Self::empty();
        for id in ids {
            roster.insert(id);
        }
        roster
    }

    /// Include the given identity.
    pub fn insert(&mut self, id: ReplicaId) {
        let (word, bit) = Self::locate(id);
        self.bits[word] |= 1u64 << bit;
    }

    /// Test membership by identity.
    #[must_use]
    pub fn contains(&self, id: ReplicaId) -> bool {
        let (word, bit) = Self::locate(id);
        self.bits[word] & (1u64 << bit) != 0
    }

    /// Number of distinct identities.
    #[must_use]
    pub fn len(&self) -> usize {
        let held: u32 = self.bits.iter().map(|word| word.count_ones()).sum();
        usize::try_from(held).unwrap_or(usize::MAX)
    }

    /// Whether the set has no members.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|word| *word == 0)
    }

    /// Return the identity at a zero-based rank.
    #[must_use]
    pub fn nth(&self, index: usize) -> Option<ReplicaId> {
        let mut index = index;
        for (position, word) in self.bits.iter().enumerate() {
            let held = usize::try_from(word.count_ones()).unwrap_or(usize::MAX);
            if index < held {
                let mut remaining = *word;
                for _ in 0..index {
                    remaining &= remaining.wrapping_sub(1);
                }
                let bit = usize::try_from(remaining.trailing_zeros()).unwrap_or(0);
                return u8::try_from(position * BITS + bit).ok().map(ReplicaId);
            }
            index -= held;
        }
        None
    }

    /// Return the rank of a member, if present.
    #[must_use]
    pub fn position(&self, id: ReplicaId) -> Option<usize> {
        if !self.contains(id) {
            return None;
        }
        let (word, bit) = Self::locate(id);

        let below_words: u32 = self.bits[..word].iter().map(|w| w.count_ones()).sum();
        let mask = if bit == 0 {
            0
        } else {
            u64::MAX >> (BITS - bit)
        };
        let below_in_word = (self.bits[word] & mask).count_ones();
        usize::try_from(below_words + below_in_word).ok()
    }

    /// Iterate over identities in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = ReplicaId> {
        let roster = *self;
        (0..roster.len()).filter_map(move |index| roster.nth(index))
    }

    fn locate(id: ReplicaId) -> (usize, usize) {
        let id = usize::from(id.0);
        (id / BITS, id % BITS)
    }
}

impl FromIterator<ReplicaId> for Roster {
    fn from_iter<I: IntoIterator<Item = ReplicaId>>(ids: I) -> Self {
        Self::from_ids(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::{Roster, WORDS};
    use crate::id::ReplicaId;

    fn ids(roster: &Roster) -> Vec<u8> {
        roster.iter().map(|id| id.0).collect()
    }

    #[test]
    fn a_contiguous_roster_holds_exactly_the_ids_below_its_count() {
        let roster = Roster::contiguous(3);
        assert_eq!(roster.len(), 3);
        assert_eq!(ids(&roster), vec![0, 1, 2]);
        assert!(roster.contains(ReplicaId(0)));
        assert!(roster.contains(ReplicaId(2)));
        assert!(!roster.contains(ReplicaId(3)));
    }

    #[test]
    fn the_empty_roster_holds_nobody() {
        let roster = Roster::empty();
        assert!(roster.is_empty());
        assert_eq!(roster.len(), 0);
        assert_eq!(roster.nth(0), None);
        assert_eq!(roster.position(ReplicaId(0)), None);
        assert!(!roster.contains(ReplicaId(0)));
    }

    #[test]
    fn a_roster_is_a_set_so_order_and_repetition_do_not_change_it() {
        let listed = Roster::from_ids([ReplicaId(3), ReplicaId(0), ReplicaId(2), ReplicaId(3)]);
        let sorted = Roster::from_ids([ReplicaId(0), ReplicaId(2), ReplicaId(3)]);
        assert_eq!(
            listed, sorted,
            "the config file's order is not the cluster's"
        );
        assert_eq!(listed.len(), 3, "the repeat did not make a fourth member");
    }

    #[test]
    fn a_gap_in_the_ids_does_not_shift_the_members_above_it() {
        let roster = Roster::from_ids([ReplicaId(0), ReplicaId(2), ReplicaId(3)]);
        assert_eq!(ids(&roster), vec![0, 2, 3]);
        assert_eq!(roster.nth(1), Some(ReplicaId(2)), "rank 1 is r2, not r1");
        assert_eq!(roster.position(ReplicaId(3)), Some(2));
        assert_eq!(
            roster.position(ReplicaId(1)),
            None,
            "the retired id ranks nowhere"
        );
    }

    #[test]
    fn nth_and_position_invert_each_other_across_every_word_boundary() {
        let chosen = [0u8, 1, 63, 64, 65, 127, 128, 191, 192, 254, 255];
        let roster = Roster::from_ids(chosen.iter().copied().map(ReplicaId));
        assert_eq!(roster.len(), chosen.len());
        for (rank, id) in chosen.iter().copied().enumerate() {
            assert_eq!(roster.nth(rank), Some(ReplicaId(id)), "nth({rank})");
            assert_eq!(
                roster.position(ReplicaId(id)),
                Some(rank),
                "position(r{id})"
            );
        }
        assert_eq!(roster.nth(chosen.len()), None, "one past the end");
    }

    #[test]
    fn a_full_roster_holds_every_id_the_type_can_express() {
        let roster = Roster::from_ids((0..=u8::MAX).map(ReplicaId));
        assert_eq!(roster.len(), 256);
        assert_eq!(roster.nth(255), Some(ReplicaId(255)));
        assert_eq!(roster.nth(256), None);
        assert_eq!(usize::from(u8::MAX) / 64, WORDS - 1, "the space is covered");
    }
}
