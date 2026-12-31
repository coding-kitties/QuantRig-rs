use quantrig_rs::app::{
    AppContainer, BacktestDateRange, BacktestError, BacktestMode, BacktestResult,
    BacktestRunConfiguration, BacktestWindow, Backtester, BacktestingModule, Bar, Fill, LongRules,
    Result, Signal, SnapshotInterval, StopLoss, Strategy, Study, TradeRepository, Universe,
};
use quantrig_rs::domain::backtesting::BacktestEngine;
use quantrig_rs::infrastructure::data_providers::{
    InMemoryDataProvider, InMemoryOhlcvDataProvider, OhlcvBar, OhlcvDataProvider,
};
use quantrig_rs::{App, AppConfig, create_app};
use std::sync::{Arc, Mutex};

struct RisingClose;

impl Strategy for RisingClose {
    fn name(&self) -> &str {
        "rising-close"
    }

    fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
        let mut signals = vec![Signal::Hold; bars.len()];
        for (signal, pair) in signals.iter_mut().skip(1).zip(bars.windows(2)) {
            *signal = if pair[1].close > pair[0].close {
                Signal::OpenLong
            } else {
                Signal::CloseLong
            };
        }
        Ok(signals)
    }
}

fn study() -> Study {
    Study {
        name: "training".into(),
        universe: Universe {
            market: "BITVAVO".into(),
            symbol: "BTC".into(),
            trading_symbol: "EUR".into(),
        },
        window: BacktestWindow {
            train_range: BacktestDateRange::new(3, 6).unwrap(),
            warmup_start: Some(2),
        },
        initial_capital: 100.0,
    }
}

#[test]
fn warmup_informs_signals_but_only_in_window_bars_trade() {
    let study = study();
    let bars = [2.0, 4.0, 5.0, 6.0, 4.0, 8.0, 1.0]
        .into_iter()
        .enumerate()
        .map(|(i, close)| Bar::from_close(i as i64 + 1, close))
        .collect::<Vec<_>>();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&RisingClose, &study)
        .unwrap();

    assert_eq!(
        report
            .fills
            .iter()
            .map(|fill| (fill.timestamp, fill.signal, fill.quantity))
            .collect::<Vec<_>>(),
        [
            (3, Signal::OpenLong, 20.0),
            (5, Signal::CloseLong, 20.0),
            (6, Signal::OpenLong, 10.0),
        ]
    );
    assert_eq!(
        report
            .equity
            .iter()
            .map(|point| (point.timestamp, point.value))
            .collect::<Vec<_>>(),
        [(3, 100.0), (4, 120.0), (5, 80.0), (6, 80.0)]
    );
    assert_eq!(report.final_equity, 80.0);
}

#[test]
fn app_loads_registered_provider_once_for_independent_strategies() {
    struct ObservedProvider {
        bars: Vec<OhlcvBar>,
        calls: Arc<Mutex<Vec<(String, String, String, i64, i64)>>>,
    }

    impl OhlcvDataProvider for ObservedProvider {
        fn load_ohlcv(
            &self,
            universe: &Universe,
            range: BacktestDateRange,
        ) -> Result<Vec<OhlcvBar>> {
            self.calls.lock().unwrap().push((
                universe.market.clone(),
                universe.symbol.clone(),
                universe.trading_symbol.clone(),
                range.start(),
                range.end(),
            ));
            Ok(self.bars.clone())
        }
    }

    let study = study();
    let bars = [
        Bar::from_close(2, 2.0),
        Bar::from_close(3, 4.0),
        Bar::from_close(4, 5.0),
        Bar::from_close(5, 3.0),
    ];
    let provider = || InMemoryDataProvider::new(&study.universe, &bars);
    let direct = Backtester::new(provider())
        .run(&RisingClose, &study)
        .unwrap();
    assert_eq!(direct.fills.len(), 2);

    let mut app = create_app(AppConfig::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    app.add_data_provider(ObservedProvider {
        bars: bars.into_iter().map(candle).collect(),
        calls: Arc::clone(&calls),
    })
    .unwrap();
    let reports = app
        .run_backtests(&[&RisingClose, &RisingClose], &study)
        .unwrap();
    assert_eq!(reports.len(), 2);
    for report in reports {
        assert_eq!(report.fills, direct.fills);
        assert_eq!(report.equity, direct.equity);
        assert_eq!(report.final_equity, direct.final_equity);
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [("BITVAVO".into(), "BTC".into(), "EUR".into(), 2, 6)]
    );
}

fn candle(bar: Bar) -> OhlcvBar {
    OhlcvBar {
        timestamp: bar.timestamp,
        open: bar.close,
        high: bar.high,
        low: bar.low,
        close: bar.close,
        volume: 0.0,
    }
}

fn snapshot_values(report: &BacktestResult) -> Vec<(i64, f64)> {
    report
        .portfolio_snapshots
        .iter()
        .map(|snapshot| (snapshot.created_at, snapshot.total_value))
        .collect()
}

#[test]
fn app_selects_daily_or_settled_fill_snapshots_per_run() {
    let mut study = study();
    study.window.train_range = BacktestDateRange::new(3, 172_810).unwrap();
    let mut app = create_app(AppConfig::default());
    let bars = [
        (2, 2.0),
        (3, 4.0),
        (4, 2.0),
        (86_399, 5.0),
        (86_400, 6.0),
        (86_410, 8.0),
        (172_802, 7.0),
    ];
    app.add_data_provider(InMemoryOhlcvDataProvider::new(
        bars.map(|(time, price)| candle(Bar::from_close(time, price)))
            .to_vec(),
    ))
    .unwrap();

    let transactions = app
        .run_backtest(
            &RisingClose,
            BacktestRunConfiguration {
                snapshot_interval: SnapshotInterval::EveryTransaction,
                ..Default::default()
            }
            .for_study(&study),
        )
        .unwrap();
    assert_eq!(
        snapshot_values(&transactions),
        [(3, 100.0), (4, 50.0), (86_399, 50.0), (172_802, 70.0)]
    );
    assert!(
        transactions
            .position_snapshots
            .iter()
            .any(|snapshot| snapshot.created_at == 3 && snapshot.symbol == "BTC")
    );
    let daily = app.run_backtest(&RisingClose, &study).unwrap();
    assert_eq!(
        snapshot_values(&daily),
        [(86_399, 50.0), (86_410, 80.0), (172_802, 70.0)]
    );
    assert_eq!(daily.fills, transactions.fills);
    assert_eq!(daily.equity, transactions.equity);
}

#[test]
fn event_snapshots_follow_execution_and_exclude_warmup() {
    let study = study();
    let mut app = create_app(AppConfig {
        backtest_mode: BacktestMode::EventDriven,
        ..AppConfig::default()
    });
    app.add_data_provider(InMemoryOhlcvDataProvider::new(vec![
        candle(Bar::from_close(2, 2.0)),
        candle(Bar::from_close(3, 4.0)),
        candle(Bar::from_close(4, 5.0)),
        candle(Bar::from_close(5, 3.0)),
        candle(Bar::from_close(6, 4.0)),
    ]))
    .unwrap();
    let config = |snapshot_interval| BacktestRunConfiguration {
        snapshot_interval,
        ..Default::default()
    };
    let transactions = app
        .run_backtest(
            &RisingClose,
            config(SnapshotInterval::EveryTransaction).for_study(&study),
        )
        .unwrap();
    assert_eq!(snapshot_values(&transactions), [(4, 100.0), (6, 80.0)]);
    let reports = app
        .run_backtests(
            &[&RisingClose, &RisingClose],
            config(SnapshotInterval::StrategyIteration).for_study(&study),
        )
        .unwrap();
    for report in reports {
        assert_eq!(
            snapshot_values(&report),
            [(3, 100.0), (4, 100.0), (5, 60.0), (6, 80.0)]
        );
    }
}

#[test]
fn app_requires_a_provider_and_rejects_replacing_it() {
    let mut app = create_app(AppConfig::default());
    let study = study();
    assert_eq!(
        app.run_backtest(&RisingClose, &study).unwrap_err(),
        BacktestError::InvalidInput(
            "register a backtest data provider with App::add_data_provider"
        )
    );
    app.add_data_provider(InMemoryOhlcvDataProvider::new(vec![]))
        .unwrap();
    assert!(
        app.add_data_provider(InMemoryOhlcvDataProvider::new(vec![]))
            .is_err()
    );
}

#[test]
fn app_container_resolves_a_replacement_engine() {
    struct AlternateEngine;

    impl BacktestEngine for AlternateEngine {
        fn run(
            &self,
            study: &Study,
            strategy: &dyn Strategy,
            bars: &[Bar],
        ) -> Result<BacktestResult> {
            Ok(BacktestResult {
                trading_symbol: study.universe.trading_symbol.clone(),
                event_driven: false,
                metadata: Default::default(),
                deposits: vec![],
                signal_events: vec![],
                run_reports: vec![],
                run_id: None,
                study_name: study.name.clone(),
                strategy_name: strategy.name().into(),
                fills: Vec::new(),
                portfolio_snapshots: Vec::new(),
                position_snapshots: Vec::new(),
                equity: Vec::new(),
                final_equity: bars[0].close,
                decision_traces: Vec::new(),
            })
        }
    }

    let mut app = App::with_backtesting(BacktestingModule::with_engine(AlternateEngine));
    let study = study();
    app.add_data_provider(InMemoryOhlcvDataProvider::new(vec![candle(
        Bar::from_close(3, 42.0),
    )]))
    .unwrap();
    let report = app.run_backtest(&RisingClose, &study).unwrap();
    assert_eq!(report.final_equity, 42.0);
}

#[test]
fn container_uses_the_repository_override_for_each_run() {
    struct ObservedRepository {
        fills: Vec<Fill>,
        recorded_batches: Arc<Mutex<Vec<Vec<Fill>>>>,
    }

    impl TradeRepository for ObservedRepository {
        fn record(&mut self, fill: Fill) -> Result<()> {
            self.fills.push(fill);
            Ok(())
        }

        fn into_fills(self: Box<Self>) -> Result<Vec<Fill>> {
            self.recorded_batches
                .lock()
                .unwrap()
                .push(self.fills.clone());
            Ok(self.fills)
        }
    }

    let recorded_batches = Arc::new(Mutex::new(Vec::new()));
    let backtesting = BacktestingModule::with_trade_repository({
        let recorded_batches = Arc::clone(&recorded_batches);
        move || {
            Box::new(ObservedRepository {
                fills: Vec::new(),
                recorded_batches: Arc::clone(&recorded_batches),
            })
        }
    });
    let container = AppContainer::with_backtesting(backtesting);
    let study = study();
    let bars = [
        Bar::from_close(2, 2.0),
        Bar::from_close(3, 4.0),
        Bar::from_close(4, 3.0),
    ];
    let backtester = container.backtester(InMemoryDataProvider::new(&study.universe, &bars));

    let first = backtester.run(&RisingClose, &study).unwrap();
    let second = backtester.run(&RisingClose, &study).unwrap();
    assert_eq!(first.fills.len(), 2);
    assert_eq!(
        recorded_batches.lock().unwrap().as_slice(),
        [first.fills, second.fills]
    );
}

#[test]
fn container_propagates_trade_repository_failures() {
    struct FailingRepository;

    impl TradeRepository for FailingRepository {
        fn record(&mut self, _: Fill) -> Result<()> {
            Err(BacktestError::TradeStorage("cannot record fill".into()))
        }

        fn into_fills(self: Box<Self>) -> Result<Vec<Fill>> {
            panic!("a failed write must abort the run");
        }
    }

    let backtesting = BacktestingModule::with_trade_repository(|| Box::new(FailingRepository));
    let container = AppContainer::with_backtesting(backtesting);
    let study = study();
    let bars = [Bar::from_close(2, 2.0), Bar::from_close(3, 4.0)];
    let error = container
        .backtester(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&RisingClose, &study)
        .unwrap_err();
    assert_eq!(
        error,
        BacktestError::TradeStorage("cannot record fill".into())
    );
}

#[test]
fn rejects_a_window_with_only_warmup_data() {
    let study = study();
    let bars = [Bar::from_close(2, 4.0)];
    let error = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&RisingClose, &study)
        .unwrap_err();
    assert_eq!(error, BacktestError::NoData);
}

#[test]
fn rejects_unaligned_strategy_output() {
    struct Unaligned;

    impl Strategy for Unaligned {
        fn name(&self) -> &str {
            "unaligned"
        }

        fn generate_signals(&self, _: &[Bar]) -> Result<Vec<Signal>> {
            Ok(Vec::new())
        }
    }

    let study = study();
    let bars = [Bar::from_close(3, 4.0)];
    let error = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&Unaligned, &study)
        .unwrap_err();
    assert_eq!(
        error,
        BacktestError::SignalCount {
            expected: 1,
            actual: 0
        }
    );
}

struct AlwaysEnter(LongRules);

impl Strategy for AlwaysEnter {
    fn name(&self) -> &str {
        "always-enter"
    }

    fn long_rules(&self) -> LongRules {
        self.0
    }

    fn generate_signals(&self, bars: &[Bar]) -> Result<Vec<Signal>> {
        Ok(vec![Signal::OpenLong; bars.len()])
    }
}

#[test]
fn trailing_stop_uses_peak_and_cooldown_blocks_early_reentry() {
    let study = study();
    let bars = [
        Bar::from_close(3, 100.0),
        Bar::from_close(4, 125.0),
        Bar::from_close(5, 110.0),
        Bar::from_close(6, 108.0),
    ];
    let backtester = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars));
    let report = backtester
        .run(
            &AlwaysEnter(LongRules {
                stop_loss: Some(StopLoss::Trailing(0.10)),
                entry_cooldown_bars: 4,
                ..LongRules::default()
            }),
            &study,
        )
        .unwrap();
    assert_eq!(
        report
            .fills
            .iter()
            .map(|f| (f.timestamp, f.signal))
            .collect::<Vec<_>>(),
        [(3, Signal::OpenLong), (5, Signal::CloseLong)]
    );
    assert_eq!(report.final_equity, 110.0);
}

#[test]
fn take_profit_exits_at_threshold_and_exposure_can_block_entry() {
    let study = study();
    let bars = [Bar::from_close(3, 100.0), Bar::from_close(4, 125.0)];
    let backtester = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars));
    let mut rules = LongRules {
        take_profit: Some(0.25),
        stop_loss: Some(StopLoss::Fixed(0.10)),
        ..LongRules::default()
    };
    let report = backtester.run(&AlwaysEnter(rules), &study).unwrap();
    assert_eq!(report.fills.len(), 2);
    assert_eq!(report.fills[1].signal, Signal::CloseLong);
    assert_eq!(report.final_equity, 125.0);

    rules.max_exposure = Some(0.50);
    assert!(
        backtester
            .run(&AlwaysEnter(rules), &study)
            .unwrap()
            .fills
            .is_empty()
    );
}
