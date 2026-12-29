//! Contracts for loading historical market data.

use super::Result;
use super::backtesting::{BacktestDateRange, Universe};
use super::models::Bar;

/// One candle with open, high, low, close, and traded volume.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OhlcvBar {
    /// Candle timestamp in UTC Unix seconds.
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl From<OhlcvBar> for Bar {
    fn from(bar: OhlcvBar) -> Self {
        Self {
            timestamp: bar.timestamp,
            high: bar.high,
            low: bar.low,
            close: bar.close,
        }
    }
}

/// Generic contract for local, remote-file, and market API providers.
pub trait OhlcvDataProvider {
    /// File and in-memory sources may rely on the source declaration for cadence.
    fn time_frame(&self) -> Option<super::models::TimeFrame> {
        None
    }

    /// Loads bars for `universe` within the inclusive `range`.
    ///
    /// Results may be unordered; the preparation service sorts and validates them.
    /// A source returns an error on failed requests or malformed input.
    fn load_ohlcv(&self, universe: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>>;
}

impl<P: OhlcvDataProvider + ?Sized> OhlcvDataProvider for Box<P> {
    fn time_frame(&self) -> Option<super::models::TimeFrame> {
        self.as_ref().time_frame()
    }

    fn load_ohlcv(&self, universe: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        self.as_ref().load_ohlcv(universe, range)
    }
}

/// A quote snapshot with prices denominated in the universe's quote currency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ticker {
    /// Observation time in UTC Unix seconds.
    pub timestamp: i64,
    pub bid: f64,
    pub ask: f64,
    pub last: f64,
}

/// Fetches the latest ticker for a universe.
pub trait TickerSource {
    /// Returns the most recent quote or a transport or decoding error.
    fn ticker(&self, universe: &Universe) -> Result<Ticker>;
}
