use super::{watchers::Watchers, KeyValueDatabaseEngine, KvTree};
use crate::{database::Config, Result};
use async_trait::async_trait;
use parking_lot::{Mutex, MutexGuard};
use rusqlite::{Connection, DatabaseName::Main, OptionalExtension};
use std::{
    cell::RefCell,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{mpsc, Arc},
};
use thread_local::ThreadLocal;
use tracing::debug;

thread_local! {
    static READ_CONNECTION: RefCell<Option<&'static Connection>> = const { RefCell::new(None) };
    static READ_CONNECTION_ITERATOR: RefCell<Option<&'static Connection>> = const { RefCell::new(None) };
}

pub struct Engine {
    writer: Mutex<Connection>,
    read_conn_tls: ThreadLocal<Connection>,
    read_iterator_conn_tls: ThreadLocal<Connection>,

    path: PathBuf,
    cache_size_per_thread: u32,
}

impl Engine {
    fn prepare_conn(path: &Path, cache_size_kb: u32) -> Result<Connection> {
        let conn = Connection::open(path)?;

        conn.pragma_update(Some(Main), "page_size", 2048)?;
        conn.pragma_update(Some(Main), "journal_mode", "WAL")?;
        conn.pragma_update(Some(Main), "synchronous", "NORMAL")?;
        conn.pragma_update(Some(Main), "cache_size", -i64::from(cache_size_kb))?;
        conn.pragma_update(Some(Main), "wal_autocheckpoint", 0)?;

        Ok(conn)
    }

    fn write_lock(&self) -> MutexGuard<'_, Connection> {
        self.writer.lock()
    }

    fn read_lock(&self) -> &Connection {
        self.read_conn_tls
            .get_or(|| Self::prepare_conn(&self.path, self.cache_size_per_thread).unwrap())
    }

    fn read_lock_iterator(&self) -> &Connection {
        self.read_iterator_conn_tls
            .get_or(|| Self::prepare_conn(&self.path, self.cache_size_per_thread).unwrap())
    }

    pub fn flush_wal(self: &Arc<Self>) -> Result<()> {
        self.write_lock()
            .pragma_update(Some(Main), "wal_checkpoint", "RESTART")?;
        Ok(())
    }
}

#[async_trait]
impl KeyValueDatabaseEngine for Arc<Engine> {
    async fn open(config: &Config) -> Result<Self> {
        let path = Path::new(&config.database_path).join("conduit.db");

        // calculates cache-size per permanent connection
        // 1. convert MB to KiB
        // 2. divide by permanent connections + permanent iter connections + write connection
        // 3. round down to nearest integer
        let cache_size_per_thread: u32 = ((config.db_cache_capacity_mb * 1024.0)
            / ((num_cpus::get().max(1) * 2) + 1) as f64)
            as u32;

        let writer = Mutex::new(Engine::prepare_conn(&path, cache_size_per_thread)?);

        let arc = Arc::new(Engine {
            writer,
            read_conn_tls: ThreadLocal::new(),
            read_iterator_conn_tls: ThreadLocal::new(),
            path,
            cache_size_per_thread,
        });

        Ok(arc)
    }

    async fn open_tree(&self, name: &'static str) -> Result<Arc<dyn KvTree>> {
        self.write_lock().execute(&format!("CREATE TABLE IF NOT EXISTS {name} ( \"key\" BLOB PRIMARY KEY, \"value\" BLOB NOT NULL )"), [])?;

        Ok(Arc::new(SqliteTable {
            engine: Arc::clone(self),
            name: name.to_owned(),
            watchers: Watchers::default(),
        }))
    }

    async fn flush(&self) -> Result<()> {
        // we enabled PRAGMA synchronous=normal, so this should not be necessary
        Ok(())
    }

    async fn cleanup(&self) -> Result<()> {
        self.flush_wal()
    }
}

pub struct SqliteTable {
    engine: Arc<Engine>,
    name: String,
    watchers: Watchers,
}

type TupleOfBytes = (Vec<u8>, Vec<u8>);

fn iter_stmt(
    from: impl rusqlite::Params,
    mut statement: rusqlite::Statement,
    out: mpsc::SyncSender<TupleOfBytes>,
) {
    for item in statement
        .query_map(from, |row| Ok((row.get_unwrap(0), row.get_unwrap(1))))
        .unwrap()
        .map(|r| r.unwrap())
    {
        if out.send(item).is_err() {
            break;
        }
    }
}

impl SqliteTable {
    fn get_with_guard(&self, guard: &Connection, key: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(guard
            .prepare(format!("SELECT value FROM {} WHERE key = ?", self.name).as_str())?
            .query_row([key], |row| row.get(0))
            .optional()?)
    }

    fn insert_with_guard(&self, guard: &Connection, key: &[u8], value: &[u8]) -> Result<()> {
        guard.execute(
            format!(
                "INSERT OR REPLACE INTO {} (key, value) VALUES (?, ?)",
                self.name
            )
            .as_str(),
            [key, value],
        )?;
        Ok(())
    }

    pub fn iter_with_guard(
        name: &str,
        guard: &Connection,
        out: mpsc::SyncSender<TupleOfBytes>,
    ) {
        let statement = guard
            .prepare(&format!("SELECT key, value FROM {} ORDER BY key ASC", name))
            .unwrap();

        //let name = self.name.clone();

        iter_stmt([], statement, out)
    }
}

#[async_trait]
impl KvTree for SqliteTable {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.get_with_guard(self.engine.read_lock(), key)
    }

    fn insert(&self, key: &[u8], value: &[u8]) -> Result<()> {
        let guard = self.engine.write_lock();
        self.insert_with_guard(&guard, key, value)?;
        drop(guard);
        self.watchers.wake(key);
        Ok(())
    }

    fn insert_batch<'a>(&self, iter: &mut dyn Iterator<Item = (Vec<u8>, Vec<u8>)>) -> Result<()> {
        let guard = self.engine.write_lock();

        guard.execute("BEGIN", [])?;
        for (key, value) in iter {
            self.insert_with_guard(&guard, &key, &value)?;
        }
        guard.execute("COMMIT", [])?;

        drop(guard);

        Ok(())
    }

    fn increment_batch<'a>(&self, iter: &mut dyn Iterator<Item = Vec<u8>>) -> Result<()> {
        let guard = self.engine.write_lock();

        guard.execute("BEGIN", [])?;
        for key in iter {
            let old = self.get_with_guard(&guard, &key)?;
            let new = crate::utils::increment(old.as_deref())
                .expect("utils::increment always returns Some");
            self.insert_with_guard(&guard, &key, &new)?;
        }
        guard.execute("COMMIT", [])?;

        drop(guard);

        Ok(())
    }

    fn remove(&self, key: &[u8]) -> Result<()> {
        let guard = self.engine.write_lock();

        guard.execute(
            format!("DELETE FROM {} WHERE key = ?", self.name).as_str(),
            [key],
        )?;

        Ok(())
    }

    fn iter<'a>(&'a self) -> Box<dyn Send + Iterator<Item = TupleOfBytes> + 'a> {
        let (tx, rx) = mpsc::sync_channel(1);
        let engine = self.engine.clone();
        let name = self.name.clone();
        tokio::task::spawn_blocking(move || {
            let guard = engine.read_lock_iterator();

            Self::iter_with_guard(&name, guard, tx)
        });
        Box::new(rx.into_iter())
    }

    fn iter_from<'a>(
        &'a self,
        from: &[u8],
        backwards: bool,
    ) -> Box<dyn Send + Iterator<Item = TupleOfBytes> + 'a> {
        let (tx, rx) = mpsc::sync_channel(1);
        let engine = self.engine.clone();
        let name = self.name.clone();
        let from = from.to_vec(); // TODO change interface?
        tokio::task::spawn_blocking(move || {
            let guard = engine.read_lock_iterator();

            if backwards {
                let statement = guard
                    .prepare(&format!(
                        "SELECT key, value FROM {} WHERE key <= ? ORDER BY key DESC",
                        &name
                    ))
                    .unwrap();

                iter_stmt([from], statement, tx)
            } else {
                let statement = guard
                    .prepare(&format!(
                        "SELECT key, value FROM {} WHERE key >= ? ORDER BY key ASC",
                        &name
                    ))
                    .unwrap();

                iter_stmt([from], statement, tx)
            }
        });
        Box::new(rx.into_iter())
    }

    async fn increment(&self, key: &[u8]) -> Result<Vec<u8>> {
        let guard = self.engine.write_lock();

        let old = self.get_with_guard(&guard, key)?;

        let new =
            crate::utils::increment(old.as_deref()).expect("utils::increment always returns Some");

        self.insert_with_guard(&guard, key, &new)?;

        Ok(new)
    }

    fn scan_prefix<'a>(
        &'a self,
        prefix: Vec<u8>,
    ) -> Box<dyn Send + Iterator<Item = TupleOfBytes> + 'a> {
        Box::new(
            self.iter_from(&prefix, false)
                .take_while(move |(key, _)| key.starts_with(&prefix)),
        )
    }

    fn watch_prefix<'a>(&'a self, prefix: &[u8]) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        self.watchers.watch(prefix)
    }

    async fn clear(&self) -> Result<()> {
        debug!("clear: running");
        self.engine
            .write_lock()
            .execute(format!("DELETE FROM {}", self.name).as_str(), [])?;
        debug!("clear: ran");
        Ok(())
    }
}
