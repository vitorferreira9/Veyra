//! Dados que sobrevivem ao fechamento do programa. Nunca guarda vídeo nem chaves privadas.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use veyra_core::room::Trust;

/// Cada item leva o banco da versão do índice para a seguinte. Nunca edite um item publicado.
const MIGRATIONS: &[&str] = &["
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
    CREATE TABLE peers (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        trust INTEGER NOT NULL DEFAULT 0,
        last_seen INTEGER NOT NULL
    ) STRICT;
"];

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("banco de dados: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("o banco foi criado por uma versão mais nova do Veyra")]
    NewerVersion,
}

pub type Result<T, E = StorageError> = std::result::Result<T, E>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownPeer {
    pub id: String,
    pub name: String,
    pub trust: Trust,
    /// Segundos desde 1970.
    pub last_seen: i64,
}

pub struct Store(Mutex<Connection>);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(mut connection: Connection) -> Result<Self> {
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let transaction = connection.transaction()?;
        let version: u32 = transaction.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let latest = MIGRATIONS.len() as u32;
        if version > latest {
            return Err(StorageError::NewerVersion);
        }
        for migration in &MIGRATIONS[version as usize..] {
            transaction.execute_batch(migration)?;
        }
        transaction.pragma_update(None, "user_version", latest)?;
        transaction.commit()?;
        Ok(Self(Mutex::new(connection)))
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        let query = "SELECT value FROM settings WHERE key = ?1";
        Ok(self.lock().query_row(query, [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let query = "INSERT INTO settings VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value";
        self.lock().execute(query, [key, value])?;
        Ok(())
    }

    pub fn trust(&self, id: &str) -> Result<Trust> {
        let query = "SELECT trust FROM peers WHERE id = ?1";
        let stored = self.lock().query_row(query, [id], |r| r.get(0)).optional()?;
        Ok(stored.map_or(Trust::Unknown, from_stored))
    }

    /// Registra o contato sem alterar a confiança já definida.
    pub fn remember(&self, id: &str, name: &str) -> Result<()> {
        let query = "INSERT INTO peers (id, name, last_seen) VALUES (?1, ?2, ?3)
             ON CONFLICT DO UPDATE SET name = excluded.name, last_seen = excluded.last_seen";
        self.lock().execute(query, params![id, name, now()])?;
        Ok(())
    }

    /// Devolve `false` se o dispositivo não for conhecido.
    pub fn set_trust(&self, id: &str, trust: Trust) -> Result<bool> {
        let query = "UPDATE peers SET trust = ?2 WHERE id = ?1";
        Ok(self.lock().execute(query, params![id, to_stored(trust)])? == 1)
    }

    pub fn peers(&self) -> Result<Vec<KnownPeer>> {
        let connection = self.lock();
        let mut query =
            connection.prepare("SELECT id, name, trust, last_seen FROM peers ORDER BY last_seen DESC")?;
        let rows = query.query_map([], |r| {
            Ok(KnownPeer {
                id: r.get(0)?,
                name: r.get(1)?,
                trust: from_stored(r.get(2)?),
                last_seen: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn to_stored(trust: Trust) -> i64 {
    match trust {
        Trust::Unknown => 0,
        Trust::Trusted => 1,
        Trust::Blocked => 2,
    }
}

fn from_stored(value: i64) -> Trust {
    match value {
        1 => Trust::Trusted,
        2 => Trust::Blocked,
        _ => Trust::Unknown,
    }
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_survives_a_new_contact_and_a_reopen() {
        let path = std::env::temp_dir().join(format!("veyra-store-{}.db", std::process::id()));
        {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.trust("a").unwrap(), Trust::Unknown);
            assert!(!store.set_trust("a", Trust::Blocked).unwrap());
            store.remember("a", "Ana").unwrap();
            assert!(store.set_trust("a", Trust::Blocked).unwrap());
            store.remember("a", "Ana 2").unwrap();
        }
        let store = Store::open(&path).unwrap();
        let peers = store.peers().unwrap();
        assert_eq!((peers.len(), peers[0].name.as_str(), peers[0].trust), (1, "Ana 2", Trust::Blocked));
        drop(store);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn settings_are_replaced() {
        let store = Store::in_memory().unwrap();
        assert_eq!(store.setting("name").unwrap(), None);
        store.set_setting("name", "um").unwrap();
        store.set_setting("name", "dois").unwrap();
        assert_eq!(store.setting("name").unwrap().as_deref(), Some("dois"));
    }

    #[test]
    fn refuses_a_database_from_the_future() {
        let connection = Connection::open_in_memory().unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(Store::prepare(connection), Err(StorageError::NewerVersion)));
    }
}
