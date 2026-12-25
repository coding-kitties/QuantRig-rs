//! Storage bindings for standalone trading sessions.

use std::path::PathBuf;

use shaku::{Component, Interface};

use crate::domain::Result;
use crate::services::trading::TradingSession;

/// Selects the repository backend for standalone trading sessions, not backtests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TradingStorage {
    /// Creates or reopens one portfolio per SQLite file.
    Sqlite { path: PathBuf },
    /// Creates a fresh, nonpersistent portfolio for each session.
    InMemory,
}

impl Default for TradingStorage {
    fn default() -> Self {
        Self::Sqlite {
            path: PathBuf::from("trading.sqlite3"),
        }
    }
}

pub(super) trait TradingSessionFactory: Interface {
    fn create(&self, trading_symbol: &str, initial_cash: f64) -> Result<TradingSession>;
}

#[derive(Component)]
#[shaku(interface = TradingSessionFactory)]
pub(super) struct ConfiguredTradingSessions {
    #[shaku(default)]
    pub(super) storage: TradingStorage,
}

impl TradingSessionFactory for ConfiguredTradingSessions {
    fn create(&self, trading_symbol: &str, initial_cash: f64) -> Result<TradingSession> {
        match &self.storage {
            TradingStorage::Sqlite { path } => {
                TradingSession::open_sqlite(path, trading_symbol, initial_cash)
            }
            TradingStorage::InMemory => TradingSession::new(trading_symbol, initial_cash),
        }
    }
}
