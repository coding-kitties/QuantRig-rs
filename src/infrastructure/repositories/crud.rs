//! Storage primitives shared by the standalone model repositories.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};

use super::sqlite::{encode, storage_error};
use crate::domain::models::{
    Order, Portfolio, PortfolioSnapshot, Position, PositionSnapshot, Trade,
};
use crate::domain::{BacktestError, Result, repositories::RepositoryTransaction};

mod filters;
use filters::Filter;

const MISSING: BacktestError = BacktestError::InvalidInput("record not found");
const DUPLICATE: BacktestError = BacktestError::InvalidInput("record ID already exists");

fn check_id(id: u64) -> Result<()> {
    if id == 0 {
        return Err(BacktestError::InvalidInput("record ID must be positive"));
    }
    Ok(())
}

pub(super) trait Record: Clone + PartialEq + Serialize + DeserializeOwned + 'static {
    const KIND: &'static str;
    type Query: Filter<Self>;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>>;
    fn id(&self) -> u64;
    fn assign_id(&mut self, id: u64);

    fn prepare_create(&mut self, last: u64) -> Result<u64> {
        let id = match self.id() {
            0 => last
                .checked_add(1)
                .ok_or(BacktestError::InvalidInput("record IDs exhausted"))?,
            id => id,
        };
        self.assign_id(id);
        Ok(id)
    }

    fn prepare_update(&mut self, id: u64) -> Result<String> {
        check_id(id)?;
        if self.id() != id {
            return Err(BacktestError::InvalidInput("record ID cannot be updated"));
        }
        self.assign_id(id);
        self.checked_json()
    }

    // Reject inconsistent derived fields or non-finite values on both backends.
    fn checked_json(&self) -> Result<String> {
        let json = encode(self)?;
        if !matches!(serde_json::from_str::<Self>(&json), Ok(value) if value == *self) {
            return Err(BacktestError::InvalidInput(
                "non-finite or inconsistent record fields",
            ));
        }
        Ok(json)
    }
}

pub(super) trait Store: Sized {
    fn lookup<T: Record>(&self, id: u64) -> Result<Option<T>>;
    fn scan<T: Record>(&self, visit: impl FnMut(&T) -> bool) -> Result<()>;

    fn get<T: Record>(&self, id: u64) -> Result<T> {
        self.lookup(id)?.ok_or(MISSING)
    }

    fn list<T: Record>(&self, query: &T::Query, offset: usize, limit: usize) -> Result<Vec<T>> {
        let matches = query.predicate(self)?;
        let mut rows = Vec::new();
        if limit == 0 {
            return Ok(rows);
        }
        let mut skip = if T::Query::SORT { 0 } else { offset };
        self.scan(|record: &T| {
            if matches(record) {
                if skip > 0 {
                    skip -= 1;
                } else {
                    rows.push(record.clone());
                }
            }
            T::Query::SORT || rows.len() < limit
        })?;
        if T::Query::SORT {
            query.sort(&mut rows);
            rows = rows.into_iter().skip(offset).take(limit).collect();
        }
        Ok(rows)
    }

    fn count<T: Record>(&self, query: &T::Query) -> Result<usize> {
        let matches = query.predicate(self)?;
        let mut count = 0;
        self.scan(|record: &T| {
            count += usize::from(matches(record));
            true
        })?;
        Ok(count)
    }

    fn exists<T: Record>(&self, query: &T::Query) -> Result<bool> {
        let matches = query.predicate(self)?;
        let mut found = false;
        self.scan(|record: &T| {
            found = matches(record);
            !found
        })?;
        Ok(found)
    }
}

pub(super) struct Collection<T> {
    last_id: u64,
    records: BTreeMap<u64, T>,
}

impl<T> Default for Collection<T> {
    fn default() -> Self {
        Self {
            last_id: 0,
            records: BTreeMap::new(),
        }
    }
}

type Undo = Box<dyn FnOnce(&Memory)>;

#[derive(Default)]
pub(super) struct Memory {
    journal: RefCell<Option<Vec<Undo>>>,
    pub orders: RefCell<Collection<Order>>,
    pub trades: RefCell<Collection<Trade>>,
    pub portfolios: RefCell<Collection<Portfolio>>,
    pub positions: RefCell<Collection<Position>>,
    pub portfolio_snapshots: RefCell<Collection<PortfolioSnapshot>>,
    pub position_snapshots: RefCell<Collection<PositionSnapshot>>,
}

struct MemoryTransaction<'a>(&'a Memory);

impl RepositoryTransaction for MemoryTransaction<'_> {
    fn commit(self: Box<Self>) -> Result<()> {
        self.0.journal.take();
        Ok(())
    }
}

impl Drop for MemoryTransaction<'_> {
    fn drop(&mut self) {
        if let Some(changes) = self.0.journal.take() {
            for undo in changes.into_iter().rev() {
                undo(self.0);
            }
        }
    }
}

impl Store for Memory {
    fn lookup<T: Record>(&self, id: u64) -> Result<Option<T>> {
        check_id(id)?;
        Ok(T::collection(self).borrow().records.get(&id).cloned())
    }

    fn scan<T: Record>(&self, mut visit: impl FnMut(&T) -> bool) -> Result<()> {
        for record in T::collection(self).borrow().records.values() {
            if !visit(record) {
                break;
            }
        }
        Ok(())
    }
}

impl Memory {
    pub(super) fn begin(&self) -> Result<Box<dyn RepositoryTransaction + '_>> {
        let mut journal = self.journal.borrow_mut();
        if journal.is_some() {
            return Err(BacktestError::TradingStorage("nested transaction".into()));
        }
        *journal = Some(Vec::new());
        Ok(Box::new(MemoryTransaction(self)))
    }

    // Journal just the rows touched by this transition, not the entire backtest history.
    fn remember<T: Record>(&self, table: &Collection<T>, id: u64) {
        if let Some(journal) = self.journal.borrow_mut().as_mut() {
            let original = table.records.get(&id).cloned();
            let last_id = table.last_id;
            journal.push(Box::new(move |store| {
                let mut table = T::collection(store).borrow_mut();
                table.last_id = last_id;
                if let Some(original) = original {
                    table.records.insert(id, original);
                } else {
                    table.records.remove(&id);
                }
            }));
        }
    }

    pub(super) fn create<T: Record>(&self, mut record: T) -> Result<T> {
        let mut table = T::collection(self).borrow_mut();
        let id = record.prepare_create(table.last_id)?;
        if table.records.contains_key(&id) {
            return Err(DUPLICATE);
        }
        record.checked_json()?;
        self.remember(&table, id);
        table.records.insert(id, record.clone());
        table.last_id = table.last_id.max(id);
        Ok(record)
    }

    pub(super) fn update<T: Record>(&self, id: u64, mut record: T) -> Result<T> {
        record.prepare_update(id)?;
        let mut table = T::collection(self).borrow_mut();
        self.remember(&table, id);
        *table.records.get_mut(&id).ok_or(MISSING)? = record.clone();
        Ok(record)
    }

    pub(super) fn delete<T: Record>(&self, id: u64) -> Result<T> {
        check_id(id)?;
        let mut table = T::collection(self).borrow_mut();
        self.remember(&table, id);
        table.records.remove(&id).ok_or(MISSING)
    }
}

pub(super) struct Sqlite(Connection);

impl RepositoryTransaction for Transaction<'_> {
    fn commit(self: Box<Self>) -> Result<()> {
        (*self).commit().map_err(storage_error)
    }
}

impl Store for Sqlite {
    fn lookup<T: Record>(&self, id: u64) -> Result<Option<T>> {
        check_id(id)?;
        let record: Option<String> = self
            .0
            .query_row(
                "SELECT record FROM repository_records WHERE kind = ?1 AND id = ?2",
                params![T::KIND, id.to_be_bytes()],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_error)?;
        record
            .map(|json| serde_json::from_str(&json).map_err(storage_error))
            .transpose()
    }

    fn scan<T: Record>(&self, mut visit: impl FnMut(&T) -> bool) -> Result<()> {
        let mut statement = self
            .0
            .prepare("SELECT record FROM repository_records WHERE kind = ?1 ORDER BY id")
            .map_err(storage_error)?;
        let mut rows = statement.query([T::KIND]).map_err(storage_error)?;
        while let Some(row) = rows.next().map_err(storage_error)? {
            let json: String = row.get(0).map_err(storage_error)?;
            if !visit(&serde_json::from_str(&json).map_err(storage_error)?) {
                break;
            }
        }
        Ok(())
    }
}

impl Sqlite {
    pub(super) fn begin(&self) -> Result<Box<dyn RepositoryTransaction + '_>> {
        // Lock before reading balances so another writer cannot settle against stale cash.
        Ok(Box::new(
            Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
                .map_err(storage_error)?,
        ))
    }

    pub(super) fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open(path).map_err(storage_error)?;
        // Big-endian keys retain unsigned u64 ordering across SQLite's signed boundary.
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS repository_records (
                kind TEXT NOT NULL, id BLOB NOT NULL, record TEXT NOT NULL,
                PRIMARY KEY (kind, id)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS repository_sequences (
                kind TEXT PRIMARY KEY, last_id BLOB NOT NULL
            );",
            )
            .map_err(storage_error)?;
        Ok(Self(connection))
    }

    pub(super) fn create<T: Record>(&self, mut record: T) -> Result<T> {
        let tx = self.0.is_autocommit().then(|| self.begin()).transpose()?;
        let last = self
            .0
            .query_row(
                "SELECT last_id FROM repository_sequences WHERE kind = ?1",
                [T::KIND],
                |row| row.get::<_, [u8; 8]>(0),
            )
            .optional()
            .map_err(storage_error)?
            .map_or(0, u64::from_be_bytes);
        let id = record.prepare_create(last)?;
        let inserted = self.0.execute(
            "INSERT INTO repository_records VALUES (?1, ?2, ?3) ON CONFLICT(kind, id) DO NOTHING",
            params![T::KIND, id.to_be_bytes(), record.checked_json()?]
        ).map_err(storage_error)?;
        if inserted == 0 {
            return Err(DUPLICATE);
        }
        if id > last {
            self.0
                .execute(
                    "INSERT INTO repository_sequences VALUES (?1, ?2)
                 ON CONFLICT(kind) DO UPDATE SET last_id = excluded.last_id",
                    params![T::KIND, id.to_be_bytes()],
                )
                .map_err(storage_error)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(record)
    }

    pub(super) fn update<T: Record>(&self, id: u64, mut record: T) -> Result<T> {
        let json = record.prepare_update(id)?;
        let changed = self
            .0
            .execute(
                "UPDATE repository_records SET record = ?3 WHERE kind = ?1 AND id = ?2",
                params![T::KIND, id.to_be_bytes(), json],
            )
            .map_err(storage_error)?;
        if changed == 0 {
            return Err(MISSING);
        }
        Ok(record)
    }

    pub(super) fn delete<T: Record>(&self, id: u64) -> Result<T> {
        let tx = self.0.is_autocommit().then(|| self.begin()).transpose()?;
        let record = self.get(id)?;
        self.0
            .execute(
                "DELETE FROM repository_records WHERE kind = ?1 AND id = ?2",
                params![T::KIND, id.to_be_bytes()],
            )
            .map_err(storage_error)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(record)
    }
}
