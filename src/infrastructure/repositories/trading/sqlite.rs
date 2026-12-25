use std::fmt::Display;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};

use super::TradingRepository;
use crate::domain::models::{Order, Portfolio, Position, Trade};
use crate::domain::{BacktestError, Result};

pub(super) struct SqliteStore {
    connection: Connection,
    revision: i64,
}

type AccountChanges<'a> = (&'a Portfolio, [&'a Position; 2], &'a [Trade]);

impl SqliteStore {
    pub(super) fn open(path: &Path, initial: Portfolio) -> Result<TradingRepository> {
        let mut connection = Connection::open(path).map_err(storage_error)?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS trading_portfolio (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 format_version INTEGER NOT NULL,
                 revision INTEGER NOT NULL,
                 record TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS trading_orders (id TEXT PRIMARY KEY NOT NULL, record TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS trading_positions (symbol TEXT PRIMARY KEY NOT NULL, record TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS trading_lots (id TEXT PRIMARY KEY NOT NULL, record TEXT NOT NULL);",
        ).map_err(storage_error)?;
        let saved = tx
            .query_row(
                "SELECT format_version, revision, record FROM trading_portfolio WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(storage_error)?;
        let (mut repository, revision) = match saved {
            Some((1, revision, record)) => {
                let portfolio: Portfolio = decode(&record)?;
                if portfolio.trading_symbol != initial.trading_symbol
                    || portfolio.initial_cash != initial.initial_cash
                {
                    return Err(BacktestError::InvalidInput(
                        "SQLite session quote symbol and initial cash must match the existing portfolio",
                    ));
                }
                let mut repository = TradingRepository::new(portfolio);
                for position in
                    read_records::<Position>(&tx, "SELECT record FROM trading_positions")?
                {
                    repository
                        .positions
                        .insert(position.symbol.clone(), position);
                }
                for order in read_records(&tx, "SELECT record FROM trading_orders")? {
                    repository.save_order(order);
                }
                for trade in read_records(&tx, "SELECT record FROM trading_lots")? {
                    repository.save_trade(trade);
                }
                (repository, revision)
            }
            Some(_) => return Err(storage_error("unsupported SQLite trading session format")),
            None => {
                let quote = TradingRepository::quote_position(&initial);
                tx.execute(
                    "INSERT INTO trading_portfolio VALUES (1, 1, 0, ?1)",
                    [encode(&initial)?],
                )
                .map_err(storage_error)?;
                save_position(&tx, &quote)?;
                (TradingRepository::new(initial), 0)
            }
        };
        tx.commit().map_err(storage_error)?;
        repository.sqlite = Some(Self {
            connection,
            revision,
        });
        Ok(repository)
    }

    pub(super) fn commit(
        &mut self,
        order: &Order,
        account: Option<AccountChanges<'_>>,
    ) -> Result<()> {
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| storage_error("SQLite session revision exhausted"))?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage_error)?;
        let updated = tx
            .execute(
                "UPDATE trading_portfolio SET revision = ?1 WHERE id = 1 AND revision = ?2",
                params![next, self.revision],
            )
            .map_err(storage_error)?;
        if updated != 1 {
            return Err(storage_error(
                "SQLite session changed since it was opened; reopen the session",
            ));
        }
        tx.execute(
            "INSERT INTO trading_orders (id, record) VALUES (?1, ?2)
             ON CONFLICT (id) DO UPDATE SET record = excluded.record",
            params![order.id.to_string(), encode(order)?],
        )
        .map_err(storage_error)?;
        if let Some((portfolio, positions, trades)) = account {
            tx.execute(
                "UPDATE trading_portfolio SET record = ?1 WHERE id = 1",
                [encode(portfolio)?],
            )
            .map_err(storage_error)?;
            for position in positions {
                save_position(&tx, position)?;
            }
            for lot in trades {
                tx.execute(
                    "INSERT INTO trading_lots (id, record) VALUES (?1, ?2)
                     ON CONFLICT (id) DO UPDATE SET record = excluded.record",
                    params![lot.opening_order_id.to_string(), encode(lot)?],
                )
                .map_err(storage_error)?;
            }
        }
        tx.commit().map_err(storage_error)?;
        self.revision = next;
        Ok(())
    }
}

fn save_position(tx: &Transaction<'_>, position: &Position) -> Result<()> {
    tx.execute(
        "INSERT INTO trading_positions (symbol, record) VALUES (?1, ?2)
         ON CONFLICT (symbol) DO UPDATE SET record = excluded.record",
        params![position.symbol, encode(position)?],
    )
    .map_err(storage_error)?;
    Ok(())
}

fn read_records<T: DeserializeOwned>(tx: &Transaction<'_>, sql: &str) -> Result<Vec<T>> {
    let mut stmt = tx.prepare(sql).map_err(storage_error)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage_error)?;
    rows.map(|row| decode(&row.map_err(storage_error)?))
        .collect()
}

fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(storage_error)
}

fn decode<T: DeserializeOwned>(record: &str) -> Result<T> {
    serde_json::from_str(record).map_err(storage_error)
}

fn storage_error(error: impl Display) -> BacktestError {
    BacktestError::TradingStorage(error.to_string())
}
