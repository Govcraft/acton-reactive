//! Which stars of a sky have been heard of, and until when each has said
//! where it goes.

use starburst::engine::Sighting;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How late a star may be to lay out its next feeler, on a busy computer.
const LATE: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Roll {
    // Until when the feeler of each star lasts that burns now.
    until: BTreeMap<u32, Instant>,
}

impl Roll {
    pub fn note(&mut self, sighting: &Sighting) {
        match sighting {
            Sighting::Seen { star, path, .. } => {
                let ends = Instant::now() + Duration::from_secs_f64(path.lasts);
                self.until.insert(*star, ends);
            }
            Sighting::Merged { star, .. }
            | Sighting::Burst { star, .. }
            | Sighting::Faded(star) => {
                self.until.remove(star);
            }
            _ => {}
        }
    }

    /// The stars that should have laid out another feeler long ago. Nobody
    /// rings for those any more.
    pub fn silent(&self) -> Vec<u32> {
        let now = Instant::now();
        let gone = self.until.iter().filter(|(_, ends)| now > **ends + LATE);
        gone.map(|(star, _)| *star).collect()
    }
}
