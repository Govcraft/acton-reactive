//! Disk operations run on Acton's blocking workers, outside network tasks.

use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use super::journal::Journal;
use crate::runtime::task::spawn_blocking;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    Create,
    Resume,
    #[cfg(feature = "ordered")]
    Replace(u64),
}

pub(super) struct Store(Arc<Mutex<Journal>>);

impl Store {
    pub async fn open(path: PathBuf, start: Start) -> io::Result<(Self, Option<Vec<u8>>)> {
        spawn_blocking(move || {
            if start == Start::Resume && !path.try_exists()? {
                return Err(io::ErrorKind::NotFound.into());
            }
            let (journal, image) = Journal::open(&path)?;
            match (start, &image) {
                (Start::Resume, None) => Err(io::ErrorKind::NotFound.into()),
                (other, Some(_)) if other != Start::Resume => {
                    Err(io::ErrorKind::AlreadyExists.into())
                }
                _ => Ok((Self(Arc::new(Mutex::new(journal))), image)),
            }
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn persist(&self, image: Vec<u8>) -> io::Result<()> {
        let journal = self.0.clone();
        spawn_blocking(move || {
            journal
                .lock()
                .map_err(|_| io::Error::other("journal worker failed"))?
                .commit(&image)
        })
        .await
        .map_err(io::Error::other)?
    }
}
