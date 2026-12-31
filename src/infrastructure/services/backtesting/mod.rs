//! Built-in backtest engines.

mod account;
mod rules;
mod simulation;

pub(crate) use crate::infrastructure::repositories::fill_repository::InMemoryFillRepository;
pub(crate) use simulation::{ExecutionTiming, run_simulation, simulate};
