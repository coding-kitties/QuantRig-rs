//! Storage selection for the app's portfolio services.

use std::path::PathBuf;

/// Selects the repository backend for standalone portfolios, not backtests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TradingStorage {
    /// Persist multiple portfolios in a SQLite file.
    Sqlite { path: PathBuf },
    /// Share nonpersistent repositories for the lifetime of the app.
    InMemory,
}

impl Default for TradingStorage {
    fn default() -> Self {
        Self::Sqlite {
            path: PathBuf::from("trading.sqlite3"),
        }
    }
}
