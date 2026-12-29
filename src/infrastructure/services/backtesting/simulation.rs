use crate::domain::backtesting::{
    BacktestResult, EquityPoint, Fill, RunConfiguration, SnapshotInterval, TradeRepository,
};
use crate::domain::models::{Bar, OrderSide, Portfolio};
use crate::domain::{BacktestError, Result};
use crate::infrastructure::repositories::Repositories;
use crate::services::trading::{
    FillRecorder, OrderService, PortfolioService, PortfolioSnapshotService, PositionService,
    PositionSnapshotService,
};
use crate::strategies::{
    LongRules, ScalingRules, Signal, SignalIntent, SignalSide, StopLoss, Strategy, StrategyContext,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecutionTiming {
    SignalClose,
    NextClose,
}

pub(crate) fn run_simulation(
    timing: ExecutionTiming,
    config: RunConfiguration<'_>,
    strategy: &dyn Strategy,
    bars: &[Bar],
    create_repository: impl FnOnce() -> Box<dyn TradeRepository>,
) -> Result<BacktestResult> {
    strategy.validate_strategy()?;
    let study = config.study;
    let range = study.window.train_range;
    if bars.windows(2).any(|w| w[0].timestamp >= w[1].timestamp)
        || bars.last().is_some_and(|bar| bar.timestamp > range.end())
    {
        return Err(BacktestError::InvalidInput(
            "bars must be strictly ordered and end within the range",
        ));
    }
    // Keep earlier bars for signal history, but start execution at `first`.
    let first = bars.partition_point(|bar| bar.timestamp < range.start());
    if first == bars.len() {
        return Err(BacktestError::NoData);
    }
    if bars.iter().any(|bar| {
        !bar.high.is_finite()
            || !bar.low.is_finite()
            || !bar.close.is_finite()
            || bar.low <= 0.0
            || bar.low > bar.close
            || bar.close > bar.high
    }) {
        return Err(BacktestError::InvalidInput(
            "prices must be finite and satisfy 0 < low <= close <= high",
        ));
    }
    if strategy
        .symbol()
        .is_some_and(|symbol| symbol != study.universe.symbol)
    {
        return Err(BacktestError::InvalidInput(
            "strategy symbol must match the study universe",
        ));
    }
    if !study.initial_capital.is_finite() || study.initial_capital <= 0.0 {
        return Err(BacktestError::InvalidInput(
            "initial capital must be finite and positive",
        ));
    }
    let fraction = strategy.position_fraction();
    if !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0 {
        return Err(BacktestError::InvalidInput(
            "position fraction must be greater than zero and at most one",
        ));
    }
    let rules = strategy.long_rules();
    let scaling = strategy.scaling_rules();
    validate_rules(rules, scaling.as_ref())?;
    strategy.start_run();
    let signals = if timing == ExecutionTiming::NextClose || strategy.uses_contextual_signals() {
        None
    } else {
        Some(batch_signals(strategy, bars)?)
    };

    let mut entry_price = 0.0;
    let mut peak_close = 0.0_f64;
    let mut opened_at = None;
    let mut entry_count = 0;
    let mut scale_out_count = 0;
    let mut last_action = None;
    // Each strategy gets isolated accounting, even if the app is backed by SQLite.
    let repositories = Repositories::in_memory();
    let portfolios = PortfolioService::new(&repositories);
    let portfolio = portfolios.create(Portfolio::new(
        "backtest",
        &study.universe.trading_symbol,
        study.initial_capital,
        &study.universe.market,
    )?)?;
    let orders = OrderService::for_backtest(&repositories, portfolio.id);
    let positions = PositionService::new(&repositories, portfolio.id);
    let snapshots = PortfolioSnapshotService::new(&repositories, portfolio.id);
    let mut fills = FillRecorder::new(create_repository());
    let mut equity = Vec::with_capacity(bars.len() - first);
    let mut final_equity = study.initial_capital;
    let symbol = study.universe.symbol.as_str();
    let mut pending = None;

    for absolute_index in first..bars.len() {
        let bar = bars[absolute_index];
        let (cash, long_units, short_units) =
            account_balances(&portfolios, &positions, portfolio.id, symbol)?;
        let history = &bars[..=absolute_index];
        let context =
            |long_units, short_units, opened_at, entry_count, scale_out_count| StrategyContext {
                symbol: symbol.into(),
                bar_index: absolute_index,
                long_units,
                short_units,
                long_opened_at: if long_units > 0.0 { opened_at } else { None },
                short_opened_at: if short_units > 0.0 { opened_at } else { None },
                long_entry_count: if long_units > 0.0 { entry_count } else { 0 },
                short_entry_count: if short_units > 0.0 { entry_count } else { 0 },
                scale_out_count,
            };
        let intent = match timing {
            ExecutionTiming::SignalClose => {
                let context = context(
                    long_units,
                    short_units,
                    opened_at,
                    entry_count,
                    scale_out_count,
                );
                let signal = strategy_intent(strategy, history, signals.as_deref(), &context)?;
                risk_intent(
                    rules,
                    bar.close,
                    entry_price,
                    &mut peak_close,
                    &context,
                    strategy.name(),
                )
                .or(signal)
            }
            ExecutionTiming::NextClose => pending.take(),
        };
        if let Some(intent) = intent {
            let mut filled_quantity = None;
            let action_cooldown = scaling
                .as_ref()
                .map_or(rules.entry_cooldown_bars, |scaling| {
                    rules.entry_cooldown_bars.max(scaling.cooldown_bars)
                });
            let cooldown_elapsed = last_action
                .is_none_or(|last| absolute_index.saturating_sub(last) >= action_cooldown);
            let equity_before = account_equity(cash, long_units, short_units, bar.close)?;
            let base = if rules.size_from_equity {
                equity_before
            } else {
                study.initial_capital
            };
            let base_budget = base * fraction;

            match intent.side {
                SignalSide::OpenLong
                    if long_units == 0.0 && short_units == 0.0 && cooldown_elapsed =>
                {
                    let initial_fraction = scaling
                        .as_ref()
                        .map_or(1.0, |scaling| scaling.initial_entry_fraction);
                    let budget = (base_budget * initial_fraction).min(cash);
                    if exposure_allows(budget, 0.0, equity_before, cash, rules, scaling.as_ref()) {
                        let quantity = budget / bar.close;
                        ensure_quantity(quantity)?;
                        entry_price = bar.close;
                        peak_close = bar.close;
                        opened_at = Some(absolute_index);
                        entry_count = 1;
                        scale_out_count = 0;
                        filled_quantity = Some(quantity);
                    }
                }
                SignalSide::ScaleIn
                    if long_units > 0.0
                        && short_units == 0.0
                        && cooldown_elapsed
                        && scaling.as_ref().is_some_and(|scaling| {
                            entry_count < scaling.max_entries
                                && intent.scale_in_stage == Some(entry_count - 1)
                        }) =>
                {
                    let scaling = scaling.as_ref().expect("guarded above");
                    let budget =
                        (base_budget * scaling.scale_in_fraction(entry_count - 1)).min(cash);
                    if exposure_allows(
                        budget,
                        long_units * bar.close,
                        equity_before,
                        cash,
                        rules,
                        Some(scaling),
                    ) {
                        let added = budget / bar.close;
                        ensure_quantity(added)?;
                        entry_count += 1;
                        filled_quantity = Some(added);
                    }
                }
                SignalSide::OpenShort
                    if long_units == 0.0 && short_units == 0.0 && cooldown_elapsed =>
                {
                    let budget = base_budget.min(cash);
                    if exposure_allows(budget, 0.0, equity_before, cash, rules, scaling.as_ref()) {
                        let quantity = budget / bar.close;
                        ensure_quantity(quantity)?;
                        entry_price = bar.close;
                        peak_close = bar.close;
                        opened_at = Some(absolute_index);
                        entry_count = 1;
                        scale_out_count = 0;
                        filled_quantity = Some(quantity);
                    }
                }
                SignalSide::ScaleOut if long_units > 0.0 && cooldown_elapsed => {
                    let fraction = intent.scale_out_fraction.unwrap_or(0.5);
                    if !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0 {
                        return Err(BacktestError::InvalidInput(
                            "scale-out fraction must be in (0, 1]",
                        ));
                    }
                    let quantity = long_units * fraction;
                    scale_out_count += 1;
                    filled_quantity = Some(quantity);
                }
                SignalSide::CloseLong if long_units > 0.0 => {
                    let quantity = long_units;
                    reset_position(&mut opened_at, &mut entry_count, &mut scale_out_count);
                    filled_quantity = Some(quantity);
                }
                SignalSide::CloseShort if short_units > 0.0 => {
                    let quantity = short_units;
                    reset_position(&mut opened_at, &mut entry_count, &mut scale_out_count);
                    filled_quantity = Some(quantity);
                }
                _ => {}
            }

            if let Some(quantity) = filled_quantity {
                let side = match intent.side {
                    SignalSide::OpenLong | SignalSide::ScaleIn => OrderSide::Buy,
                    SignalSide::CloseLong | SignalSide::ScaleOut => OrderSide::Sell,
                    SignalSide::OpenShort => OrderSide::Short,
                    SignalSide::CloseShort => OrderSide::Cover,
                };
                orders.execute_at_close(symbol, side, quantity, bar, strategy.name())?;
                last_action = Some(absolute_index);
                if intent.side == SignalSide::ScaleOut
                    && positions
                        .get(symbol)?
                        .is_some_and(|position| position.amount == 0.0)
                {
                    reset_position(&mut opened_at, &mut entry_count, &mut scale_out_count);
                }
                fills.record_fill(Fill {
                    timestamp: bar.timestamp,
                    signal: to_legacy_signal(intent.side),
                    price: bar.close,
                    quantity,
                    source: intent.source,
                    decision_trace: intent.decision_trace,
                })?;
            }
        }
        let (cash, long_units, short_units) =
            account_balances(&portfolios, &positions, portfolio.id, symbol)?;
        final_equity = account_equity(cash, long_units, short_units, bar.close)?;
        equity.push(EquityPoint {
            timestamp: bar.timestamp,
            value: final_equity,
        });
        if timing == ExecutionTiming::NextClose {
            // The strategy sees this close and any fill from the previous bar,
            // but its own decision can only be executed on a subsequent bar.
            let context = context(
                long_units,
                short_units,
                opened_at,
                entry_count,
                scale_out_count,
            );
            let signal = strategy_intent(strategy, history, None, &context)?;
            pending = risk_intent(
                rules,
                bar.close,
                entry_price,
                &mut peak_close,
                &context,
                strategy.name(),
            )
            .or(signal);
        }
        let capture = match config.snapshot_interval {
            SnapshotInterval::Daily => bars.get(absolute_index + 1).is_none_or(|next| {
                next.timestamp.div_euclid(86_400) != bar.timestamp.div_euclid(86_400)
            }),
            SnapshotInterval::EveryTransaction => last_action == Some(absolute_index),
            SnapshotInterval::StrategyIteration => true,
        };
        if capture {
            snapshots.capture(bar.timestamp, final_equity)?;
        }
    }
    let portfolio_snapshots = snapshots.all()?;
    let position_snapshots = PositionSnapshotService::new(&repositories, portfolio.id).all()?;
    Ok(BacktestResult {
        study_name: study.name.clone(),
        strategy_name: strategy.name().into(),
        fills: fills.into_fills()?,
        portfolio_snapshots,
        position_snapshots,
        equity,
        final_equity,
        decision_traces: strategy.decision_traces(),
    })
}

fn batch_signals(strategy: &dyn Strategy, bars: &[Bar]) -> Result<Vec<Signal>> {
    let signals = strategy.generate_signals(bars)?;
    if signals.len() != bars.len() {
        return Err(BacktestError::SignalCount {
            expected: bars.len(),
            actual: signals.len(),
        });
    }
    Ok(signals)
}

fn strategy_intent(
    strategy: &dyn Strategy,
    history: &[Bar],
    signals: Option<&[Signal]>,
    context: &StrategyContext,
) -> Result<Option<SignalIntent>> {
    if let Some(signals) = signals {
        return Ok(legacy_intent(
            signals[context.bar_index],
            strategy.name(),
            context,
        ));
    }
    if strategy.uses_contextual_signals() {
        return choose_intent(
            strategy.generate_intents(history, context)?,
            &context.symbol,
        );
    }
    let signals = batch_signals(strategy, history)?;
    Ok(legacy_intent(
        signals[context.bar_index],
        strategy.name(),
        context,
    ))
}

fn risk_intent(
    rules: LongRules,
    close: f64,
    entry_price: f64,
    peak_close: &mut f64,
    context: &StrategyContext,
    strategy_name: &str,
) -> Option<SignalIntent> {
    let (long, side) = if context.long_units > 0.0 {
        *peak_close = peak_close.max(close);
        (true, SignalSide::CloseLong)
    } else if context.short_units > 0.0 {
        *peak_close = peak_close.min(close);
        (false, SignalSide::CloseShort)
    } else {
        return None;
    };
    let profit_hit = rules.take_profit.is_some_and(|profit| {
        if long {
            close >= entry_price * (1.0 + profit)
        } else {
            close <= entry_price * (1.0 - profit)
        }
    });
    let stop_hit = rules.stop_loss.is_some_and(|stop| {
        let (reference, loss) = match stop {
            StopLoss::Fixed(loss) => (entry_price, loss),
            StopLoss::Trailing(loss) => (*peak_close, loss),
        };
        if long {
            close <= reference * (1.0 - loss)
        } else {
            close >= reference * (1.0 + loss)
        }
    });
    (profit_hit || stop_hit).then(|| risk_exit(strategy_name, &context.symbol, side))
}

fn validate_rules(rules: LongRules, scaling: Option<&ScalingRules>) -> Result<()> {
    let valid_fraction = |value: f64| value.is_finite() && value > 0.0 && value <= 1.0;
    if rules
        .take_profit
        .is_some_and(|profit| !profit.is_finite() || profit <= 0.0)
        || rules.max_exposure.is_some_and(|cap| !valid_fraction(cap))
        || rules.stop_loss.is_some_and(|stop| match stop {
            StopLoss::Fixed(loss) | StopLoss::Trailing(loss) => {
                !valid_fraction(loss) || loss == 1.0
            }
        })
    {
        return Err(BacktestError::InvalidInput("invalid long risk rules"));
    }
    if scaling.is_some_and(|rules| {
        rules.max_entries == 0
            || !valid_fraction(rules.initial_entry_fraction)
            || rules
                .scale_in_fractions
                .iter()
                .chain(&rules.scale_out_fractions)
                .any(|fraction| !valid_fraction(*fraction))
            || rules
                .max_position_fraction
                .is_some_and(|cap| !valid_fraction(cap))
    }) {
        return Err(BacktestError::InvalidInput("invalid scaling rules"));
    }
    Ok(())
}

fn legacy_intent(signal: Signal, source: &str, context: &StrategyContext) -> Option<SignalIntent> {
    let side = match signal {
        Signal::Hold => return None,
        Signal::OpenLong => SignalSide::OpenLong,
        Signal::CloseLong => SignalSide::CloseLong,
        Signal::ScaleIn => SignalSide::ScaleIn,
        Signal::ScaleOut => SignalSide::ScaleOut,
        Signal::OpenShort => SignalSide::OpenShort,
        Signal::CloseShort => SignalSide::CloseShort,
    };
    Some(SignalIntent {
        symbol: context.symbol.clone(),
        side,
        source: source.to_owned(),
        scale_in_stage: None,
        scale_out_fraction: None,
        decision_trace: None,
    })
}

/// From intents for `symbol`, selects one in priority order: close, reduce,
/// open, add. Ties use the first intent; a mismatched symbol is an error.
fn choose_intent(intents: Vec<SignalIntent>, symbol: &str) -> Result<Option<SignalIntent>> {
    if intents.iter().any(|intent| intent.symbol != symbol) {
        return Err(BacktestError::InvalidInput(
            "signal intent symbol must match the study universe",
        ));
    }
    Ok(intents.into_iter().min_by_key(|intent| match intent.side {
        SignalSide::CloseLong | SignalSide::CloseShort => 0,
        SignalSide::ScaleOut => 1,
        SignalSide::OpenLong | SignalSide::OpenShort => 2,
        SignalSide::ScaleIn => 3,
    }))
}

fn risk_exit(strategy: &str, symbol: &str, side: SignalSide) -> SignalIntent {
    SignalIntent {
        symbol: symbol.to_owned(),
        side,
        source: format!("{strategy}:risk"),
        scale_in_stage: None,
        scale_out_fraction: None,
        decision_trace: None,
    }
}

/// Checks a proposed `budget` against the cash-based per-order cap in `rules`
/// and the equity-based total cap in `scaling`, including `current_exposure`.
fn exposure_allows(
    budget: f64,
    current_exposure: f64,
    equity: f64,
    cash: f64,
    rules: LongRules,
    scaling: Option<&ScalingRules>,
) -> bool {
    if budget <= 0.0
        || rules.max_exposure.is_some_and(|cap| budget > cash * cap)
        || scaling
            .and_then(|scaling| scaling.max_position_fraction)
            .is_some_and(|cap| current_exposure + budget > equity * cap)
    {
        return false;
    }
    true
}

fn account_balances(
    portfolios: &PortfolioService<'_>,
    positions: &PositionService<'_>,
    portfolio_id: u64,
    symbol: &str,
) -> Result<(f64, f64, f64)> {
    let amount = positions
        .get(symbol)?
        .map_or(0.0, |position| position.amount);
    Ok((
        portfolios.get(portfolio_id)?.cash(),
        amount.max(0.0),
        (-amount).max(0.0),
    ))
}

fn account_equity(cash: f64, long_units: f64, short_units: f64, price: f64) -> Result<f64> {
    let equity = cash + long_units * price - short_units * price;
    if !equity.is_finite() {
        return Err(BacktestError::InvalidAccountValue);
    }
    Ok(equity)
}

fn ensure_quantity(quantity: f64) -> Result<()> {
    if !quantity.is_finite() || quantity <= 0.0 {
        return Err(BacktestError::InvalidAccountValue);
    }
    Ok(())
}

fn reset_position(
    opened_at: &mut Option<usize>,
    entry_count: &mut usize,
    scale_out_count: &mut usize,
) {
    *opened_at = None;
    *entry_count = 0;
    *scale_out_count = 0;
}

fn to_legacy_signal(side: SignalSide) -> Signal {
    match side {
        SignalSide::OpenLong => Signal::OpenLong,
        SignalSide::CloseLong => Signal::CloseLong,
        SignalSide::ScaleIn => Signal::ScaleIn,
        SignalSide::ScaleOut => Signal::ScaleOut,
        SignalSide::OpenShort => Signal::OpenShort,
        SignalSide::CloseShort => Signal::CloseShort,
    }
}
