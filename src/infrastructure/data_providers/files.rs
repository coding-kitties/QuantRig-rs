use std::{fs::File, io::Read, path::PathBuf};

use bytes::Bytes;
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::record::Field;
use serde_json::Value;

use super::{HttpTransport, UreqTransport, data_error};
use crate::domain::Result;
use crate::domain::backtesting::{BacktestDateRange, Universe};
use crate::domain::market_data::{OhlcvBar, OhlcvDataProvider};

/// A local CSV file containing a timestamp and OHLCV columns.
pub struct CsvOhlcvDataProvider(PathBuf);

impl CsvOhlcvDataProvider {
    /// Creates a source for `path`; the file is opened when loaded.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }
}

impl OhlcvDataProvider for CsvOhlcvDataProvider {
    fn load_ohlcv(&self, _: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        let file = File::open(&self.0)
            .map_err(|error| data_error(format!("opening {}: {error}", self.0.display())))?;
        Ok(within_range(csv_bars(file)?, range))
    }
}

/// Tabular format used by a remote bar source.
#[derive(Clone, Copy, Debug)]
pub enum BarFileFormat {
    Csv,
    Json,
    Parquet,
}

/// Downloads a CSV, JSON, or Parquet file containing bars for one universe.
pub struct UrlOhlcvDataProvider<T = UreqTransport> {
    url: String,
    format: BarFileFormat,
    transport: T,
}

impl UrlOhlcvDataProvider {
    /// Creates a source for `url` in `format` using the default HTTP transport.
    pub fn new(url: impl Into<String>, format: BarFileFormat) -> Self {
        Self::with_transport(url, format, UreqTransport::default())
    }
}

impl<T: HttpTransport> UrlOhlcvDataProvider<T> {
    /// Creates a source with a caller-supplied `transport`.
    pub fn with_transport(url: impl Into<String>, format: BarFileFormat, transport: T) -> Self {
        Self {
            url: url.into(),
            format,
            transport,
        }
    }
}

impl<T: HttpTransport> OhlcvDataProvider for UrlOhlcvDataProvider<T> {
    fn load_ohlcv(&self, _: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        let body = self.transport.get(&self.url, &[])?;
        let bars = match self.format {
            BarFileFormat::Csv => csv_bars(body.as_slice()),
            BarFileFormat::Json => json_bars(&body),
            BarFileFormat::Parquet => parquet_bars(body),
        }?;
        Ok(within_range(bars, range))
    }
}

/// An owned collection of typed bars, the Rust equivalent of a dataframe source.
pub struct InMemoryOhlcvDataProvider(Vec<OhlcvBar>);

impl InMemoryOhlcvDataProvider {
    /// Moves `bars` into this source without copying them.
    pub fn new(mut bars: Vec<OhlcvBar>) -> Self {
        bars.sort_unstable_by_key(|bar| bar.timestamp);
        Self(bars)
    }
}

impl OhlcvDataProvider for InMemoryOhlcvDataProvider {
    fn load_ohlcv(&self, _: &Universe, range: BacktestDateRange) -> Result<Vec<OhlcvBar>> {
        Ok(super::indexed_range(&self.0, range, |bar| bar.timestamp))
    }
}

fn within_range(mut bars: Vec<OhlcvBar>, range: BacktestDateRange) -> Vec<OhlcvBar> {
    bars.retain(|bar| (range.start()..=range.end()).contains(&bar.timestamp));
    bars
}

fn column(name: &str) -> Option<usize> {
    match name.trim().to_ascii_lowercase().as_str() {
        "timestamp" | "datetime" | "date" => Some(0),
        "high" => Some(1),
        "low" => Some(2),
        "close" => Some(3),
        "open" => Some(4),
        "volume" => Some(5),
        _ => None,
    }
}

fn csv_bars(input: impl Read) -> Result<Vec<OhlcvBar>> {
    let mut reader = csv::Reader::from_reader(input);
    let mut columns = [None; 6];
    for (index, name) in reader
        .headers()
        .map_err(|e| data_error(e.to_string()))?
        .iter()
        .enumerate()
    {
        if let Some(column) = column(name) {
            if columns[column].replace(index).is_some() {
                return Err(data_error("ambiguous CSV columns"));
            }
        }
    }
    let [
        Some(time),
        Some(high),
        Some(low),
        Some(close),
        Some(open),
        Some(volume),
    ] = columns
    else {
        return Err(data_error(
            "CSV requires timestamp, open, high, low, close, and volume columns",
        ));
    };
    reader
        .records()
        .enumerate()
        .map(|(index, record)| {
            let record = record.map_err(|error| data_error(error.to_string()))?;
            let parse = || -> Option<OhlcvBar> {
                Some(OhlcvBar {
                    timestamp: timestamp(record.get(time)?)?,
                    high: record.get(high)?.trim().parse().ok()?,
                    low: record.get(low)?.trim().parse().ok()?,
                    close: record.get(close)?.trim().parse().ok()?,
                    open: record.get(open)?.trim().parse().ok()?,
                    volume: record.get(volume)?.trim().parse().ok()?,
                })
            };
            parse().ok_or_else(|| data_error(format!("invalid CSV bar in record {}", index + 1)))
        })
        .collect()
}

fn json_bars(body: &[u8]) -> Result<Vec<OhlcvBar>> {
    let json: Value = serde_json::from_slice(body).map_err(|e| data_error(e.to_string()))?;
    if let Some(columns) = json.as_object() {
        let mut fields = [None; 6];
        for (name, values) in columns {
            if let Some(column) = column(name) {
                let values = values
                    .as_array()
                    .ok_or_else(|| data_error("expected JSON column arrays"))?;
                if fields[column].replace(values).is_some() {
                    return Err(data_error("ambiguous JSON columns"));
                }
            }
        }
        let [
            Some(times),
            Some(high),
            Some(low),
            Some(close),
            Some(open),
            Some(volume),
        ] = fields
        else {
            return Err(data_error(
                "JSON requires timestamp, open, high, low, close, and volume columns",
            ));
        };
        if [high, low, close, open, volume]
            .iter()
            .any(|values| values.len() != times.len())
        {
            return Err(data_error("JSON columns are misaligned"));
        }
        return (0..times.len())
            .map(|index| {
                json_bar([times, high, low, close, open, volume].map(|values| &values[index]))
                    .ok_or_else(|| data_error(format!("invalid JSON bar at index {index}")))
            })
            .collect();
    }
    let records = json
        .as_array()
        .ok_or_else(|| data_error("expected a JSON array of bar objects"))?;
    records
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let parse = || -> Option<OhlcvBar> {
                let mut fields = [None; 6];
                for (name, value) in record.as_object()? {
                    if let Some(column) = column(name) {
                        if fields[column].replace(value).is_some() {
                            return None;
                        }
                    }
                }
                let [time, high, low, close, open, volume] = fields;
                json_bar([time?, high?, low?, close?, open?, volume?])
            };
            parse().ok_or_else(|| data_error(format!("invalid JSON bar at index {index}")))
        })
        .collect()
}

fn json_bar([time, high, low, close, open, volume]: [&Value; 6]) -> Option<OhlcvBar> {
    Some(OhlcvBar {
        timestamp: time.as_i64().or_else(|| timestamp(time.as_str()?))?,
        high: number(high)?,
        low: number(low)?,
        close: number(close)?,
        open: number(open)?,
        volume: number(volume)?,
    })
}

fn parquet_bars(body: Vec<u8>) -> Result<Vec<OhlcvBar>> {
    let convert_error = |e: parquet::errors::ParquetError| data_error(e.to_string());
    let reader = SerializedFileReader::new(Bytes::from(body)).map_err(convert_error)?;
    reader
        .get_row_iter(None)
        .map_err(convert_error)?
        .enumerate()
        .map(|(index, row)| {
            let row = row.map_err(convert_error)?;
            let parse = || -> Option<OhlcvBar> {
                let mut fields = [None; 6];
                for (name, value) in row.get_column_iter() {
                    if let Some(column) = column(name) {
                        if fields[column].replace(value).is_some() {
                            return None;
                        }
                    }
                }
                Some(OhlcvBar {
                    timestamp: match fields[0]? {
                        Field::Long(value) => *value,
                        Field::TimestampMillis(value) => value.div_euclid(1_000),
                        Field::TimestampMicros(value) => value.div_euclid(1_000_000),
                        Field::Date(days) => i64::from(*days) * 86_400,
                        Field::Str(value) => timestamp(value)?,
                        _ => return None,
                    },
                    high: parquet_number(fields[1]?)?,
                    low: parquet_number(fields[2]?)?,
                    close: parquet_number(fields[3]?)?,
                    open: parquet_number(fields[4]?)?,
                    volume: parquet_number(fields[5]?)?,
                })
            };
            parse().ok_or_else(|| data_error(format!("invalid Parquet bar at row {index}")))
        })
        .collect()
}

fn parquet_number(field: &Field) -> Option<f64> {
    match field {
        Field::Double(value) => Some(*value),
        Field::Float(value) => Some(f64::from(*value)),
        Field::Long(value) => Some(*value as f64),
        Field::Int(value) => Some(f64::from(*value)),
        Field::Str(value) => value.parse().ok(),
        _ => None,
    }
}

pub(super) fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn timestamp(input: &str) -> Option<i64> {
    let input = input.trim();
    input
        .parse()
        .ok()
        .or_else(|| {
            DateTime::parse_from_rfc3339(input)
                .or_else(|_| DateTime::parse_from_str(input, "%Y-%m-%dT%H:%M:%S%.f%z"))
                .ok()
                .map(|date| date.timestamp())
        })
        .or_else(|| {
            ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f"]
                .iter()
                .find_map(|format| {
                    NaiveDateTime::parse_from_str(input, format)
                        .ok()
                        .map(|date| date.and_utc().timestamp())
                })
        })
        .or_else(|| {
            Some(
                NaiveDate::parse_from_str(input, "%Y-%m-%d")
                    .ok()?
                    .and_hms_opt(0, 0, 0)?
                    .and_utc()
                    .timestamp(),
            )
        })
}
