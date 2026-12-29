mod ema_crossover;
mod indicators;
mod multi_timeframe;
mod rsi_ema;
mod trend_pullback;

use ema_crossover::EmaCrossoverStrategy;
use rsi_ema::RsiEmaStrategy;
use trend_pullback::TrendPullbackStrategy;

use quantrig_rs::app::{
    AppConfig, BacktestDateRange, BacktestError, BacktestResult, BacktestWindow, Bar, DataSource,
    Result, Strategy, Study, TimeFrame, Universe, create_app,
};
use quantrig_rs::infrastructure::data_providers::{
    BarVendor, CsvOhlcvDataProvider, InMemoryOhlcvDataProvider, OhlcvBar, OhlcvDataProvider,
    VendorOhlcvDataProvider,
};

/// Market settings shared by the showcase strategies. Defaults to two-hour BTC/EUR on Bitvavo.
#[derive(Clone)]
pub struct Market {
    /// Exchange, base asset and quote currency used for data lookup and execution.
    universe: Universe,
    /// Candle duration. Strategies evaluate at each completed candle's close.
    frame: TimeFrame,
    /// Number of candles to fetch before the study. `None` uses each strategy's own lookback.
    warmup: Option<usize>,
}

impl Default for Market {
    fn default() -> Self {
        Self {
            universe: Universe {
                market: "BITVAVO".into(),
                symbol: "BTC".into(),
                trading_symbol: "EUR".into(),
            },
            frame: TimeFrame::TwoHours,
            warmup: None,
        }
    }
}

impl Market {
    fn prices(&self, warmup: usize) -> DataSource {
        DataSource::for_universe(self.universe.clone(), self.frame)
            .identifier("prices")
            .warmup_window(self.warmup.unwrap_or(warmup))
    }
}

fn example_bars() -> Vec<Bar> {
    (0..800)
        .map(|i| {
            let t = i as f64;
            let close = 100.0 + 0.012 * t + 4.0 * (t / 13.0).sin() + 1.7 * (t / 3.0).sin();
            Bar {
                timestamp: i * TimeFrame::TwoHours.seconds(),
                close,
                high: close + 0.5,
                low: close - 0.5,
            }
        })
        .collect()
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    for report in run(&args)? {
        println!(
            "{}: {} fills, final equity {:.2} EUR",
            report.strategy_name,
            report.fills.len(),
            report.final_equity
        );
    }
    Ok(())
}

fn run(args: &[String]) -> Result<Vec<BacktestResult>> {
    let mut app = create_app(AppConfig::default());
    let (market, frame, source, fetch_start, study_start, end): (
        _,
        _,
        Box<dyn OhlcvDataProvider>,
        _,
        _,
        _,
    ) = match args {
        [] => {
            let bars = example_bars();
            let frame = TimeFrame::TwoHours;
            // Preserve the original first decision (bar 60), now at its close.
            let (start, study, end) = (
                bars[0].timestamp,
                bars[60].timestamp + frame.seconds(),
                bars[799].timestamp + frame.seconds(),
            );
            app.add_ohlcv_provider(
                "daily",
                InMemoryOhlcvDataProvider::new(multi_timeframe::daily_bars(&bars)),
            )?;
            (
                "DEMO",
                frame,
                Box::new(InMemoryOhlcvDataProvider::new(
                    bars.into_iter()
                        .map(|bar| OhlcvBar {
                            timestamp: bar.timestamp,
                            open: bar.close,
                            high: bar.high,
                            low: bar.low,
                            close: bar.close,
                            volume: 0.0,
                        })
                        .collect(),
                )),
                start,
                study,
                end,
            )
        }
        [flag] if flag == "--coinbase" => (
            "COINBASE",
            TimeFrame::Day,
            Box::new(VendorOhlcvDataProvider::new(
                BarVendor::Coinbase,
                TimeFrame::Day,
            )),
            1_704_067_200, // 2024-01-01
            1_719_792_000, // 2024-07-01
            1_735_689_600, // 2025-01-01: close of the December 31 candle
        ),
        [flag, path, fetch, study, end, extra @ ..] if flag == "--csv" && extra.len() <= 1 => {
            let parse = |value: &str| {
                value.parse::<i64>().map_err(|_| {
                    BacktestError::InvalidInput("CSV example bounds must be Unix seconds")
                })
            };
            (
                "CSV",
                extra
                    .first()
                    .map(|s| s.parse())
                    .transpose()?
                    .unwrap_or(TimeFrame::Day),
                Box::new(CsvOhlcvDataProvider::new(path.as_str())),
                parse(fetch)?,
                parse(study)?,
                parse(end)?,
            )
        }
        _ => {
            return Err(BacktestError::InvalidInput(
                "usage: trend_following [--coinbase | --csv PATH FETCH_START STUDY_START END [TIMEFRAME]]",
            ));
        }
    };
    if fetch_start > study_start {
        return Err(BacktestError::InvalidInput(
            "fetch start must not follow study start",
        ));
    }
    let study = Study {
        name: format!("trend-following-{market}"),
        universe: Universe {
            market: market.into(),
            symbol: "BTC".into(),
            trading_symbol: "EUR".into(),
        },
        window: BacktestWindow {
            train_range: BacktestDateRange::new(study_start, end)?,
            warmup_start: None,
        },
        initial_capital: 1_000.0,
    };
    let warmup = study_start.abs_diff(fetch_start);
    if warmup % frame.seconds() as u64 != 0 {
        return Err(BacktestError::InvalidInput(
            "warm-up must span whole candle intervals",
        ));
    }
    let candles = usize::try_from(warmup / frame.seconds() as u64)
        .map_err(|_| BacktestError::InvalidInput("warm-up window is too large"))?;
    app.add_ohlcv_provider("prices", source)?;
    let market = Market {
        universe: study.universe.clone(),
        frame,
        warmup: Some(candles),
    };
    let ema = EmaCrossoverStrategy {
        market: market.clone(),
        ..Default::default()
    };
    let rebound = RsiEmaStrategy {
        market: market.clone(),
    };
    let pullback = TrendPullbackStrategy {
        market: market.clone(),
    };
    let mut batch: Vec<&dyn Strategy> = vec![&ema, &rebound, &pullback];
    let confirmation;
    if args.is_empty() {
        confirmation = multi_timeframe::DailyConfirmation(market);
        batch.push(&confirmation);
    }
    app.run_backtests(&batch, &study)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantrig_rs::app::Signal;

    #[test]
    fn indexed_demo_keeps_reference_fills_and_confirms_entries_with_closed_days() -> Result<()> {
        let reports = run(&[])?;
        assert_eq!(reports.len(), 4);
        assert_eq!(
            reports[..3]
                .iter()
                .map(|r| r.fills.len())
                .collect::<Vec<_>>(),
            [18, 25, 30]
        );
        let daily = multi_timeframe::daily_bars(&example_bars());
        let entries: Vec<_> = reports[3]
            .fills
            .iter()
            .filter(|f| f.signal == Signal::OpenLong)
            .collect();
        assert!(!entries.is_empty());
        for entry in entries {
            let closed = daily
                .partition_point(|day| day.timestamp + TimeFrame::Day.seconds() <= entry.timestamp);
            assert!(closed >= 2 && daily[closed - 1].close > daily[closed - 2].close);
        }
        Ok(())
    }

    #[test]
    fn csv_decisions_use_close_times_not_open_times() -> Result<()> {
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/infrastructure/data_providers/bars.csv"
        );
        let args = [
            "--csv",
            file,
            "1704067200",
            "1704067260",
            "1704067380",
            "1m",
        ];
        for report in run(&args.map(String::from))? {
            assert_eq!(
                report
                    .equity
                    .iter()
                    .map(|point| point.timestamp)
                    .collect::<Vec<_>>(),
                [1_704_067_260, 1_704_067_320, 1_704_067_380]
            );
        }
        Ok(())
    }

    #[test]
    fn signals_match_python_reference_on_demo_bars() {
        let bars = example_bars();
        // Counts and sums of bar indices from Python's indicator outputs and score-card rules.
        let ema = EmaCrossoverStrategy::default();
        let rebound = RsiEmaStrategy::default();
        let pullback = TrendPullbackStrategy::default();
        let cases: [(&dyn Strategy, _, _); 3] = [
            (&ema, (9, 3687), (9, 4077)),
            (&rebound, (44, 17830), (598, 244775)),
            (&pullback, (15, 6465), (739, 307418)),
        ];
        for (strategy, entries, exits) in cases {
            let signals = strategy.generate_signals(&bars).unwrap();
            let summarize = |side| {
                signals
                    .iter()
                    .enumerate()
                    .filter(|(_, signal)| **signal == side)
                    .fold((0, 0), |(count, sum), (index, _)| (count + 1, sum + index))
            };
            assert_eq!(summarize(Signal::OpenLong), entries, "{}", strategy.name());
            assert_eq!(summarize(Signal::CloseLong), exits, "{}", strategy.name());
        }
    }
}
