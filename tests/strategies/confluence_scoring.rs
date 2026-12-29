use std::collections::BTreeMap;

use quantrig_rs::{
    app::{
        BacktestDateRange, BacktestError, BacktestWindow, Backtester, Bar, Comparison,
        ConfluenceScoreConfig, ConfluenceScoringEngine, IndicatorConfig, IndicatorRule,
        LookbackScope, ReadinessPolicy, ScalingRules, ScoreExpression, Signal, SignalSide,
        Strategy, StrategyContext, Study, Universe,
    },
    infrastructure::data_providers::InMemoryDataProvider,
};

fn bars(closes: &[f64]) -> Vec<Bar> {
    closes
        .iter()
        .enumerate()
        .map(|(index, close)| Bar {
            timestamp: index as i64 + 1,
            close: *close,
            high: *close + 1.0,
            low: *close - 1.0,
        })
        .collect()
}

fn indicator() -> IndicatorConfig {
    IndicatorConfig::from_parts("close", 1, |bars| {
        Ok(BTreeMap::from([(
            "value".to_owned(),
            bars.iter().map(|bar| bar.close).collect(),
        )]))
    })
    .unwrap()
}

fn card(
    id: &str,
    side: SignalSide,
    threshold: f64,
    comparison: Comparison,
) -> ConfluenceScoreConfig {
    let rule = IndicatorRule::from_parts(
        "close",
        "value",
        threshold,
        comparison,
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    let rules = BTreeMap::from([("trigger".to_owned(), rule)]);
    let thresholds = BTreeMap::from([("primary".to_owned(), 1.0)]);
    if side == SignalSide::ScaleIn {
        ConfluenceScoreConfig::scale_in(id, 0, rules, thresholds).unwrap()
    } else {
        ConfluenceScoreConfig::from_parts(id, side, rules, thresholds).unwrap()
    }
}

fn study(bars: &[Bar]) -> Study {
    Study {
        name: "confluence-test".into(),
        universe: Universe {
            market: "TEST".into(),
            symbol: "BTC".into(),
            trading_symbol: "EUR".into(),
        },
        window: BacktestWindow {
            train_range: BacktestDateRange::new(bars[0].timestamp, bars[bars.len() - 1].timestamp)
                .unwrap(),
            warmup_start: None,
        },
        initial_capital: 100.0,
    }
}

#[test]
fn declarative_strategy_precomputes_once_per_run_and_sizes_from_percentage() {
    use quantrig_rs::app::{
        AppConfig, BacktestMode, ConfluenceScoringStrategy, DataSource, IndicatorExecution,
        IndicatorOutputs, PositionSize, Schedule, TimeFrame, create_app,
    };
    use quantrig_rs::infrastructure::data_providers::{InMemoryOhlcvDataProvider, OhlcvBar};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Definition {
        calls: Arc<AtomicUsize>,
        frame: TimeFrame,
    }
    impl ConfluenceScoringStrategy for Definition {
        fn algorithm_id(&self) -> &str {
            "declarative"
        }
        fn schedule(&self) -> Schedule {
            Schedule::every(self.frame)
        }
        fn position_sizes(&self) -> Vec<PositionSize> {
            vec![PositionSize::percentage("BTC", 20.0)]
        }
        fn data_sources(&self) -> Vec<DataSource> {
            vec![
                DataSource::ohlcv("BTC/EUR", TimeFrame::Minute)
                    .identifier("prices")
                    .market("TEST")
                    .warmup_window(2),
            ]
        }
        fn indicator_configs(&self) -> Vec<IndicatorConfig> {
            let calls = self.calls.clone();
            vec![
                IndicatorConfig::new("close")
                    .data_source("prices")
                    .minimum_history(2)
                    .output_columns(["price"])
                    .execution(IndicatorExecution::Precompute)
                    .calculate(move |bars| {
                        calls.fetch_add(1, Ordering::Relaxed);
                        Ok(IndicatorOutputs::from([(
                            "price".into(),
                            bars.iter().map(|b| b.close).collect(),
                        )]))
                    }),
            ]
        }
        fn confluence_cards(&self) -> Vec<ConfluenceScoreConfig> {
            vec![
                ConfluenceScoreConfig::new("entry")
                    .side(SignalSide::OpenLong)
                    .rule(
                        "positive",
                        IndicatorRule::new("close", "price")
                            .greater_than(0.0)
                            .group_weight("price", 1.0),
                    )
                    .group_threshold("price", 1.0),
            ]
        }
    }

    let mut study = study(&bars(&[1.0, 2.0]));
    study.window.train_range = BacktestDateRange::new(120, 240).unwrap();
    for (backtest_mode, expected_time) in [
        (BacktestMode::Vector, 120),
        (BacktestMode::EventDriven, 180),
    ] {
        let mut app = create_app(AppConfig {
            backtest_mode,
            ..Default::default()
        });
        app.add_data_provider(InMemoryOhlcvDataProvider::new(
            [0, 60, 120, 180]
                .map(|timestamp| OhlcvBar {
                    timestamp,
                    open: 10.0,
                    close: 10.0,
                    high: 10.0,
                    low: 10.0,
                    volume: 0.0,
                })
                .to_vec(),
        ))
        .unwrap();
        let mut strategy = Definition {
            calls: Arc::default(),
            frame: TimeFrame::Minute,
        };
        for run in 1..=2 {
            let report = app.run_backtest(&strategy, &study).unwrap();
            assert_eq!(strategy.calls.load(Ordering::Relaxed), run);
            assert_eq!(report.fills.len(), 1);
            assert_eq!(
                (report.fills[0].timestamp, report.fills[0].quantity),
                (expected_time, 2.0)
            );
        }
        strategy.frame = TimeFrame::Day;
        assert!(app.run_backtest(&strategy, &study).is_err());
        assert_eq!(strategy.calls.load(Ordering::Relaxed), 2);
    }
}

#[test]
fn normal_and_override_paths_include_thresholds_but_cannot_bypass_gates() {
    let mut entry = card("entry", SignalSide::OpenLong, 10.0, Comparison::Equal);
    for (name, threshold) in [("extreme", 20.0), ("eligible", 5.0), ("blocked", 25.0)] {
        entry.rules.insert(
            name.into(),
            IndicatorRule::from_parts(
                "close",
                "value",
                threshold,
                Comparison::GreaterThanOrEqual,
                BTreeMap::new(),
            )
            .unwrap(),
        );
    }
    entry.override_triggers = Some(ScoreExpression::Any(vec![
        ScoreExpression::All(vec![
            ScoreExpression::Rule("extreme".into()),
            ScoreExpression::Not(Box::new(ScoreExpression::Rule("blocked".into()))),
        ]),
        ScoreExpression::AtLeast {
            minimum: 2,
            expressions: vec![
                ScoreExpression::Rule("extreme".into()),
                ScoreExpression::Rule("blocked".into()),
            ],
        },
    ]));
    entry.requirements = vec![("eligible".into(), ScoreExpression::Rule("eligible".into()))];
    entry.vetoes = vec![("blocked".into(), ScoreExpression::Rule("blocked".into()))];
    for (price, normal, override_path, blocked, qualifies) in [
        (4.0, false, false, false, false),
        (10.0, true, false, false, true),
        (20.0, false, true, false, true),
        (25.0, false, true, true, false),
    ] {
        let strategy =
            ConfluenceScoringEngine::new("paths", "BTC", vec![indicator()], vec![entry.clone()])
                .unwrap();
        let bars = bars(&[price]);
        let intents = strategy
            .generate_intents(
                &bars,
                &StrategyContext {
                    symbol: "BTC".into(),
                    ..StrategyContext::default()
                },
            )
            .unwrap();
        let traces = strategy.decision_traces();
        let trace = &traces[0];
        assert_eq!(
            (trace.normal_path, trace.override_path),
            (normal, override_path)
        );
        assert_eq!(trace.requirements_passed, price >= 5.0);
        assert_eq!(trace.veto_triggered, blocked);
        assert_eq!(trace.passed, qualifies);
        assert_eq!(intents.len(), usize::from(qualifies));
    }

    // An override can match while a hard requirement stays false.
    entry.requirements[0].1 = ScoreExpression::Rule("trigger".into());
    let strategy =
        ConfluenceScoringEngine::new("paths", "BTC", vec![indicator()], vec![entry]).unwrap();
    assert_eq!(
        strategy.generate_signal_series(&bars(&[20.0])).unwrap()[0].values,
        [false]
    );
}

#[test]
fn batch_masks_fail_closed_until_indicator_values_are_available() {
    let indicator = IndicatorConfig::from_parts("close", 2, |_| {
        Ok(BTreeMap::from([(
            "value".into(),
            vec![20.0, f64::NAN, f64::INFINITY, 20.0],
        )]))
    })
    .unwrap();
    let entry = card(
        "entry",
        SignalSide::OpenLong,
        20.0,
        Comparison::GreaterThanOrEqual,
    );
    let strategy =
        ConfluenceScoringEngine::new("batch", "BTC", vec![indicator], vec![entry]).unwrap();
    let masks = strategy.generate_signal_series(&bars(&[20.0; 4])).unwrap();
    assert_eq!(masks.len(), 1);
    assert_eq!(
        (
            masks[0].symbol.as_str(),
            masks[0].side,
            masks[0].source.as_str()
        ),
        ("BTC", SignalSide::OpenLong, "entry")
    );
    assert_eq!(masks[0].values, [false, false, false, true]);
}

#[test]
fn score_configuration_rejects_unknown_references_and_unreachable_thresholds() {
    let entry = card(
        "entry",
        SignalSide::OpenLong,
        10.0,
        Comparison::GreaterThanOrEqual,
    );
    for (expression, expected) in [
        (
            ScoreExpression::Rule("missing".into()),
            "expression references an unknown rule",
        ),
        (
            ScoreExpression::Threshold {
                group: "missing".into(),
                minimum: 1.0,
            },
            "expression references an invalid scoring group",
        ),
        (
            ScoreExpression::Threshold {
                group: "primary".into(),
                minimum: 2.0,
            },
            "override threshold exceeds its maximum score",
        ),
    ] {
        let mut entry = entry.clone();
        entry.override_triggers = Some(ScoreExpression::All(vec![expression]));
        let result = ConfluenceScoringEngine::new("invalid", "BTC", vec![indicator()], vec![entry]);
        assert_eq!(result.unwrap_err(), BacktestError::InvalidInput(expected));
    }
}

#[test]
fn batch_comparisons_preserve_exact_threshold_boundaries() {
    for (comparison, expected) in [
        (Comparison::LessThan, [true, false, false]),
        (Comparison::LessThanOrEqual, [true, true, false]),
        (Comparison::GreaterThan, [false, false, true]),
        (Comparison::GreaterThanOrEqual, [false, true, true]),
        (Comparison::Equal, [false, true, false]),
        (Comparison::NotEqual, [true, false, true]),
    ] {
        let entry = card("entry", SignalSide::OpenLong, 10.0, comparison);
        let strategy =
            ConfluenceScoringEngine::new("compare", "BTC", vec![indicator()], vec![entry]).unwrap();
        assert_eq!(
            strategy
                .generate_signal_series(&bars(&[9.0, 10.0, 11.0]))
                .unwrap()[0]
                .values,
            expected,
        );
    }
}

#[test]
fn negative_evidence_can_make_a_multi_group_card_fail() {
    let mut entry = card(
        "entry",
        SignalSide::OpenLong,
        10.0,
        Comparison::GreaterThanOrEqual,
    );
    entry
        .rules
        .get_mut("trigger")
        .unwrap()
        .group_weights
        .insert("secondary".into(), 2.0);
    entry.rules.insert(
        "penalty".into(),
        IndicatorRule::from_parts(
            "close",
            "value",
            20.0,
            Comparison::GreaterThanOrEqual,
            BTreeMap::from([("secondary".into(), -1.0)]),
        )
        .unwrap(),
    );
    entry.group_thresholds.insert("secondary".into(), 2.0);
    let strategy =
        ConfluenceScoringEngine::new("signed", "BTC", vec![indicator()], vec![entry]).unwrap();
    assert_eq!(
        strategy
            .generate_signal_series(&bars(&[10.0, 20.0]))
            .unwrap()[0]
            .values,
        [true, false],
    );
}

#[test]
fn batch_evaluation_rejects_missing_outputs_and_length_mismatches() {
    for (output, values, expected) in [
        (
            "different",
            vec![10.0, 10.0],
            "indicator output is not configured",
        ),
        (
            "value",
            vec![10.0],
            "indicator outputs must be named and aligned with bars",
        ),
    ] {
        let indicator = IndicatorConfig::from_parts("close", 1, move |_| {
            Ok(BTreeMap::from([(output.into(), values.clone())]))
        })
        .unwrap();
        let entry = card(
            "entry",
            SignalSide::OpenLong,
            10.0,
            Comparison::GreaterThanOrEqual,
        );
        let strategy =
            ConfluenceScoringEngine::new("invalid", "BTC", vec![indicator], vec![entry]).unwrap();
        assert_eq!(
            strategy
                .generate_signal_series(&bars(&[10.0, 10.0]))
                .unwrap_err(),
            BacktestError::InvalidInput(expected),
        );
    }
}

#[test]
fn score_cards_emit_traced_entry_and_exit_fills() {
    let bars = bars(&[5.0, 6.0, 25.0]);
    let study = study(&bars);
    let strategy = ConfluenceScoringEngine::new(
        "confluence",
        "BTC",
        vec![indicator()],
        vec![
            card(
                "oversold",
                SignalSide::OpenLong,
                10.0,
                Comparison::LessThanOrEqual,
            ),
            card(
                "recovered",
                SignalSide::CloseLong,
                20.0,
                Comparison::GreaterThanOrEqual,
            ),
        ],
    )
    .unwrap()
    .with_position_fraction(0.5)
    .unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();

    assert_eq!(
        report
            .fills
            .iter()
            .map(|fill| (fill.timestamp, fill.signal))
            .collect::<Vec<_>>(),
        [(1, Signal::OpenLong), (3, Signal::CloseLong)]
    );
    assert!(
        report
            .fills
            .iter()
            .all(|fill| fill.decision_trace.is_some())
    );
    assert!(!report.decision_traces.is_empty());
    assert_eq!(report.final_equity, 300.0);
}

#[test]
fn scale_in_stages_advance_only_after_accepted_fills() {
    let bars = bars(&[10.0, 8.0, 9.0]);
    let study = study(&bars);
    let scale_in = card(
        "first-add",
        SignalSide::ScaleIn,
        8.0,
        Comparison::LessThanOrEqual,
    );
    let strategy = ConfluenceScoringEngine::new(
        "ladder",
        "BTC",
        vec![indicator()],
        vec![
            card(
                "entry",
                SignalSide::OpenLong,
                10.0,
                Comparison::LessThanOrEqual,
            ),
            scale_in,
        ],
    )
    .unwrap()
    .with_scaling_rules(ScalingRules {
        max_entries: 2,
        initial_entry_fraction: 0.25,
        scale_in_fractions: vec![0.25],
        scale_out_fractions: vec![0.5],
        cooldown_bars: 0,
        max_position_fraction: None,
    })
    .unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();

    assert_eq!(
        report
            .fills
            .iter()
            .map(|fill| (fill.timestamp, fill.signal))
            .collect::<Vec<_>>(),
        [(1, Signal::OpenLong), (2, Signal::ScaleIn)]
    );
    assert_eq!(report.final_equity, 100.625);
}

#[test]
fn position_scoped_lookback_does_not_reuse_pre_entry_evidence() {
    let bars = bars(&[10.0, 10.0, 5.0, 10.0, 10.0]);
    let study = study(&bars);
    let mut close_rule = IndicatorRule::from_parts(
        "close",
        "value",
        9.0,
        Comparison::GreaterThanOrEqual,
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    close_rule.output = "exit".into();
    close_rule.lookback_period = 3;
    close_rule.lookback_scope = LookbackScope::Position;
    let exit = ConfluenceScoreConfig::from_parts(
        "position-exit",
        SignalSide::CloseLong,
        BTreeMap::from([("confirmed".to_owned(), close_rule)]),
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    let strategy = ConfluenceScoringEngine::new(
        "position-scoped",
        "BTC",
        vec![
            IndicatorConfig::from_parts("close", 1, |bars| {
                Ok(BTreeMap::from([
                    (
                        "value".to_owned(),
                        bars.iter().map(|bar| bar.close).collect(),
                    ),
                    ("exit".to_owned(), vec![10.0; bars.len()]),
                ]))
            })
            .unwrap(),
        ],
        vec![
            card(
                "entry",
                SignalSide::OpenLong,
                5.0,
                Comparison::LessThanOrEqual,
            ),
            exit,
        ],
    )
    .unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();

    assert_eq!(
        report
            .fills
            .iter()
            .map(|fill| (fill.timestamp, fill.signal))
            .collect::<Vec<_>>(),
        [(3, Signal::OpenLong), (5, Signal::CloseLong)]
    );
}

#[test]
fn short_cards_open_and_close_a_short_position() {
    let bars = bars(&[20.0, 10.0]);
    let study = study(&bars);
    let strategy = ConfluenceScoringEngine::new(
        "short-confluence",
        "BTC",
        vec![indicator()],
        vec![
            card(
                "short-entry",
                SignalSide::OpenShort,
                15.0,
                Comparison::GreaterThanOrEqual,
            ),
            card(
                "short-exit",
                SignalSide::CloseShort,
                12.0,
                Comparison::LessThanOrEqual,
            ),
        ],
    )
    .unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();

    assert_eq!(
        report
            .fills
            .iter()
            .map(|fill| fill.signal)
            .collect::<Vec<_>>(),
        [Signal::OpenShort, Signal::CloseShort]
    );
    assert_eq!(report.final_equity, 150.0);
}

#[test]
fn continuous_delay_resets_when_the_card_stops_qualifying() {
    let bars = bars(&[5.0, 20.0, 5.0, 5.0, 5.0]);
    let study = study(&bars);
    let mut delayed_entry = card(
        "delayed-entry",
        SignalSide::OpenLong,
        10.0,
        Comparison::LessThanOrEqual,
    );
    delayed_entry.initial_delay = 2;
    let strategy = ConfluenceScoringEngine::new(
        "delayed-confluence",
        "BTC",
        vec![indicator()],
        vec![delayed_entry],
    )
    .unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();

    assert_eq!(
        report
            .fills
            .iter()
            .map(|fill| fill.timestamp)
            .collect::<Vec<_>>(),
        [5]
    );
}

#[test]
fn qualification_path_readiness_can_ignore_unrelated_cold_rules() {
    let bars = bars(&[5.0, 5.0]);
    let study = study(&bars);
    let setup = IndicatorRule::from_parts(
        "close",
        "value",
        10.0,
        Comparison::LessThanOrEqual,
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    let cold = IndicatorRule::from_parts(
        "late",
        "value",
        10.0,
        Comparison::LessThanOrEqual,
        BTreeMap::new(),
    )
    .unwrap();
    let mut entry = ConfluenceScoreConfig::from_parts(
        "entry",
        SignalSide::OpenLong,
        BTreeMap::from([("setup".to_owned(), setup), ("cold".to_owned(), cold)]),
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    entry.override_triggers = Some(ScoreExpression::Rule("setup".into()));
    entry.readiness_policy = ReadinessPolicy::QualificationPaths;
    let strategy = ConfluenceScoringEngine::new(
        "qualification-path",
        "BTC",
        vec![
            indicator(),
            IndicatorConfig::from_parts("late", 3, |bars| {
                Ok(BTreeMap::from([(
                    "value".to_owned(),
                    bars.iter().map(|bar| bar.close).collect(),
                )]))
            })
            .unwrap(),
        ],
        vec![entry],
    )
    .unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();

    assert_eq!(report.fills.len(), 1);
    assert_eq!(report.fills[0].signal, Signal::OpenLong);
}

#[test]
fn max_group_aggregation_credits_only_the_largest_matching_rule() {
    let bars = bars(&[5.0, 5.0]);
    let study = study(&bars);
    let first = IndicatorRule::from_parts(
        "close",
        "value",
        10.0,
        Comparison::LessThanOrEqual,
        BTreeMap::from([("primary".to_owned(), 1.0)]),
    )
    .unwrap();
    let second = IndicatorRule::from_parts(
        "close",
        "value",
        10.0,
        Comparison::LessThanOrEqual,
        BTreeMap::from([("primary".to_owned(), 2.0)]),
    )
    .unwrap();
    let mut entry = ConfluenceScoreConfig::from_parts(
        "entry",
        SignalSide::OpenLong,
        BTreeMap::from([("first".to_owned(), first), ("second".to_owned(), second)]),
        BTreeMap::from([("primary".to_owned(), 2.0)]),
    )
    .unwrap();
    entry
        .group_aggregation
        .insert("primary".into(), quantrig_rs::app::GroupAggregation::Max);
    let strategy =
        ConfluenceScoringEngine::new("max-scoring", "BTC", vec![indicator()], vec![entry]).unwrap();
    let report = Backtester::new(InMemoryDataProvider::new(&study.universe, &bars))
        .run(&strategy, &study)
        .unwrap();
    let trace = report.fills[0].decision_trace.as_ref().unwrap();

    assert_eq!(trace.groups[0].score, 2.0);
    assert_eq!(trace.groups[0].matches, 2);
    assert_eq!(trace.rules.iter().map(|rule| rule.points).sum::<f64>(), 2.0);
}
