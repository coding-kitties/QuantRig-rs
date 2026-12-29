use std::collections::HashMap;

use super::{DataProviderService, PreparedMarketData};
use crate::domain::backtesting::{BacktestDateRange, Universe};
use crate::domain::data_provider::{
    DataProvider, DataSet, DataSource, DataType, OhlcvDataProvider, TimeFrame,
};
use crate::domain::{BacktestError, Result};

enum Adapter<'a> {
    Candles(Box<dyn OhlcvDataProvider + 'a>),
    Dataset(Box<dyn DataProvider + 'a>),
}

struct Registration<'a> {
    priority: i32,
    order: usize,
    adapter: Adapter<'a>,
}

/// Mutable registrations are separate from the immutable routing plan for a run.
#[derive(Default)]
pub struct DataProviderIndex<'a> {
    providers: HashMap<String, Registration<'a>>,
}

impl<'a> DataProviderIndex<'a> {
    /// A file or vendor adapter is explicitly addressed by provider ID or source ID.
    pub fn register(
        &mut self,
        id: impl Into<String>,
        provider: impl OhlcvDataProvider + 'a,
    ) -> Result<()> {
        self.insert(id.into(), 0, Adapter::Candles(Box::new(provider)))
    }

    /// Lower priority numbers win. Ties preserve registration order.
    pub fn add(
        &mut self,
        id: impl Into<String>,
        priority: i32,
        provider: impl DataProvider + 'a,
    ) -> Result<()> {
        self.insert(id.into(), priority, Adapter::Dataset(Box::new(provider)))
    }

    fn insert(&mut self, id: String, priority: i32, adapter: Adapter<'a>) -> Result<()> {
        if id.trim().is_empty() || self.providers.contains_key(&id) {
            return Err(BacktestError::InvalidInput(
                "provider ID must be nonblank and unique",
            ));
        }
        self.providers.insert(
            id,
            Registration {
                priority,
                order: self.providers.len(),
                adapter,
            },
        );
        Ok(())
    }

    pub fn reset(&mut self) {
        self.providers.clear();
    }

    pub(crate) fn has_default(&self) -> bool {
        matches!(
            self.providers.get("default").map(|r| &r.adapter),
            Some(Adapter::Candles(_))
        )
    }

    pub(crate) fn has_provider(&self, id: &str) -> bool {
        self.providers.contains_key(id)
    }

    pub fn prepare(
        &self,
        id: &str,
        universe: &Universe,
        range: BacktestDateRange,
    ) -> Result<PreparedMarketData> {
        match self.providers.get(id).map(|r| &r.adapter) {
            Some(Adapter::Candles(provider)) => {
                DataProviderService::prepare(provider.as_ref(), universe, range)
            }
            _ => Err(BacktestError::MarketData(format!(
                "unknown OHLCV provider {id:?}"
            ))),
        }
    }

    /// Match once per distinct source, never during the simulation loop.
    pub fn index_data_providers(&self, sources: &[DataSource]) -> Result<IndexedProviders<'_>> {
        let mut index = IndexedProviders::default();
        for source in sources {
            if source.identifier.trim().is_empty() {
                return Err(BacktestError::InvalidInput("empty data source identifier"));
            }
            if let Some(existing) = index.get(&source.identifier) {
                if existing != source {
                    return Err(BacktestError::MarketData(format!(
                        "conflicting source {:?}",
                        source.identifier
                    )));
                }
                continue;
            }
            let matches = |id: &str, entry: &Registration<'_>| match &entry.adapter {
                Adapter::Candles(provider) => {
                    source.time_frame().is_some()
                        && provider
                            .time_frame()
                            .is_none_or(|f| Some(f) == source.time_frame())
                        && (source.data_provider_identifier.is_some() || source.identifier == id)
                }
                Adapter::Dataset(provider) => provider.has_data(source),
            };
            let selected = if let Some(id) = &source.data_provider_identifier {
                self.providers
                    .get_key_value(id)
                    .filter(|(id, entry)| matches(id, entry))
            } else {
                self.providers
                    .iter()
                    .filter(|(id, entry)| matches(id, entry))
                    .min_by_key(|(_, entry)| (entry.priority, entry.order))
            };
            let Some((id, entry)) = selected else {
                return Err(BacktestError::MarketData(format!(
                    "no matching provider for {:?}",
                    source.identifier
                )));
            };
            index.insert(source.clone(), id, &entry.adapter);
        }
        Ok(index)
    }
}

#[derive(Hash, Eq, PartialEq)]
struct Route {
    market: Option<String>,
    symbol: String,
    quote: String,
    frame: Option<TimeFrame>,
}

impl Route {
    fn new(symbol: &str, quote: &str, market: Option<&str>, frame: Option<TimeFrame>) -> Self {
        Self {
            market: market.map(str::to_ascii_uppercase),
            symbol: symbol.to_ascii_uppercase(),
            quote: quote.to_ascii_uppercase(),
            frame,
        }
    }
}

/// Exact and finest-resolution routes include the quote currency to avoid cross-pair reads.
#[derive(Default)]
pub struct IndexedProviders<'a> {
    bindings: HashMap<String, (DataSource, &'a str, &'a Adapter<'a>)>,
    candles: HashMap<Route, String>,
    tickers: HashMap<Route, String>,
}

impl<'a> IndexedProviders<'a> {
    fn insert(&mut self, source: DataSource, provider_id: &'a str, adapter: &'a Adapter<'a>) {
        let u = &source.universe;
        let id = &source.identifier;
        match source.data_type {
            DataType::Ohlcv(frame) => {
                for market in [Some(u.market.as_str()), None] {
                    for interval in [Some(frame), None] {
                        let key = Route::new(&u.symbol, &u.trading_symbol, market, interval);
                        if self
                            .candles
                            .get(&key)
                            .is_none_or(|old| self.bindings[old].0.time_frame() > Some(frame))
                        {
                            self.candles.insert(key, id.clone());
                        }
                    }
                }
            }
            DataType::Ticker => {
                self.tickers
                    .entry(Route::new(
                        &u.symbol,
                        &u.trading_symbol,
                        Some(&u.market),
                        None,
                    ))
                    .or_insert_with(|| id.clone());
            }
            DataType::Custom => {}
        }
        self.bindings
            .insert(id.clone(), (source, provider_id, adapter));
    }

    pub fn get(&self, id: &str) -> Option<&DataSource> {
        self.bindings.get(id).map(|b| &b.0)
    }
    pub fn provider_id(&self, id: &str) -> Option<&str> {
        self.bindings.get(id).map(|b| b.1)
    }
    pub fn get_all(&self) -> impl Iterator<Item = &DataSource> {
        self.bindings.values().map(|b| &b.0)
    }

    pub fn ohlcv(
        &self,
        symbol: &str,
        quote: &str,
        market: Option<&str>,
        frame: Option<TimeFrame>,
    ) -> Option<&DataSource> {
        self.get(
            self.candles
                .get(&Route::new(symbol, quote, market, frame))?,
        )
    }

    pub fn ticker(&self, universe: &Universe) -> Option<&DataSource> {
        self.get(self.tickers.get(&Route::new(
            &universe.symbol,
            &universe.trading_symbol,
            Some(&universe.market),
            None,
        ))?)
    }

    pub fn get_data(&self, id: &str, range: BacktestDateRange) -> Result<DataSet> {
        let (source, _, adapter) = self
            .bindings
            .get(id)
            .ok_or_else(|| BacktestError::MarketData(format!("unknown data source {id:?}")))?;
        match adapter {
            Adapter::Candles(provider) => provider
                .load_ohlcv(&source.universe, range)
                .map(DataSet::Ohlcv),
            Adapter::Dataset(provider) => provider.get_data(source, range),
        }
    }
}
