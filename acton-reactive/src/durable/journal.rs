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
    lease: File,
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
            // Only the creator can acquire the lock before the initial
            // image is published. A missing image must never imply genesis.
            if !regular_file(&path)? {
                return Err(invalid("missing journal image"));
            }
            OpenOptions::new().read(true).write(true).open(&lock)?
        };
        lease.try_lock()?;
        let journal = Self {
            path,
            directory,
            lease,
            poisoned: false,
        };
        journal.verify_lease()?;
        let previous = if fresh {
            // Persist the marker before publishing the initial image.
            journal.lease.sync_all()?;
            journal.directory.sync_all()?;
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
        self.verify_lease()?;
        if !regular_file(&self.path)? {
            return Err(invalid("journal image disappeared"));
        }
        self.replace(IMAGE, bytes)?;
        self.poisoned = false;
        Ok(())
    }

    fn verify_lease(&self) -> io::Result<()> {
        let held = self.lease.metadata()?;
        let named = fs::symlink_metadata(self.path.with_added_extension("lock"))?;
        if !named.is_file() || held.len() != 0 || named.len() != 0 {
            return Err(invalid("invalid journal lock"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if held.dev() != named.dev() || held.ino() != named.ino() {
                return Err(invalid("journal lock was replaced"));
            }
        }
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

    #[test]
    fn simultaneous_initialization_has_one_owner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node");
        let gate = std::sync::Barrier::new(8);
        let opened = std::thread::scope(|scope| {
            let workers = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        gate.wait();
                        Journal::open(&path)
                    })
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(opened.iter().filter(|item| item.is_ok()).count(), 1);
        drop(opened);
        assert_eq!(Journal::open(&path).unwrap().1, None);
    }

    #[test]
    fn a_replaced_lock_invalidates_the_old_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node");
        let (mut stale, _) = Journal::open(&path).unwrap();
        let lock = path.with_added_extension("lock");
        fs::remove_file(&lock).unwrap();
        fs::write(lock, []).unwrap();
        let (mut current, _) = Journal::open(&path).unwrap();
        current.commit(b"current").unwrap();
        assert!(stale.commit(b"stale").is_err());
        drop(current);
        assert_eq!(Journal::open(&path).unwrap().1.unwrap(), b"current");
    }

    #[test]
    fn missing_image_or_lock_cannot_reinitialize_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["image", "marker"] {
            let path = dir.path().join(name);
            Journal::open(&path).unwrap().0.commit(b"data").unwrap();
            let lost = if name == "image" {
                path.clone()
            } else {
                path.with_added_extension("lock")
            };
            fs::remove_file(&lost).unwrap();
            assert_eq!(
                Journal::open(&path).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            assert!(!lost.exists());
        }
    }

    #[test]
    fn interrupted_replacement_keeps_the_previous_image_and_poisons_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node");
        let staged = path.with_added_extension("tmp");
        let (mut writer, _) = Journal::open(&path).unwrap();
        writer.commit(b"old").unwrap();
        fs::write(&staged, b"incomplete").unwrap();
        assert_eq!(
            writer.commit(b"lost").unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        fs::remove_file(&staged).unwrap();
        assert!(writer.commit(b"invalid retry").is_err());
        drop(writer);

        // Even an intact candidate with a valid checksum was never renamed.
        let other = dir.path().join("other");
        Journal::open(&other).unwrap().0.commit(b"staged").unwrap();
        fs::copy(other, &staged).unwrap();
        let (mut recovered, image) = Journal::open(&path).unwrap();
        assert_eq!(image.unwrap(), b"old");
        assert!(!staged.exists());
        recovered.commit(b"recovered").unwrap();
    }

    #[test]
    fn a_directory_sync_failure_after_rename_also_requires_reopening() {
        use std::os::fd::OwnedFd;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node");
        let (mut writer, _) = Journal::open(&path).unwrap();
        writer.commit(b"old").unwrap();
        // A pipe rejects fsync, leaving a complete but unacknowledged rename.
        let (pipe, _sender) = io::pipe().unwrap();
        writer.directory = File::from(OwnedFd::from(pipe));
        assert!(writer.commit(b"new").is_err());
        assert!(writer.commit(b"invalid retry").is_err());
        drop(writer);
        assert_eq!(Journal::open(&path).unwrap().1.unwrap(), b"new");
    }

    #[test]
    fn corrupt_images_are_never_repaired_from_staged_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node");
        Journal::open(&path).unwrap().0.commit(b"ok").unwrap();
        let valid = fs::read(&path).unwrap();
        let staged = path.with_added_extension("tmp");
        fs::write(&staged, &valid).unwrap();
        let reject = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            assert_eq!(
                Journal::open(&path).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert!(staged.exists());
        };
        for n in [0, HEADER - 1, HEADER, valid.len() - 1] {
            reject(&valid[..n]);
        }
        for offset in [0, 7, 8, HEADER] {
            let mut corrupt = valid.clone();
            corrupt[offset] ^= 1;
            reject(&corrupt);
        }
        let mut extra = valid;
        extra.push(0);
        reject(&extra);
        // Unknown versions and nonempty genesis records remain invalid even
        // when the checksum matches the altered tag.
        for tag in [*b"ACTONJ\x02\x01", FRESH] {
            let mut bytes = tag.to_vec();
            bytes.extend_from_slice(&checksum(tag, b"x"));
            bytes.push(b'x');
            reject(&bytes);
        }
    }

    #[test]
    fn size_limits_apply_before_read_allocation_or_staging() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node");
        let (mut writer, _) = Journal::open(&path).unwrap();
        let bytes = vec![42; MAX_IMAGE + 1];
        assert_eq!(
            writer.commit(&bytes).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert!(!path.with_added_extension("tmp").exists());
        writer.commit(&bytes[..512 * 1024]).unwrap();
        drop(writer);
        assert_eq!(
            Journal::open(&path).unwrap().1.unwrap(),
            bytes[..512 * 1024]
        );
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(u64::try_from(MAX_IMAGE + HEADER + 1).unwrap())
            .unwrap();
        assert_eq!(
            Journal::open(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
}

#[cfg(all(test, not(unix)))]
#[test]
fn unsupported_directory_sync_never_creates_a_journal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("node");
    assert_eq!(
        Journal::open(&path).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert!(!path.exists());
}
