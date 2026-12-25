//! Loads and prepares reusable historical market data for backtests.

use std::collections::BTreeMap;

use crate::domain::backtesting::{BacktestDateRange, DataProvider, Universe};
use crate::domain::market_data::{OhlcvBar, OhlcvDataProvider, Ticker};
use crate::domain::models::Bar;
use crate::domain::{BacktestError, Result};

/// Loads and validates historical bars without coupling the engine to I/O.
pub struct DataProviderService;

/// Register named sources when several datasets are used by one application.
#[derive(Default)]
pub struct DataProviderIndex<'a> {
    sources: BTreeMap<String, Box<dyn OhlcvDataProvider + 'a>>,
}

impl<'a> DataProviderIndex<'a> {
    /// Registers a source under `id`. Empty and duplicate IDs are rejected.
    pub fn register(
        &mut self,
        id: impl Into<String>,
        source: impl OhlcvDataProvider + 'a,
    ) -> Result<()> {
        let id = id.into();
        if id.trim().is_empty() || self.sources.contains_key(&id) {
            return Err(BacktestError::InvalidInput(
                "market data source ID must be nonblank and unique",
            ));
        }
        self.sources.insert(id, Box::new(source));
        Ok(())
    }

    /// Prepares a dataset from a registered source, or reports an unknown `id`.
    pub fn prepare(
        &self,
        id: &str,
        universe: &Universe,
        range: BacktestDateRange,
    ) -> Result<PreparedMarketData> {
        let source = self.sources.get(id).ok_or_else(|| {
            BacktestError::MarketData(format!("unknown market data source {id:?}"))
        })?;
        DataProviderService::prepare(source.as_ref(), universe, range)
    }
}

impl DataProviderService {
    /// Loads `source` once for `universe` and `range`. Choose a start earlier
    /// than the study window to include indicator warm-up.
    ///
    /// Returns a provider that can be reused across strategies. Empty data,
    /// duplicate timestamps, invalid prices, and source errors are reported.
    pub fn prepare(
        source: &dyn OhlcvDataProvider,
        universe: &Universe,
        range: BacktestDateRange,
    ) -> Result<PreparedMarketData> {
        let mut bars = source.load_ohlcv(universe, range)?;
        bars.retain(|bar| (range.start()..=range.end()).contains(&bar.timestamp));
        if bars.is_empty() {
            return Err(BacktestError::NoData);
        }
        bars.sort_unstable_by_key(|bar| bar.timestamp);
        if let Some(window) = bars.windows(2).find(|w| w[0].timestamp == w[1].timestamp) {
            return Err(BacktestError::MarketData(format!(
                "duplicate bar at timestamp {}",
                window[0].timestamp
            )));
        }
        if let Some(bar) = bars.iter().find(|bar| {
            !bar.low.is_finite()
                || !bar.high.is_finite()
                || !bar.open.is_finite()
                || !bar.close.is_finite()
                || !bar.volume.is_finite()
                || bar.volume < 0.0
                || bar.low <= 0.0
                || bar.low > bar.open
                || bar.open > bar.high
                || bar.low > bar.close
                || bar.close > bar.high
        }) {
            return Err(BacktestError::MarketData(format!(
                "invalid OHLCV values at timestamp {}",
                bar.timestamp
            )));
        }
        Ok(PreparedMarketData {
            market: universe.market.clone(),
            symbol: universe.symbol.clone(),
            trading_symbol: universe.trading_symbol.clone(),
            range,
            bars: bars.iter().copied().map(Bar::from).collect(),
            ohlcv: bars,
        })
    }
}

/// Owned, validated bar history for one universe and fetch range.
pub struct PreparedMarketData {
    market: String,
    symbol: String,
    trading_symbol: String,
    range: BacktestDateRange,
    bars: Vec<Bar>,
    ohlcv: Vec<OhlcvBar>,
}

impl PreparedMarketData {
    /// Returns all prepared bars, including any warm-up history.
    pub fn history(&self) -> &[Bar] {
        &self.bars
    }

    /// Returns all prepared candles, including original open and volume values.
    pub fn ohlcv_history(&self) -> &[OhlcvBar] {
        &self.ohlcv
    }

    /// Returns a synthetic historical ticker from the latest close at or before
    /// `timestamp`. The close supplies the bid, ask, and last; no spread is inferred.
    pub fn ticker_at(&self, timestamp: i64) -> Result<Ticker> {
        if !(self.range.start()..=self.range.end()).contains(&timestamp) {
            return Err(BacktestError::MarketData(
                "ticker timestamp falls outside the prepared fetch range".into(),
            ));
        }
        let index = self.bars.partition_point(|bar| bar.timestamp <= timestamp);
        let bar = index
            .checked_sub(1)
            .map(|index| self.bars[index])
            .ok_or(BacktestError::NoData)?;
        Ok(Ticker {
            timestamp: bar.timestamp,
            bid: bar.close,
            ask: bar.close,
            last: bar.close,
        })
    }
}

impl DataProvider for PreparedMarketData {
    fn bars(&self, universe: &Universe, range: BacktestDateRange) -> Result<&[Bar]> {
        if universe.market != self.market
            || universe.symbol != self.symbol
            || universe.trading_symbol != self.trading_symbol
        {
            return Err(BacktestError::NoData);
        }
        if range.start() < self.range.start() || range.end() > self.range.end() {
            return Err(BacktestError::MarketData(
                "study window falls outside the prepared fetch range".into(),
            ));
        }
        Ok(&self.bars[..self
            .bars
            .partition_point(|bar| bar.timestamp <= range.end())])
    }
}
