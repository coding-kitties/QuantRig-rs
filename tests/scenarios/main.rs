use quantrig_rs::app::{
    App, AppConfig, BacktestMode, BacktestRunConfiguration, ConfluenceScoringStrategy, DataSource,
    EventStateBackend, IndicatorExecution, LongRules, PositionSize, Schedule, TimeFrame,
    create_app,
};
use quantrig_rs::app::{
    BacktestDateRange, BacktestError, BacktestWindow, Comparison, ConfluenceScoreConfig,
    IndicatorConfig, ScalingRules, Signal, SignalSide, Study, Universe,
};
use quantrig_rs::infrastructure::data_providers::CsvOhlcvDataProvider;
use quantrig_rs::services::backtesting::{load_run_reports, load_signals};
#[path = "../strategies/support/mod.rs"]
mod support;
use support::{card, indicator};
mod event_backtests;
mod test_deterministic_pnl_scenarios;
mod test_strategy_with_scaling_rules;
mod test_strategy_with_stop_losses_take_profits;
mod test_strategy_with_trading_costs;
mod vector_vs_event_backtests;
mod vectorized_backtests;

struct Cycle(f64);

const MODES: [BacktestMode; 2] = [BacktestMode::Vector, BacktestMode::EventDriven];
const START: i64 = 1_608_422_400;
const STEP: i64 = 7200;

struct Scenario {
    short_rules: Option<LongRules>,
    fixed: Option<f64>,
    symbol: &'static str,
    size: f64,
    rules: LongRules,
    cards: Vec<ConfluenceScoreConfig>,
}

impl Scenario {
    fn new(actions: &[(SignalSide, f64)]) -> Self {
        Self {
            fixed: None,
            short_rules: None,
            symbol: "BTC",
            size: 20.,
            rules: LongRules::default(),
            cards: actions
                .iter()
                .map(|&(side, price)| card(&format!("{side:?}"), side, price, Comparison::Equal))
                .collect(),
        }
    }
}

impl ConfluenceScoringStrategy for Scenario {
    fn metadata(&self) -> serde_json::Map<String, serde_json::Value> {
        [
            ("instrument".into(), self.symbol.into()),
            ("version".into(), 1.into()),
        ]
        .into_iter()
        .collect()
    }
    fn algorithm_id(&self) -> &str {
        self.symbol
    }
    fn schedule(&self) -> Schedule {
        Schedule::every(TimeFrame::TwoHours)
    }
    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![match self.fixed {
            Some(amount) => PositionSize::fixed(self.symbol, amount),
            None => PositionSize::percentage(self.symbol, self.size),
        }]
    }
    fn data_sources(&self) -> Vec<DataSource> {
        vec![
            DataSource::ohlcv(format!("{}/EUR", self.symbol), TimeFrame::TwoHours)
                .market("BITVAVO")
                .identifier(self.symbol),
        ]
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![indicator().execution(IndicatorExecution::Precompute)]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        self.cards.clone()
    }
    fn long_rules(&self) -> LongRules {
        self.rules
    }
    fn short_rules(&self) -> LongRules {
        self.short_rules.unwrap_or(self.rules)
    }
}

fn synthetic(mode: BacktestMode, prices: &[(f64, f64)]) -> (App, Study) {
    use quantrig_rs::infrastructure::data_providers::{InMemoryOhlcvDataProvider, OhlcvBar};
    let mut app = create_app(AppConfig {
        backtest_mode: mode,
        ..Default::default()
    });
    let candles = prices
        .iter()
        .enumerate()
        .map(|(i, &(open, close))| OhlcvBar {
            timestamp: START + i as i64 * STEP,
            open,
            close,
            high: open.max(close),
            low: open.min(close),
            volume: 1.,
        })
        .collect();
    app.add_data_provider(InMemoryOhlcvDataProvider::new(candles))
        .unwrap();
    (app, study("synthetic", START, 1, prices.len() as i64))
}

fn study(name: &str, start: i64, first: i64, last: i64) -> Study {
    Study {
        name: name.into(),
        universe: Universe {
            market: "BITVAVO".into(),
            symbol: "BTC".into(),
            trading_symbol: "EUR".into(),
        },
        initial_capital: 100.,
        window: BacktestWindow {
            warmup_start: Some(start),
            train_range: BacktestDateRange::new(start + first * STEP, start + last * STEP).unwrap(),
        },
    }
}

impl ConfluenceScoringStrategy for Cycle {
    fn algorithm_id(&self) -> &str {
        "cycle"
    }
    fn schedule(&self) -> Schedule {
        Schedule::every(TimeFrame::TwoHours)
    }
    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![PositionSize::percentage("BTC", self.0)]
    }
    fn data_sources(&self) -> Vec<DataSource> {
        vec![
            DataSource::ohlcv("BTC/EUR", TimeFrame::TwoHours)
                .market("BITVAVO")
                .identifier("prices"),
        ]
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![indicator().execution(IndicatorExecution::Precompute)]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        vec![
            card("buy", SignalSide::OpenLong, 110.0, Comparison::Equal),
            card("sell", SignalSide::CloseLong, 90.0, Comparison::Equal),
            card("short", SignalSide::OpenShort, 120.0, Comparison::Equal),
            card("cover", SignalSide::CloseShort, 90.0, Comparison::Equal),
        ]
    }
}

fn cycle(backtest_mode: BacktestMode) -> (App, Study) {
    fixture(backtest_mode, "LONG_SHORT_CYCLE")
}

fn fixture(backtest_mode: BacktestMode, name: &str) -> (App, Study) {
    let mut app = create_app(AppConfig {
        backtest_mode,
        ..Default::default()
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/resources/test_data/ohlcv")
        .join(format!("OHLCV_BTC-EUR_BITVAVO_2h_{name}.csv"));
    app.add_data_provider(CsvOhlcvDataProvider::new(path))
        .unwrap();
    (app, study(name, START, 6, 17))
}

struct StagedLong;

impl ConfluenceScoringStrategy for StagedLong {
    fn algorithm_id(&self) -> &str {
        "staged-long"
    }
    fn schedule(&self) -> Schedule {
        Schedule::every(TimeFrame::TwoHours)
    }
    fn position_sizes(&self) -> Vec<PositionSize> {
        vec![PositionSize::percentage("BTC", 80.)]
    }
    fn data_sources(&self) -> Vec<DataSource> {
        ConfluenceScoringStrategy::data_sources(&Cycle(80.))
    }
    fn indicator_configs(&self) -> Vec<IndicatorConfig> {
        vec![indicator().execution(IndicatorExecution::Precompute)]
    }
    fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
        vec![
            card(
                "buy",
                SignalSide::OpenLong,
                105.,
                Comparison::GreaterThanOrEqual,
            ),
            card("add", SignalSide::ScaleIn, 115., Comparison::Equal),
            card("reduce", SignalSide::ScaleOut, 118., Comparison::Equal),
            card("exit", SignalSide::CloseLong, 90., Comparison::Equal),
        ]
    }
    fn scaling_rules(&self) -> Option<ScalingRules> {
        Some(ScalingRules {
            max_entries: 2,
            initial_entry_fraction: 0.5,
            scale_in_fractions: vec![0.5],
            scale_out_fractions: vec![],
            cooldown_bars: 0,
            max_position_fraction: None,
        })
    }
    fn long_rules(&self) -> LongRules {
        LongRules {
            take_profit: Some(0.3),
            ..Default::default()
        }
    }
}
