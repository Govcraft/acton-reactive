//! A single-writer, atomically replaced image in an application-owned directory.
//! The stable lock file survives image replacement and marks an initialized path.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

const MAX_IMAGE: usize = 8 * 1024 * 1024;
// Eight-byte versioned tag, SHA-256 of tag and payload, then the payload.
// A fresh journal and a committed zero-byte image have distinct encodings.
const FRESH: [u8; 8] = *b"ACTONJ\x01\x00";
const IMAGE: [u8; 8] = *b"ACTONJ\x01\x01";
const HEADER: usize = 8 + 32;

#[derive(Debug)]
pub(super) struct Journal {
    path: PathBuf,
    directory: File,
    // Locking the data inode would release exclusion on the first rename.
    _lease: File,
    poisoned: bool,
}

impl Journal {
    /// Reserve the image and its .lock and .tmp siblings for this writer.
    pub(super) fn open(path: &Path) -> io::Result<(Self, Option<Vec<u8>>)> {
        let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent = parent.canonicalize()?;
        let directory = open_directory(&parent)?;
        let path = parent.join(name);
        let lock = path.with_added_extension("lock");
        let staged = path.with_added_extension("tmp");

        let fresh = !regular_file(&lock)?;
        let lease = if fresh {
            if regular_file(&path)? || regular_file(&staged)? {
                return Err(invalid("journal files exist without their lock"));
            }
            create(&lock)?
        } else {
            OpenOptions::new().read(true).write(true).open(&lock)?
        };
        lease.try_lock()?;
        if fresh {
            // Persist the marker first. A crash before genesis can require
            // recovery, but losing an existing image can never start a new log.
            lease.sync_all()?;
            directory.sync_all()?;
        } else if lease.metadata()?.len() != 0 || !regular_file(&path)? {
            return Err(invalid("invalid journal lock or missing journal image"));
        }
        let journal = Self {
            path,
            directory,
            _lease: lease,
            poisoned: false,
        };
        let previous = if fresh {
            journal.replace(FRESH, &[])?;
            None
        } else {
            let image = read_image(&journal.path)?;
            // Only the canonical name is committed. A complete temporary
            // image may still represent work that was never acknowledged.
            if regular_file(&staged)? {
                fs::remove_file(staged)?;
                journal.directory.sync_all()?;
            }
            image
        };
        Ok((journal, previous))
    }

    /// A failed write or sync can leave the commit outcome uncertain.
    /// Reopen and recover from disk before accepting any more writes.
    pub(super) fn commit(&mut self, bytes: &[u8]) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other(
                "journal requires recovery after a failed commit",
            ));
        }
        if bytes.len() > MAX_IMAGE {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "journal image too large",
            ));
        }
        self.poisoned = true;
        if !regular_file(&self.path)? || !regular_file(&self.path.with_added_extension("lock"))? {
            return Err(invalid("journal image or lock disappeared"));
        }
        self.replace(IMAGE, bytes)?;
        self.poisoned = false;
        Ok(())
    }

    fn replace(&self, tag: [u8; 8], bytes: &[u8]) -> io::Result<()> {
        let staged = self.path.with_added_extension("tmp");
        let mut file = create(&staged)?;
        file.write_all(&tag)?;
        file.write_all(&checksum(tag, bytes))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(staged, &self.path)?;
        self.directory.sync_all()
    }
}

fn checksum(tag: [u8; 8], bytes: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(tag)
        .chain_update(bytes)
        .finalize()
        .into()
}

fn read_image(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut file = File::open(path)?;
    let size = usize::try_from(file.metadata()?.len())
        .ok()
        .and_then(|len| len.checked_sub(HEADER))
        .filter(|len| *len <= MAX_IMAGE)
        .ok_or_else(|| invalid("invalid journal image size"))?;
    let mut tag = [0; 8];
    let mut digest = [0; 32];
    file.read_exact(&mut tag)?;
    file.read_exact(&mut digest)?;
    let mut payload = vec![0; size];
    file.read_exact(&mut payload)?;
    if file.read(&mut [0])? != 0 || checksum(tag, &payload) != digest {
        return Err(invalid("journal checksum mismatch"));
    }
    match tag {
        FRESH if payload.is_empty() => Ok(None),
        IMAGE => Ok(Some(payload)),
        _ => Err(invalid("unknown journal format or version")),
    }
}

fn create(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.read(true).write(true).create_new(true).open(path)
}

fn regular_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(invalid("expected a regular journal file")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

#[cfg(unix)]
fn open_directory(parent: &Path) -> io::Result<File> {
    let directory = File::open(parent)?;
    // Probe before creating any files. Some filesystems reject directory sync.
    directory.sync_all().map_err(|err| {
        if err.kind() == ErrorKind::InvalidInput {
            ErrorKind::Unsupported.into()
        } else {
            err
        }
    })?;
    Ok(directory)
}

#[cfg(not(unix))]
fn open_directory(_parent: &Path) -> io::Result<File> {
    Err(io::Error::new(
        ErrorKind::Unsupported,
        "durable journal requires directory synchronization",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn exclusive_across_renames_and_reopens_the_last_complete_image() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("actor.bin");
        let (mut writer, first) = Journal::open(&path).unwrap();
        assert_eq!(first, None);
        assert_eq!(
            Journal::open(&path).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        writer.commit(b"old").unwrap();
        writer.commit(b"new").unwrap();
        assert_eq!(
            Journal::open(&path).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        drop(writer);
        assert_eq!(
            Journal::open(&path).unwrap().1.as_deref(),
            Some(b"new".as_slice())
        );
    }

    #[test]
    fn fresh_state_is_distinct_from_committing_an_empty_image() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("actor.bin");
        drop(Journal::open(&path).unwrap());
        let (mut writer, state) = Journal::open(&path).unwrap();
        assert_eq!(state, None);
        writer.commit(&[]).unwrap();
        drop(writer);
        assert_eq!(Journal::open(&path).unwrap().1, Some(Vec::new()));
    }
}
