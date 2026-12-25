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
use crate::domain::models::Bar;
use crate::domain::{BacktestError, Result};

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
