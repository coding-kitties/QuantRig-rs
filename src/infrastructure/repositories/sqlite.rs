use crate::domain::{BacktestError, Result};
use serde::Serialize;
use std::fmt::Display;

pub(super) fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(storage_error)
}

pub(super) fn storage_error(error: impl Display) -> BacktestError {
    BacktestError::TradingStorage(error.to_string())
}
