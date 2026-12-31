use std::collections::HashMap;
use std::mem::size_of_val;
use std::sync::Arc;

use super::prepared::History;
use super::{DataProviderIndex, DataProviderService, PreparedData};
use crate::domain::backtesting::{BacktestDateRange, Universe};
use crate::domain::models::DataSource;
use crate::domain::{BacktestError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreparedMarketDataStats {
    pub hits: usize,
    pub misses: usize,
    pub builds: usize,
    pub evictions: usize,
    pub admission_rejections: usize,
    pub resident_bytes: usize,
    pub entries: usize,
}

struct Entry {
    history: Arc<History>,
    bytes: usize,
    last_read: usize,
}

/// An immutable provider catalog scopes cache keys. Drop the context to refresh
/// remote inputs; eviction never invalidates a strategy's borrowed history.
pub struct PreparedMarketDataContext<'a> {
    pub(crate) fill_missing_data: bool,
    providers: &'a DataProviderIndex<'a>,
    entries: HashMap<(DataSource, i64, i64), Entry>,
    max_bytes: usize,
    stats: PreparedMarketDataStats,
}

impl<'a> PreparedMarketDataContext<'a> {
    pub fn new(providers: &'a DataProviderIndex<'a>, max_bytes: usize) -> Result<Self> {
        if max_bytes == 0 {
            return Err(BacktestError::InvalidInput(
                "cache byte budget must be positive",
            ));
        }
        Ok(Self {
            fill_missing_data: false,
            providers,
            max_bytes,
            entries: HashMap::new(),
            stats: PreparedMarketDataStats::default(),
        })
    }

    pub fn prepare(
        &mut self,
        sources: &[DataSource],
        range: BacktestDateRange,
    ) -> Result<PreparedData> {
        let index = self.providers.index_data_providers(sources)?;
        DataProviderService::prepare_inputs(&index, range, Some(self))
    }

    pub fn stats(&self) -> PreparedMarketDataStats {
        PreparedMarketDataStats {
            entries: self.entries.len(),
            ..self.stats
        }
    }

    /// Resolve execution independently for each strategy so that adding another
    /// strategy to a batch cannot change its candle resolution or visible inputs.
    pub(crate) fn prepare_strategy(
        &mut self,
        sources: &[DataSource],
        range: BacktestDateRange,
        universe: &Universe,
        execution: Option<&DataSource>,
    ) -> Result<(PreparedData, Option<String>)> {
        let mut bound;
        let sources = if let Some(source) = execution.filter(|s| {
            s.data_provider_identifier.is_none()
                && self.providers.has_default()
                && !self.providers.has_provider(&s.identifier)
        }) {
            bound = sources.to_vec();
            for entry in bound.iter_mut().filter(|s| *s == source) {
                entry.data_provider_identifier = Some("default".into());
            }
            &bound
        } else {
            sources
        };
        let index = self.providers.index_data_providers(sources)?;
        let selected = execution.or_else(|| {
            if self.providers.has_default() {
                return None;
            }
            index.ohlcv(
                &universe.symbol,
                &universe.trading_symbol,
                Some(&universe.market),
                None,
            )
        });
        if selected.is_some_and(|source| source.universe != *universe) {
            return Err(BacktestError::InvalidInput(
                "execution source must match the study universe",
            ));
        }
        if selected.is_none() && !self.providers.has_default() {
            return Err(BacktestError::InvalidInput(
                "register a backtest data provider with App::add_data_provider",
            ));
        }
        let inputs = DataProviderService::prepare_inputs(&index, range, Some(self))?;
        Ok((inputs, selected.map(|s| s.identifier.clone())))
    }

    pub(super) fn get_or_load(
        &mut self,
        source: &DataSource,
        range: BacktestDateRange,
        load: impl FnOnce() -> Result<Arc<History>>,
    ) -> Result<Arc<History>> {
        let key = (source.clone(), range.start(), range.end());
        let last_read = self.stats.hits + self.stats.misses;
        if let Some(entry) = self.entries.get_mut(&key) {
            self.stats.hits += 1;
            entry.last_read = last_read;
            return Ok(entry.history.clone());
        }
        self.stats.misses += 1;
        let history = load()?;
        self.stats.builds += 1;
        let bytes = history.payload_bytes();
        if bytes > self.max_bytes {
            self.stats.admission_rejections += 1;
            return Ok(history);
        }
        while self.stats.resident_bytes > self.max_bytes - bytes {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, value)| value.last_read)
                .expect("positive resident bytes require an entry")
                .0
                .clone();
            self.stats.resident_bytes -= self
                .entries
                .remove(&oldest)
                .expect("entry is indexed")
                .bytes;
            self.stats.evictions += 1;
        }
        self.stats.resident_bytes += bytes;
        self.entries.insert(
            key,
            Entry {
                history: history.clone(),
                bytes,
                last_read,
            },
        );
        Ok(history)
    }
}

impl History {
    /// Estimate retained payloads, excluding map overhead and external owners.
    fn payload_bytes(&self) -> usize {
        match self {
            Self::Candles(data, _) => {
                size_of_val(data.history()) + size_of_val(data.ohlcv_history())
            }
            Self::Tickers(rows) => size_of_val(rows.as_slice()),
            Self::Custom(rows) => {
                size_of_val(rows.as_slice())
                    + rows
                        .iter()
                        .map(|p| p.value.to_string().len())
                        .sum::<usize>()
            }
        }
    }
}
