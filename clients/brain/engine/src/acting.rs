//! One agent acts on this computer at a time: the same lock file as the
//! Python brain (`freefall/safety/acting.py`), so the two exclude each other.

use std::fs::{File, OpenOptions, TryLockError, create_dir_all};
use std::path::{Path, PathBuf};

use crate::config::home;

#[derive(Debug, PartialEq)]
pub struct Refused {
    /// The error code for the client.
    pub code: &'static str,
    pub message: String,
}

/// Fixed per user: a run cannot pick another one.
pub fn lock_path() -> PathBuf {
    home().join(".freefall").join("acting.lock")
}

/// Held until the file is dropped, also when the process is killed.
pub fn acquire(path: &Path) -> Result<File, Refused> {
    let unavailable = |e: std::io::Error| Refused {
        code: "acting_lock",
        message: format!(
            "Freefall cannot create its acting lock ({}), so it will not act. Check that your home folder is \
             writable, then try again.",
            e.kind()
        ),
    };
    if let Some(dir) = path.parent() {
        create_dir_all(dir).map_err(unavailable)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path).map_err(unavailable)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Refused {
            code: "agent_acting",
            message: "Another Freefall agent is acting on this computer. Stop it first (Esc twice, or Stop in the \
                      app), then try again."
                .into(),
        }),
        Err(TryLockError::Error(e)) => Err(unavailable(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holds_it() {
        let dir = std::env::temp_dir().join(format!("freefall-acting-{}", std::process::id()));
        let path = dir.join("acting.lock");
        let held = acquire(&path).unwrap();
        assert_eq!(acquire(&path).unwrap_err().code, "agent_acting");
        drop(held);
        assert!(acquire(&path).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
