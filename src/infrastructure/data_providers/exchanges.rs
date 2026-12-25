use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use url::Url;

use super::files::number;
use super::{HttpTransport, UreqTransport, data_error};
use crate::domain::Result;
use crate::domain::backtesting::{BacktestDateRange, Universe};
use crate::domain::market_data::{OhlcvBar, OhlcvDataProvider, Ticker, TickerSource};

/// Candle interval requested from a historical market-data vendor.
#[derive(Clone, Copy, Debug)]
pub enum BarInterval {
    Minute,
    FiveMinutes,
    FifteenMinutes,
    ThirtyMinutes,
    Hour,
    SixHours,
    Day,
    Week,
    Month,
}

/// Historical REST APIs available without a Python or CCXT runtime.
pub enum BarVendor {
    /// Public Coinbase Exchange candles, using `Universe`'s base and quote symbols.
    Coinbase,
    /// Yahoo Finance chart data, using an explicit Yahoo ticker such as `BTC-EUR`.
    Yahoo { ticker: String },
}

/// Loads historical candles through a vendor REST API.
pub struct VendorOhlcvDataProvider<T = UreqTransport> {
    vendor: BarVendor,
    interval: BarInterval,
    transport: T,
}

impl VendorOhlcvDataProvider {
    /// Creates a source using the default HTTP transport.
    pub fn new(vendor: BarVendor, interval: BarInterval) -> Self {
        Self::with_transport(vendor, interval, UreqTransport::default())
    }
}

impl<T: HttpTransport> VendorOhlcvDataProvider<T> {
    /// Creates a source with a caller-supplied `transport`.
    pub fn with_transport(vendor: BarVendor, interval: BarInterval, transport: T) -> Self {
        Self {
            vendor,
            interval,
            transport,
        }
    }

    fn fetch(&self, url: &Url, headers: &[(&str, &str)]) -> Result<Value> {
        let bytes = self.transport.get(url.as_str(), headers)?;
        serde_json::from_slice(&bytes)
            .map_err(|error| data_error(format!("invalid vendor JSON: {error}")))
    }

    fn coinbase(&self, universe: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        let seconds = match self.interval {
            BarInterval::Minute => 60,
            BarInterval::FiveMinutes => 300,
            BarInterval::FifteenMinutes => 900,
            BarInterval::Hour => 3_600,
            BarInterval::SixHours => 21_600,
            BarInterval::Day => 86_400,
            _ => return Err(data_error("interval not supported by Coinbase Exchange")),
        };
        let product = format!("{}-{}", universe.symbol, universe.trading_symbol);
        let base = endpoint(
            "https://api.exchange.coinbase.com",
            &["products", &product, "candles"],
        )?;
        let mut bars = Vec::new();
        let mut start = range.start();
        // Leave room for the API's inclusive endpoints within its 300-candle limit.
        while start <= range.end() {
            let end = start
                .saturating_add(seconds * 299)
                .min(range.end().saturating_add(1));
            let iso = |time| -> Result<String> {
                Ok(utc(time)?.to_rfc3339_opts(SecondsFormat::Secs, true))
            };
            let mut url = base.clone();
            url.query_pairs_mut()
                .append_pair("start", &iso(start)?)
                .append_pair("end", &iso(end)?)
                .append_pair("granularity", &seconds.to_string());
            let response = self.fetch(&url, &[])?;
            let rows = response
                .as_array()
                .ok_or_else(|| data_error("expected Coinbase candle rows"))?;
            for row in rows {
                let parse = || -> Option<OhlcvBar> {
                    Some(OhlcvBar {
                        timestamp: row.get(0)?.as_i64()?,
                        low: number(row.get(1)?)?,
                        high: number(row.get(2)?)?,
                        open: number(row.get(3)?)?,
                        close: number(row.get(4)?)?,
                        volume: number(row.get(5)?)?,
                    })
                };
                let bar = parse().ok_or_else(|| data_error("malformed Coinbase candle"))?;
                if (start..end).contains(&bar.timestamp) {
                    bars.push(bar);
                }
            }
            if end > range.end() {
                break;
            }
            if end == start {
                return Err(data_error("Coinbase range endpoint is out of bounds"));
            }
            start = end;
        }
        Ok(bars)
    }

    fn yahoo(&self, ticker: &str, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        let interval = match self.interval {
            BarInterval::Minute => "1m",
            BarInterval::FiveMinutes => "5m",
            BarInterval::FifteenMinutes => "15m",
            BarInterval::ThirtyMinutes => "30m",
            BarInterval::Hour => "1h",
            BarInterval::Day => "1d",
            BarInterval::Week => "1wk",
            BarInterval::Month => "1mo",
            _ => return Err(data_error("interval not supported by Yahoo Finance")),
        };
        let mut url = endpoint(
            "https://query1.finance.yahoo.com",
            &["v8", "finance", "chart", ticker],
        )?;
        url.query_pairs_mut()
            .append_pair("period1", &range.start().to_string())
            .append_pair("period2", &range.end().saturating_add(1).to_string())
            .append_pair("interval", interval);
        let response = self.fetch(&url, &[])?;
        let result = response
            .pointer("/chart/result/0")
            .ok_or_else(|| data_error("Yahoo Finance did not return a chart result"))?;
        let Some(times) = result.get("timestamp") else {
            return Ok(Vec::new());
        };
        let times = times
            .as_array()
            .ok_or_else(|| data_error("invalid Yahoo timestamps"))?;
        let field = |key| -> Result<&Vec<Value>> {
            result
                .pointer("/indicators/quote/0")
                .and_then(|quote| quote.get(key))
                .and_then(Value::as_array)
                .filter(|values| values.len() == times.len())
                .ok_or_else(|| data_error("Yahoo chart columns are missing or misaligned"))
        };
        let (high, low, close) = (field("high")?, field("low")?, field("close")?);
        let (open, volume) = (field("open")?, field("volume")?);
        let mut bars = Vec::new();
        for (index, time) in times.iter().enumerate() {
            if [open, high, low, close]
                .iter()
                .all(|values| values[index].is_null())
                && (volume[index].is_null() || volume[index].as_u64() == Some(0))
            {
                continue;
            }
            let parse = || -> Option<OhlcvBar> {
                Some(OhlcvBar {
                    timestamp: time.as_i64()?,
                    high: number(&high[index])?,
                    low: number(&low[index])?,
                    close: number(&close[index])?,
                    open: number(&open[index])?,
                    volume: number(&volume[index])?,
                })
            };
            bars.push(parse().ok_or_else(|| data_error("malformed Yahoo candle"))?);
        }
        Ok(bars)
    }
}

impl<T: HttpTransport> OhlcvDataProvider for VendorOhlcvDataProvider<T> {
    fn load_ohlcv(&self, universe: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        let mut bars = match &self.vendor {
            BarVendor::Coinbase => self.coinbase(universe, range),
            BarVendor::Yahoo { ticker } => self.yahoo(ticker, range),
        }?;
        bars.retain(|bar| (range.start()..=range.end()).contains(&bar.timestamp));
        Ok(bars)
    }
}

/// Public Coinbase Exchange ticker source for base/quote pairs.
#[derive(Default)]
pub struct CoinbaseTickerSource<T = UreqTransport>(T);

impl<T: HttpTransport> CoinbaseTickerSource<T> {
    /// Creates a ticker source with a caller-supplied `transport`.
    pub fn with_transport(transport: T) -> Self {
        Self(transport)
    }
}

impl<T: HttpTransport> TickerSource for CoinbaseTickerSource<T> {
    fn ticker(&self, universe: &Universe) -> Result<Ticker> {
        let product = format!("{}-{}", universe.symbol, universe.trading_symbol);
        let url = endpoint(
            "https://api.exchange.coinbase.com",
            &["products", &product, "ticker"],
        )?;
        let body = self.0.get(url.as_str(), &[])?;
        let row: Value = serde_json::from_slice(&body)
            .map_err(|e| data_error(format!("invalid Coinbase ticker JSON: {e}")))?;
        let parse = || -> Option<Ticker> {
            Some(Ticker {
                timestamp: super::files::timestamp(row.get("time")?.as_str()?)?,
                bid: number(row.get("bid")?)?,
                ask: number(row.get("ask")?)?,
                last: number(row.get("price")?)?,
            })
        };
        let ticker = parse().ok_or_else(|| data_error("malformed Coinbase ticker"))?;
        if [ticker.bid, ticker.ask, ticker.last]
            .into_iter()
            .any(|price| !price.is_finite() || price <= 0.0)
            || ticker.bid > ticker.ask
        {
            return Err(data_error("invalid Coinbase ticker prices"));
        }
        Ok(ticker)
    }
}
fn endpoint(base: &str, segments: &[&str]) -> Result<Url> {
    let mut url = Url::parse(base).map_err(|_| data_error("invalid vendor base URL"))?;
    url.path_segments_mut()
        .map_err(|_| data_error("invalid vendor URL path"))?
        .extend(segments.iter().copied());
    Ok(url)
}

fn utc(timestamp: i64) -> Result<DateTime<Utc>> {
    DateTime::from_timestamp(timestamp, 0).ok_or_else(|| data_error("timestamp out of range"))
}
