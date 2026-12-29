//! Built-in providers of historical price bars.

mod exchanges;
mod files;
mod http;

pub use crate::domain::market_data::{OhlcvBar, OhlcvDataProvider, Ticker, TickerSource};
pub use files::{
    BarFileFormat, CsvOhlcvDataProvider, InMemoryOhlcvDataProvider, UrlOhlcvDataProvider,
};
pub use http::{HttpTransport, UreqTransport};

use crate::domain::backtesting::{BacktestDateRange, DataProvider, Universe};
use crate::domain::data_provider::{DataSet, DataSource, DataType};
use crate::domain::models::Bar;
use crate::domain::{BacktestError, Result};

/// Historical ticker or custom observations bound to a single named dataset.
pub struct InMemoryDatasetProvider {
    identifier: String,
    data: DataSet,
}

impl InMemoryDatasetProvider {
    pub fn new(identifier: impl Into<String>, mut data: DataSet) -> Self {
        match &mut data {
            DataSet::Ohlcv(rows) => rows.sort_unstable_by_key(|b| b.timestamp),
            DataSet::Tickers(rows) => rows.sort_unstable_by_key(|t| t.timestamp),
            DataSet::Custom(rows) => rows.sort_by_key(|p| (p.available_at, p.timestamp)),
        }
        Self {
            identifier: identifier.into(),
            data,
        }
    }
}

impl crate::domain::data_provider::DataProvider for InMemoryDatasetProvider {
    fn has_data(&self, source: &DataSource) -> bool {
        source.identifier == self.identifier
            && matches!(
                (&self.data, source.data_type),
                (DataSet::Ohlcv(_), DataType::Ohlcv(_))
                    | (DataSet::Tickers(_), DataType::Ticker)
                    | (DataSet::Custom(_), DataType::Custom)
            )
    }

    fn get_data(&self, source: &DataSource, range: BacktestDateRange) -> Result<DataSet> {
        if !self.has_data(source) {
            return Err(BacktestError::NoData);
        }
        Ok(match &self.data {
            DataSet::Ohlcv(rows) => DataSet::Ohlcv(indexed_range(rows, range, |b| b.timestamp)),
            DataSet::Tickers(rows) => DataSet::Tickers(indexed_range(rows, range, |t| t.timestamp)),
            DataSet::Custom(rows) => {
                DataSet::Custom(indexed_range(rows, range, |p| p.available_at))
            }
        })
    }
}

fn indexed_range<T: Clone>(
    rows: &[T],
    range: BacktestDateRange,
    time: impl Fn(&T) -> i64,
) -> Vec<T> {
    let start = rows.partition_point(|row| time(row) < range.start());
    let end = rows.partition_point(|row| time(row) <= range.end());
    rows[start..end].to_vec()
}

fn data_error(message: impl Into<String>) -> BacktestError {
    BacktestError::MarketData(message.into())
}

/// Serves one universe from borrowed bars without copying or loading data.
///
/// Requests must match all three universe identifiers. Bars after the
/// requested range are excluded, but earlier bars are preserved for warm-up.
pub struct InMemoryDataProvider<'a> {
    universe: &'a Universe,
    bars: &'a [Bar],
}

impl<'a> InMemoryDataProvider<'a> {
    /// Creates a provider for `universe` backed by `bars`.
    ///
    /// Bars must have strictly increasing timestamps; requests validate this
    /// ordering rather than sorting the slice.
    pub fn new(universe: &'a Universe, bars: &'a [Bar]) -> Self {
        Self { universe, bars }
    }
}

impl DataProvider for InMemoryDataProvider<'_> {
    fn bars(&self, universe: &Universe, range: BacktestDateRange) -> Result<&[Bar]> {
        if self.universe.market != universe.market
            || self.universe.symbol != universe.symbol
            || self.universe.trading_symbol != universe.trading_symbol
        {
            return Err(BacktestError::NoData);
        }
        if self
            .bars
            .windows(2)
            .any(|w| w[0].timestamp >= w[1].timestamp)
        {
            return Err(BacktestError::InvalidInput(
                "bars must have strictly increasing timestamps",
            ));
        }
        Ok(&self.bars[..self
            .bars
            .partition_point(|bar| bar.timestamp <= range.end())])
    }
}
pub use exchanges::{BarInterval, BarVendor, CoinbaseTickerSource, VendorOhlcvDataProvider};
