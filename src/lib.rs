//! Standalone Rust backtesting library for QuantRig.
//!
//! Use [`create_app`] to build an [`App`] and run a [`Study`](app::Study).
//! Implement [`Strategy`](strategies::Strategy) for custom signals, or compose
//! indicators and rules with [`ConfluenceScoringStrategy`](strategies::ConfluenceScoringStrategy).

pub mod app;
pub mod domain;
pub mod infrastructure;
pub mod services;
pub mod strategies;

pub use app::{App, AppConfig, BacktestMode, TradingStorage, create_app};
