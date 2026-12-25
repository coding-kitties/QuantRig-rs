//! Built-in backtest engines.

mod event;
mod simulation;
mod vector;

pub(crate) use crate::infrastructure::repositories::trade_repository::InMemoryTradeRepository;
pub use event::EventBacktestEngine;
pub(crate) use simulation::{ExecutionTiming, run_simulation};
pub use vector::VectorBacktestEngine;
