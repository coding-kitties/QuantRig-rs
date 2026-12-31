//! Shared backtesting contracts, market data, and errors.

pub mod backtesting;
pub mod data_provider;
pub mod market_data;
pub mod models;
pub mod repositories;

use std::{error::Error, fmt};

/// A failure while configuring or running a backtest.
#[derive(Debug, PartialEq, Eq)]
pub enum BacktestError {
    /// Invalid environment or run settings.
    Configuration(String),
    /// Resource admission failed or could not be verified.
    Resource(String),
    /// Backtest history or checkpoint I/O failed.
    BacktestStorage(String),
    /// Invalid configuration, market data, or strategy output, with a diagnostic.
    InvalidInput(&'static str),
    /// Data is unavailable for the requested universe or trading window.
    NoData,
    /// A batch strategy did not return one signal per input bar.
    SignalCount { expected: usize, actual: usize },
    /// An equity calculation was non-finite or an order quantity was invalid.
    InvalidAccountValue,
    /// A run's trade repository could not record or return fills.
    TradeStorage(String),
    /// A repository could not read or atomically persist its accounting state.
    TradingStorage(String),
    /// Historical market data could not be fetched or decoded.
    MarketData(String),
}

impl fmt::Display for BacktestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(message) => write!(f, "backtest configuration: {message}"),
            Self::Resource(message) => write!(f, "backtest resources: {message}"),
            Self::BacktestStorage(message) => write!(f, "backtest storage: {message}"),
            Self::InvalidInput(message) => f.write_str(message),
            Self::NoData => f.write_str("no bars in the backtest window"),
            Self::SignalCount { expected, actual } => {
                write!(f, "strategy returned {actual} signals for {expected} bars")
            }
            Self::InvalidAccountValue => f.write_str("account value cannot be represented"),
            Self::TradeStorage(message) => write!(f, "trade storage failed: {message}"),
            Self::TradingStorage(message) => write!(f, "trading storage failed: {message}"),
            Self::MarketData(message) => write!(f, "market data: {message}"),
        }
    }
}

impl Error for BacktestError {}

/// Result type shared by backtesting components.
pub type Result<T> = std::result::Result<T, BacktestError>;
