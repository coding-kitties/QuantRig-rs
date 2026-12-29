use std::cell::RefCell;

use quantrig_rs::app::{
    BacktestDateRange, BacktestError, BacktestWindow, Bar, LongRules, Result, Signal, SignalIntent,
    SignalSide, StopLoss, Strategy, StrategyContext, Study, Universe,
};
use quantrig_rs::domain::backtesting::BacktestEngine;
use quantrig_rs::infrastructure::data_providers::{InMemoryOhlcvDataProvider, OhlcvBar};
use quantrig_rs::infrastructure::services::backtesting::EventBacktestEngine;
use quantrig_rs::{AppConfig, BacktestMode, TradingStorage, create_app};

fn study() -> Study {
    Study {
        name: "event".into(),
        universe: Universe {
            market: "TEST".into(),
            symbol: "BTC".into(),
            trading_symbol: "EUR".into(),
        },
        window: BacktestWindow {
            train_range: BacktestDateRange::new(2, 4).unwrap(),
            warmup_start: Some(1),
        },
        initial_capital: 100.0,
    }
}

#[test]
fn batch_strategy_sees_only_current_history_and_cannot_fill_on_its_signal_bar() {
    struct BatchStrategy(RefCell<Vec<usize>>);

    impl Strategy for BatchStrategy {
        fn name(&self) -> &str {
            "batch"
        }

        fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
            self.0.borrow_mut().push(bars.len());
            Ok(bars
                .iter()
                .map(|bar| match bar.timestamp {
                    1 | 2 => Signal::OpenLong,
                    4 => Signal::CloseLong,
                    _ => Signal::Hold,
                })
                .collect())
        }
    }

    let strategy = BatchStrategy(RefCell::default());
    let study = study();
    let bars = [
        Bar::from_close(1, 2.0),
        Bar::from_close(2, 5.0),
        Bar::from_close(3, 10.0),
        Bar::from_close(4, 20.0),
    ];
    let dir = tempfile::tempdir().unwrap();
    let config = AppConfig {
        backtest_mode: BacktestMode::EventDriven,
        trading_storage: TradingStorage::Sqlite {
            path: dir.path().join("missing").join("session.sqlite3"),
        },
    };
    let mut app = create_app(config.clone());
    app.add_data_provider(InMemoryOhlcvDataProvider::new(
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
    ))
    .unwrap();
    let result = app.run_backtest(&strategy, &study).unwrap();
    assert!(matches!(
        quantrig_rs::app::AppContainer::from_config(config).portfolio_service(),
        Err(BacktestError::TradingStorage(_))
    ));
    assert_eq!(*strategy.0.borrow(), [2, 3, 4]);
    assert_eq!(result.fills.len(), 1);
    let fill = &result.fills[0];
    assert_eq!((fill.timestamp, fill.price, fill.quantity), (3, 10.0, 10.0));
    assert_eq!(
        result
            .equity
            .iter()
            .map(|point| point.value)
            .collect::<Vec<_>>(),
        [100.0, 100.0, 200.0]
    );
}

#[test]
fn contextual_strategy_sees_the_previous_intent_fill_before_its_next_decision() {
    struct ContextualStrategy;

    impl Strategy for ContextualStrategy {
        fn name(&self) -> &str {
            "contextual"
        }

        fn uses_contextual_signals(&self) -> bool {
            true
        }

        fn generate_signals(&self, _: &[Bar]) -> Result<Vec<Signal>> {
            panic!("contextual strategies must not run in batch mode")
        }

        fn generate_intents(
            &self,
            bars: &[Bar],
            context: &StrategyContext,
        ) -> Result<Vec<SignalIntent>> {
            assert_eq!(bars.len(), context.bar_index + 1);
            let side = match context.bar_index {
                1 => SignalSide::OpenLong,
                2 => {
                    assert_eq!(context.long_units, 10.0);
                    assert_eq!(context.long_opened_at, Some(2));
                    assert_eq!(context.long_entry_count, 1);
                    SignalSide::CloseLong
                }
                _ => {
                    assert_eq!(context.long_units, 0.0);
                    return Ok(Vec::new());
                }
            };
            Ok(vec![SignalIntent {
                symbol: context.symbol.clone(),
                side,
                source: format!("decision-{}", context.bar_index),
                scale_in_stage: None,
                scale_out_fraction: None,
                decision_trace: None,
            }])
        }
    }

    let bars = [
        Bar::from_close(1, 2.0),
        Bar::from_close(2, 5.0),
        Bar::from_close(3, 10.0),
        Bar::from_close(4, 15.0),
    ];
    let result = EventBacktestEngine
        .run(&study(), &ContextualStrategy, &bars)
        .unwrap();
    assert_eq!(
        result
            .fills
            .iter()
            .map(|fill| (fill.timestamp, fill.signal, fill.source.as_str()))
            .collect::<Vec<_>>(),
        [
            (3, Signal::OpenLong, "decision-1"),
            (4, Signal::CloseLong, "decision-2")
        ]
    );
    assert_eq!(result.final_equity, 150.0);
}

#[test]
fn stop_detected_at_one_close_settles_at_the_following_close() {
    struct StopStrategy;

    impl Strategy for StopStrategy {
        fn name(&self) -> &str {
            "stop"
        }

        fn long_rules(&self) -> LongRules {
            LongRules {
                stop_loss: Some(StopLoss::Fixed(0.1)),
                ..LongRules::default()
            }
        }

        fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
            Ok(bars
                .iter()
                .map(|bar| {
                    if bar.timestamp == 2 {
                        Signal::OpenLong
                    } else {
                        Signal::Hold
                    }
                })
                .collect())
        }
    }

    let mut study = study();
    study.window.train_range = BacktestDateRange::new(2, 5).unwrap();
    let bars = [
        Bar::from_close(2, 10.0),
        Bar::from_close(3, 10.0),
        Bar::from_close(4, 8.0),
        Bar::from_close(5, 6.0),
    ];
    let result = EventBacktestEngine
        .run(&study, &StopStrategy, &bars)
        .unwrap();
    assert_eq!(result.fills.len(), 2);
    let exit = &result.fills[1];
    assert_eq!(
        (exit.timestamp, exit.price, exit.source.as_str()),
        (5, 6.0, "stop:risk")
    );
    assert_eq!(result.final_equity, 60.0);
}
