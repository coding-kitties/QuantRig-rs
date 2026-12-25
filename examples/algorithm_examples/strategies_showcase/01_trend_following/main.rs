mod ema_crossover;
mod indicators;
mod rsi_ema;
mod trend_pullback;

use quantrig_rs::app::{
    AppConfig, BacktestDateRange, BacktestError, BacktestWindow, Bar, Result, Strategy, Study,
    Universe, create_app,
};
use quantrig_rs::infrastructure::data_providers::{
    BarInterval, BarVendor, CsvOhlcvDataProvider, InMemoryOhlcvDataProvider, OhlcvBar,
    OhlcvDataProvider, VendorOhlcvDataProvider,
};

fn example_bars() -> Vec<Bar> {
    (0..800)
        .map(|i| {
            let t = i as f64;
            let close = 100.0 + 0.012 * t + 4.0 * (t / 13.0).sin() + 1.7 * (t / 3.0).sin();
            Bar {
                timestamp: i * 7_200,
                close,
                high: close + 0.5,
                low: close - 0.5,
            }
        })
        .collect()
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (market, source, fetch_start, study_start, end): (_, Box<dyn OhlcvDataProvider>, _, _, _) =
        match args.as_slice() {
            [] => {
                let bars = example_bars();
                let (start, study, end) =
                    (bars[0].timestamp, bars[60].timestamp, bars[799].timestamp);
                (
                    "DEMO",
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
                Box::new(VendorOhlcvDataProvider::new(
                    BarVendor::Coinbase,
                    BarInterval::Day,
                )),
                1_704_067_200, // 2024-01-01
                1_719_792_000, // 2024-07-01
                1_735_603_200, // 2024-12-31
            ),
            [flag, path, fetch, study, end] if flag == "--csv" => {
                let parse = |value: &str| {
                    value.parse::<i64>().map_err(|_| {
                        BacktestError::InvalidInput("CSV example bounds must be Unix seconds")
                    })
                };
                (
                    "CSV",
                    Box::new(CsvOhlcvDataProvider::new(path.as_str())),
                    parse(fetch)?,
                    parse(study)?,
                    parse(end)?,
                )
            }
            _ => {
                return Err(BacktestError::InvalidInput(
                    "usage: trend_following [--coinbase | --csv PATH FETCH_START STUDY_START END]",
                ));
            }
        };
    let study = Study {
        name: format!("trend-following-{market}"),
        universe: Universe {
            market: market.into(),
            symbol: "BTC".into(),
            trading_symbol: "EUR".into(),
        },
        window: BacktestWindow {
            train_range: BacktestDateRange::new(study_start, end)?,
            warmup_start: Some(fetch_start),
        },
        initial_capital: 1_000.0,
    };
    let mut app = create_app(AppConfig::default());
    app.add_data_provider(source)?;
    let strategies = [
        ema_crossover::build()?,
        rsi_ema::build()?,
        trend_pullback::build()?,
    ];
    let strategies = strategies
        .each_ref()
        .map(|strategy| strategy as &dyn Strategy);
    for report in app.run_backtests(&strategies, &study)? {
        println!(
            "{}: {} fills, final equity {:.2} EUR",
            report.strategy_name,
            report.fills.len(),
            report.final_equity
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantrig_rs::app::Signal;

    #[test]
    fn signals_match_python_reference_on_demo_bars() {
        let bars = example_bars();
        // Counts and sums of bar indices from Python's indicator outputs and score-card rules.
        let strategies = [
            ema_crossover::build().unwrap(),
            rsi_ema::build().unwrap(),
            trend_pullback::build().unwrap(),
        ];
        let cases: [(&dyn Strategy, _, _); 3] = [
            (&strategies[0], (9, 3687), (9, 4077)),
            (&strategies[1], (44, 17830), (598, 244775)),
            (&strategies[2], (15, 6465), (739, 307418)),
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
