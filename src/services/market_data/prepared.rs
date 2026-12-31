use super::{DataProviderService, IndexedProviders, PreparedMarketData, PreparedMarketDataContext};
use crate::domain::backtesting::{BacktestDateRange, Universe};
use crate::domain::data_provider::{
    CustomDataPoint, DataSet, DataSource, DataType, MissingDataPolicy, OhlcvBar, Ticker, TimeFrame,
};
use crate::domain::{BacktestError, Result};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) enum History {
    Candles(PreparedMarketData, TimeFrame),
    Tickers(Vec<Ticker>),
    Custom(Vec<CustomDataPoint>),
}

/// Run-local snapshot of all distinct inputs. No provider calls occur during reads.
pub struct PreparedData {
    histories: HashMap<String, (Arc<History>, usize)>,
    quotes: HashMap<Universe, String>,
    end: i64,
}

impl DataProviderService {
    pub fn prepare_backtest_data(
        index: &IndexedProviders<'_>,
        range: BacktestDateRange,
    ) -> Result<PreparedData> {
        Self::prepare_inputs(index, range, None)
    }

    pub(super) fn prepare_inputs(
        index: &IndexedProviders<'_>,
        range: BacktestDateRange,
        mut cache: Option<&mut PreparedMarketDataContext<'_>>,
    ) -> Result<PreparedData> {
        let mut histories = HashMap::new();
        let mut quotes = HashMap::new();
        for source in index.get_all() {
            let u = &source.universe;
            if let Some(quote) = index
                .ticker(u)
                .or_else(|| index.ohlcv(&u.symbol, &u.trading_symbol, Some(&u.market), None))
            {
                quotes.insert(u.clone(), quote.identifier.clone());
            }
            let fill = cache.as_ref().is_some_and(|c| c.fill_missing_data);
            let load = || Self::load_history(index, range, source, fill).map(Arc::new);
            let history = match &mut cache {
                Some(context) => context.get_or_load(source, range, load)?,
                None => load()?,
            };
            histories.insert(source.identifier.clone(), (history, source.warmup_window));
        }
        Ok(PreparedData {
            histories,
            quotes,
            end: range.end(),
        })
    }

    fn load_history(
        index: &IndexedProviders<'_>,
        range: BacktestDateRange,
        source: &DataSource,
        fill: bool,
    ) -> Result<History> {
        let fetch = source.fetch_range(range)?;
        let bounds = fetch.start()..=fetch.end();
        let history = match (source.data_type, index.get_data(&source.identifier, fetch)?) {
            (DataType::Ohlcv(frame), DataSet::Ohlcv(rows)) => {
                let mut data = Self::validate(rows, &source.universe, fetch)?;
                if source.missing_data_policy == MissingDataPolicy::Reject {
                    let step = frame.seconds();
                    let mut expected = fetch.start();
                    for row in &data.ohlcv {
                        if row.timestamp != expected {
                            return Err(gap(source, expected));
                        }
                        let Some(next) = expected.checked_add(step) else {
                            break;
                        };
                        expected = next;
                    }
                    if expected
                        .checked_add(step)
                        .is_some_and(|close| close <= fetch.end())
                    {
                        return Err(gap(source, expected));
                    }
                }
                if fill && source.missing_data_policy == MissingDataPolicy::Allow {
                    fill_gaps(&mut data, frame.seconds())?;
                }
                data.indexed = true;
                // Vendor candles are open-stamped. Only the engine's projection uses close time.
                data.bars.retain_mut(|bar| {
                    let Some(close) = bar.timestamp.checked_add(frame.seconds()) else {
                        return false;
                    };
                    bar.timestamp = close;
                    close <= fetch.end()
                });
                History::Candles(data, frame)
            }
            (DataType::Ticker, DataSet::Tickers(mut rows)) => {
                rows.retain(|t| bounds.contains(&t.timestamp));
                rows.sort_unstable_by_key(|t| t.timestamp);
                if rows.windows(2).any(|w| w[0].timestamp == w[1].timestamp)
                    || rows.iter().any(|t| {
                        t.bid > t.ask
                            || [t.bid, t.ask, t.last]
                                .iter()
                                .any(|p| !p.is_finite() || *p <= 0.0)
                    })
                {
                    return Err(BacktestError::MarketData(format!(
                        "invalid or duplicate ticker for {}",
                        source.identifier
                    )));
                }
                if rows.is_empty() {
                    return Err(BacktestError::NoData);
                }
                History::Tickers(rows)
            }
            (DataType::Custom, DataSet::Custom(mut rows)) => {
                rows.retain(|p| bounds.contains(&p.available_at));
                rows.sort_by_key(|p| (p.available_at, p.timestamp));
                if rows.is_empty() {
                    return Err(BacktestError::NoData);
                }
                History::Custom(rows)
            }
            _ => {
                return Err(BacktestError::MarketData(format!(
                    "wrong dataset type for {}",
                    source.identifier
                )));
            }
        };
        Ok(history)
    }
}

/// Never backfill from a future observation or extrapolate beyond the last candle.
fn fill_gaps(data: &mut PreparedMarketData, step: i64) -> Result<()> {
    if !data
        .ohlcv
        .windows(2)
        .any(|w| w[1].timestamp.abs_diff(w[0].timestamp) > step as u64)
    {
        return Ok(());
    }
    let original = std::mem::take(&mut data.ohlcv);
    for row in original {
        if let Some(prev) = data.ohlcv.last().copied() {
            let delta = row.timestamp.abs_diff(prev.timestamp);
            if delta % step as u64 != 0 {
                return Err(BacktestError::MarketData(
                    "irregular candle grid cannot be filled".into(),
                ));
            }
            let missing = usize::try_from(delta / step as u64 - 1)
                .map_err(|_| BacktestError::InvalidAccountValue)?;
            data.ohlcv
                .try_reserve(missing)
                .map_err(|e| BacktestError::Resource(e.to_string()))?;
            for offset in 1..=missing {
                data.ohlcv.push(OhlcvBar {
                    timestamp: prev.timestamp + offset as i64 * step,
                    open: prev.close,
                    high: prev.close,
                    low: prev.close,
                    close: prev.close,
                    volume: 0.0,
                });
            }
        }
        data.ohlcv.push(row);
    }
    data.bars = data.ohlcv.iter().copied().map(Into::into).collect();
    Ok(())
}

fn gap(source: &DataSource, timestamp: i64) -> BacktestError {
    BacktestError::MarketData(format!(
        "missing candle for {} at {timestamp}",
        source.identifier
    ))
}

impl PreparedData {
    /// Include secondary series and publication times, independent of map iteration order.
    pub(crate) fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut entries: Vec<_> = self.histories.iter().collect();
        entries.sort_unstable_by_key(|(id, _)| *id);
        for (id, (history, window)) in entries {
            hash.update(format!("{id:?}:{window}:"));
            match history.as_ref() {
                History::Candles(data, frame) => {
                    hash.update(frame.seconds().to_le_bytes());
                    for c in &data.ohlcv {
                        hash.update(c.timestamp.to_le_bytes());
                        for value in [c.open, c.high, c.low, c.close, c.volume] {
                            hash.update(value.to_le_bytes());
                        }
                    }
                }
                History::Tickers(rows) => {
                    hash.update(b"tickers");
                    for row in rows {
                        hash.update(row.timestamp.to_le_bytes());
                        for value in [row.bid, row.ask, row.last] {
                            hash.update(value.to_le_bytes());
                        }
                    }
                }
                History::Custom(rows) => {
                    hash.update(b"custom");
                    for row in rows {
                        hash.update(format!("{row:?}"));
                    }
                }
            }
        }
        format!("{:x}", hash.finalize())
    }

    /// A bounded view can be narrowed, never advanced beyond its original decision time.
    pub fn at(&self, timestamp: i64) -> StrategyData<'_> {
        StrategyData {
            data: self,
            cutoff: timestamp.min(self.end),
        }
    }

    pub fn execution_data(&self, id: &str) -> Result<&PreparedMarketData> {
        match self.histories.get(id).map(|(h, _)| h.as_ref()) {
            Some(History::Candles(data, _)) => Ok(data),
            _ => Err(BacktestError::MarketData(format!(
                "not an OHLCV source: {id}"
            ))),
        }
    }
}

/// Borrowed time-indexed strategy inputs. A lookup costs O(log n) and copies no history.
#[derive(Clone, Copy)]
pub struct StrategyData<'a> {
    data: &'a PreparedData,
    cutoff: i64,
}

impl<'a> StrategyData<'a> {
    pub fn at(self, timestamp: i64) -> Self {
        Self {
            cutoff: self.cutoff.min(timestamp),
            ..self
        }
    }

    fn history(self, id: &str) -> Result<(&'a History, usize)> {
        self.data
            .histories
            .get(id)
            .map(|(data, n)| (data.as_ref(), *n))
            .ok_or_else(|| BacktestError::MarketData(format!("unknown data source {id:?}")))
    }

    pub fn ohlcv(self, id: &str) -> Result<&'a [OhlcvBar]> {
        let (History::Candles(data, _), window) = self.history(id)? else {
            return Err(BacktestError::InvalidInput("expected OHLCV data"));
        };
        let end = data.bars.partition_point(|b| b.timestamp <= self.cutoff);
        Ok(tail(&data.ohlcv[..end], window))
    }

    pub fn custom(self, id: &str) -> Result<&'a [CustomDataPoint]> {
        let (History::Custom(rows), window) = self.history(id)? else {
            return Err(BacktestError::InvalidInput("expected custom data"));
        };
        let end = rows.partition_point(|p| p.available_at <= self.cutoff);
        Ok(tail(&rows[..end], window))
    }

    pub fn tickers(self, id: &str) -> Result<&'a [Ticker]> {
        let (History::Tickers(rows), window) = self.history(id)? else {
            return Err(BacktestError::InvalidInput("expected ticker data"));
        };
        let end = rows.partition_point(|t| t.timestamp <= self.cutoff);
        Ok(tail(&rows[..end], window))
    }

    /// Prefer actual quotes, otherwise derive a quote from the finest matching candles.
    pub fn ticker_for(self, universe: &Universe) -> Result<Ticker> {
        self.ticker(
            self.data
                .quotes
                .get(universe)
                .ok_or(BacktestError::NoData)?,
        )
    }

    /// For a still-open candle only the opening price is observable.
    pub fn ticker(self, id: &str) -> Result<Ticker> {
        match self.history(id)?.0 {
            History::Tickers(_) => self
                .tickers(id)?
                .last()
                .copied()
                .ok_or(BacktestError::NoData),
            History::Candles(data, frame) => {
                let end = data.ohlcv.partition_point(|b| b.timestamp <= self.cutoff);
                let bar = data.ohlcv[..end].last().ok_or(BacktestError::NoData)?;
                let closed = bar
                    .timestamp
                    .checked_add(frame.seconds())
                    .is_some_and(|t| t <= self.cutoff);
                let price = if closed { bar.close } else { bar.open };
                Ok(Ticker {
                    timestamp: bar.timestamp,
                    bid: price,
                    ask: price,
                    last: price,
                })
            }
            History::Custom(_) => Err(BacktestError::InvalidInput("expected ticker or OHLCV data")),
        }
    }
}

fn tail<T>(rows: &[T], window: usize) -> &[T] {
    if window == 0 {
        rows
    } else {
        &rows[rows.len().saturating_sub(window)..]
    }
}
