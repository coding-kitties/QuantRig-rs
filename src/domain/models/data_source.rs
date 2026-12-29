use crate::domain::backtesting::{BacktestDateRange, Universe};
use crate::domain::{BacktestError, Result};

/// Fixed-duration candles, ordered from finest to coarsest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i64)]
pub enum TimeFrame {
    Minute = 60,
    TwoMinutes = 120,
    ThreeMinutes = 180,
    FourMinutes = 240,
    FiveMinutes = 300,
    TenMinutes = 600,
    FifteenMinutes = 900,
    TwentyMinutes = 1200,
    ThirtyMinutes = 1800,
    Hour = 3600,
    TwoHours = 7200,
    FourHours = 14400,
    SixHours = 21600,
    EightHours = 28800,
    TwelveHours = 43200,
    Day = 86400,
    ThreeDays = 259200,
    Week = 604800,
    Month = 2419200,
    Year = 31536000,
}

impl TimeFrame {
    /// Month and year use the framework's fixed 28/365-day windows.
    pub fn seconds(self) -> i64 {
        self as i64
    }
}

const FRAMES: &[(&str, TimeFrame)] = &[
    ("1m", TimeFrame::Minute),
    ("2m", TimeFrame::TwoMinutes),
    ("3m", TimeFrame::ThreeMinutes),
    ("4m", TimeFrame::FourMinutes),
    ("5m", TimeFrame::FiveMinutes),
    ("10m", TimeFrame::TenMinutes),
    ("15m", TimeFrame::FifteenMinutes),
    ("20m", TimeFrame::TwentyMinutes),
    ("30m", TimeFrame::ThirtyMinutes),
    ("1h", TimeFrame::Hour),
    ("2h", TimeFrame::TwoHours),
    ("4h", TimeFrame::FourHours),
    ("6h", TimeFrame::SixHours),
    ("8h", TimeFrame::EightHours),
    ("12h", TimeFrame::TwelveHours),
    ("1d", TimeFrame::Day),
    ("3d", TimeFrame::ThreeDays),
    ("1W", TimeFrame::Week),
    ("1M", TimeFrame::Month),
    ("1Y", TimeFrame::Year),
];

impl std::str::FromStr for TimeFrame {
    type Err = BacktestError;

    fn from_str(value: &str) -> Result<Self> {
        FRAMES
            .iter()
            .find(|(name, _)| {
                *name == value || (name.ends_with(['h', 'd']) && name.eq_ignore_ascii_case(value))
            })
            .map(|(_, frame)| *frame)
            .ok_or(BacktestError::InvalidInput("unsupported time frame"))
    }
}

impl std::fmt::Display for TimeFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, _) = FRAMES
            .iter()
            .find(|(_, frame)| frame == self)
            .ok_or(std::fmt::Error)?;
        f.write_str(name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DataType {
    Ohlcv(TimeFrame),
    Ticker,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MissingDataPolicy {
    #[default]
    Allow,
    Reject,
}

/// A strategy's logical dataset. Provider configuration stays with the adapter.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DataSource {
    /// Logical name used by indicator configurations and strategy data lookups.
    pub identifier: String,
    /// Market and asset pair that identify this dataset independently of its provider.
    pub universe: Universe,
    /// Kind of observations requested, including the candle interval for OHLCV.
    pub data_type: DataType,
    /// Pin a registered provider by ID instead of selecting one by priority.
    pub data_provider_identifier: Option<String>,
    /// Limit rolling views to this many rows and extend OHLCV fetches by this many
    /// candles. Zero keeps all visible rows without extending the fetch range.
    pub warmup_window: usize,
    /// Whether gaps in the expected OHLCV candle grid are allowed.
    pub missing_data_policy: MissingDataPolicy,
}

impl DataSource {
    pub fn new(identifier: impl Into<String>, universe: Universe, data_type: DataType) -> Self {
        Self {
            identifier: identifier.into(),
            universe,
            data_type,
            data_provider_identifier: None,
            warmup_window: 0,
            missing_data_policy: MissingDataPolicy::Allow,
        }
    }

    /// Declare a base/quote pair. The market is supplied by the strategy.
    pub fn ohlcv(pair: impl AsRef<str>, frame: TimeFrame) -> Self {
        let pair = pair.as_ref();
        let (symbol, quote) = pair.split_once('/').unwrap_or((pair, ""));
        Self::for_universe(
            Universe {
                market: String::new(),
                symbol: symbol.to_ascii_uppercase(),
                trading_symbol: quote.to_ascii_uppercase(),
            },
            frame,
        )
    }

    pub fn identifier(mut self, id: impl Into<String>) -> Self {
        self.identifier = id.into();
        self
    }

    pub fn market(mut self, market: impl Into<String>) -> Self {
        self.universe.market = market.into().to_ascii_uppercase();
        self
    }

    pub fn warmup_window(mut self, candles: usize) -> Self {
        self.warmup_window = candles;
        self
    }

    pub fn for_universe(universe: Universe, frame: TimeFrame) -> Self {
        let id = format!(
            "OHLCV_{}_{}/{}_{frame}",
            universe.market, universe.symbol, universe.trading_symbol
        );
        Self::new(id, universe, DataType::Ohlcv(frame))
    }

    pub fn time_frame(&self) -> Option<TimeFrame> {
        match self.data_type {
            DataType::Ohlcv(frame) => Some(frame),
            _ => None,
        }
    }

    pub fn fetch_range(&self, range: BacktestDateRange) -> Result<BacktestDateRange> {
        let Some(frame) = self.time_frame() else {
            return Ok(range);
        };
        let start = i64::try_from(self.warmup_window)
            .ok()
            .and_then(|n| n.checked_mul(frame.seconds()))
            .and_then(|offset| range.start().checked_sub(offset))
            .ok_or(BacktestError::InvalidInput(
                "data source warm-up exceeds timestamp range",
            ))?;
        BacktestDateRange::new(start, range.end())
    }

    pub fn required_data_points(&self, range: BacktestDateRange) -> Result<Option<u64>> {
        let range = self.fetch_range(range)?;
        Ok(self
            .time_frame()
            .map(|frame| range.end().abs_diff(range.start()) / frame.seconds() as u64))
    }
}
