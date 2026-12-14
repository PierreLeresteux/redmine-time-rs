//! The Lucca session in the OS keychain, stored as java-keyring 1.0.4 stores it, so that the apps reading that entry
//! share one sign-in. Calls block on the native keychain; keep them off the UI thread.

use std::collections::BTreeMap;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow};

use super::model::LuccaSession;

const SERVICE: &str = "RedmineTime";
const ACCOUNT: &str = "lucca-session";

pub trait SecretBackend {
    /// `None` when nothing is stored under the account, or when it cannot be read.
    fn read(&self, account: &str) -> Option<String>;
    fn write(&self, account: &str, secret: &str) -> Result<()>;
    fn delete(&self, account: &str);
}

const HEADER_PREFIX: &str = "chunks:";
/// 1000 chars stay under 2560 bytes even if the backend stores UTF-16.
const CHUNK_SIZE: usize = 1000;

/// Windows Credential Manager caps one entry at 2560 bytes, which a set of Lucca cookies can exceed. The header entry
/// holds the chunk count and is written last, so an interrupted write never reads back as a truncated secret.
pub struct ChunkedSecret<'a, B: SecretBackend + ?Sized> {
    backend: &'a B,
    account: &'a str,
    chunk_size: usize,
}

impl<'a, B: SecretBackend + ?Sized> ChunkedSecret<'a, B> {
    pub fn new(backend: &'a B, account: &'a str) -> Self {
        ChunkedSecret {
            backend,
            account,
            chunk_size: CHUNK_SIZE,
        }
    }

    pub fn read(&self) -> Option<String> {
        let count = self.chunk_count()?;
        (0..count)
            .map(|index| self.backend.read(&self.chunk_account(index)))
            .collect()
    }

    pub fn write(&self, secret: &str) -> Result<()> {
        self.clear();
        let chars: Vec<char> = secret.chars().collect();
        let chunks: Vec<String> = chars
            .chunks(self.chunk_size)
            .map(|chunk| chunk.iter().collect())
            .collect();
        for (index, chunk) in chunks.iter().enumerate() {
            self.backend.write(&self.chunk_account(index), chunk)?;
        }
        self.backend
            .write(self.account, &format!("{HEADER_PREFIX}{}", chunks.len()))
    }

    pub fn clear(&self) {
        let count = self.chunk_count().unwrap_or(0);
        self.backend.delete(self.account);
        for index in 0..count {
            self.backend.delete(&self.chunk_account(index));
        }
    }

    fn chunk_count(&self) -> Option<usize> {
        self.backend
            .read(self.account)?
            .strip_prefix(HEADER_PREFIX)?
            .parse()
            .ok()
    }

    fn chunk_account(&self, index: usize) -> String {
        format!("{}.{index}", self.account)
    }
}

struct KeyringBackend;

impl KeyringBackend {
    /// java-keyring names a Windows credential "service|account"; elsewhere service and account are attributes.
    fn entry(account: &str) -> keyring::Result<keyring::Entry> {
        if cfg!(windows) {
            keyring::Entry::new_with_target(&format!("{SERVICE}|{account}"), SERVICE, account)
        } else {
            keyring::Entry::new(SERVICE, account)
        }
    }
}

impl SecretBackend for KeyringBackend {
    fn read(&self, account: &str) -> Option<String> {
        Self::entry(account)
            .and_then(|entry| entry.get_password())
            .ok()
    }

    fn write(&self, account: &str, secret: &str) -> Result<()> {
        Self::entry(account)
            .and_then(|entry| entry.set_password(secret))
            .map_err(|error| anyhow!("{error}"))
            .context("the keychain refused the Lucca session")
    }

    fn delete(&self, account: &str) {
        let _ = Self::entry(account).and_then(|entry| entry.delete_credential());
    }
}

/// Secrets kept for the life of the process only.
#[derive(Default)]
pub struct MemoryBackend {
    entries: Mutex<BTreeMap<String, String>>,
}

impl SecretBackend for MemoryBackend {
    fn read(&self, account: &str) -> Option<String> {
        self.entries.lock().unwrap().get(account).cloned()
    }

    fn write(&self, account: &str, secret: &str) -> Result<()> {
        self.entries
            .lock()
            .unwrap()
            .insert(account.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) {
        self.entries.lock().unwrap().remove(account);
    }
}

pub struct SessionStore {
    backend: Box<dyn SecretBackend + Send + Sync>,
}

impl SessionStore {
    /// The system keychain entry: service `RedmineTime`, account `lucca-session`.
    pub fn keychain() -> SessionStore {
        SessionStore {
            backend: Box::new(KeyringBackend),
        }
    }

    pub fn in_memory() -> SessionStore {
        SessionStore {
            backend: Box::new(MemoryBackend::default()),
        }
    }

    fn secret(&self) -> ChunkedSecret<'_, dyn SecretBackend + Send + Sync> {
        ChunkedSecret::new(self.backend.as_ref(), ACCOUNT)
    }

    /// `None` when no session is stored, when the keychain refuses access, or when the entry is unreadable.
    pub fn load(&self) -> Option<LuccaSession> {
        serde_json::from_str(&self.secret().read()?).ok()
    }

    pub fn save(&self, session: &LuccaSession) -> Result<()> {
        self.secret().write(&serde_json::to_string(session)?)
    }

    pub fn clear(&self) {
        self.secret().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type InMemoryBackend = MemoryBackend;

    fn secret(backend: &InMemoryBackend) -> ChunkedSecret<'_, InMemoryBackend> {
        ChunkedSecret {
            backend,
            account: "session",
            chunk_size: 4,
        }
    }

    #[test]
    fn a_long_secret_is_split_into_entries_no_larger_than_the_chunk_size_and_read_back_whole() {
        let backend = InMemoryBackend::default();
        secret(&backend).write("abcdefghij").unwrap();

        assert_eq!(Some("abcdefghij".to_owned()), secret(&backend).read());
        let chunks: Vec<Option<String>> = ["session.0", "session.1", "session.2"]
            .iter()
            .map(|account| backend.read(account))
            .collect();
        assert_eq!(
            vec![Some("abcd".into()), Some("efgh".into()), Some("ij".into())],
            chunks
        );
    }

    #[test]
    fn rewriting_with_a_shorter_secret_leaves_no_stale_chunk_behind() {
        let backend = InMemoryBackend::default();
        secret(&backend).write("abcdefghij").unwrap();
        secret(&backend).write("xy").unwrap();

        assert_eq!(Some("xy".to_owned()), secret(&backend).read());
        assert_eq!(
            vec!["session", "session.0"],
            backend
                .entries
                .lock()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn clear_removes_the_header_and_every_chunk() {
        let backend = InMemoryBackend::default();
        secret(&backend).write("abcdefghij").unwrap();
        secret(&backend).clear();

        assert_eq!(None, secret(&backend).read());
        assert!(backend.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn a_missing_chunk_reads_as_no_secret_rather_than_a_truncated_one() {
        let backend = InMemoryBackend::default();
        secret(&backend).write("abcdefghij").unwrap();
        backend.delete("session.1");

        assert_eq!(None, secret(&backend).read());
    }

    #[test]
    fn an_entry_in_the_former_single_entry_format_reads_as_no_secret() {
        let backend = InMemoryBackend::default();
        backend
            .write("session", r#"{"userId":1,"cookies":[]}"#)
            .unwrap();

        assert_eq!(None, secret(&backend).read());
    }
}
