//! Historical data contracts. Live ticker reads are deliberately separate.

use super::Result;
use super::backtesting::BacktestDateRange;
pub use super::market_data::{OhlcvBar, OhlcvDataProvider, Ticker, TickerSource};
pub use super::models::{DataSource, DataType, MissingDataPolicy, TimeFrame};

/// Publication time determines when the observation becomes visible to a strategy.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomDataPoint {
    pub timestamp: i64,
    pub available_at: i64,
    pub value: serde_json::Value,
}

#[derive(Clone, Debug)]
pub enum DataSet {
    Ohlcv(Vec<OhlcvBar>),
    Tickers(Vec<Ticker>),
    Custom(Vec<CustomDataPoint>),
}

/// Providers advertise capabilities without I/O. Only the selected provider loads data.
pub trait DataProvider {
    fn has_data(&self, source: &DataSource) -> bool;
    fn get_data(&self, source: &DataSource, range: BacktestDateRange) -> Result<DataSet>;
}
