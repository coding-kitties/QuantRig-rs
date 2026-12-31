use super::account::Account;
use super::rules::*;
use crate::domain::backtesting::{
    BacktestResult, BacktestRunConfiguration, EquityPoint, EventStateBackend, ExecutionInput, Fill,
    RunConfiguration, RunReport, ScheduledDeposit, SignalEvent, SnapshotInterval, TradeRepository,
};
use crate::domain::models::{Bar, OrderSide};
use crate::domain::{BacktestError, Result};
use crate::services::backtesting::{BacktestResourceMonitor, SignalRecord};
use crate::services::trading::FillRecorder;
use crate::strategies::{
    LongRules, ScalingRules, Signal, SignalIntent, SignalSide, StopLoss, Strategy, StrategyContext,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExecutionTiming {
    SignalClose,
    NextBar,
}

pub(crate) fn run_simulation(
    timing: ExecutionTiming,
    config: RunConfiguration<'_>,
    strategy: &dyn Strategy,
    bars: &[Bar],
    create_repository: impl FnOnce() -> Box<dyn TradeRepository>,
    monitor: &mut BacktestResourceMonitor,
    records: Option<&mut Vec<SignalRecord>>,
) -> Result<BacktestResult> {
    let input = ExecutionInput {
        strategy,
        universe: &config.study.universe,
        bars,
        candles: config.candles,
    };
    simulate(
        timing,
        config,
        &[input],
        create_repository,
        monitor,
        records,
    )
}

#[derive(Default)]
struct Leg {
    opened: Option<usize>,
    last: Option<usize>,
    entries: usize,
    reductions: usize,
    entry: f64,
    peak: f64,
}

struct Instrument<'a> {
    input: &'a ExecutionInput<'a>,
    index: usize,
    legs: [Leg; 2],
    rules: [LongRules; 2],
    scaling: Option<ScalingRules>,
    fraction: f64,
    fee: f64,
    slip: f64,
    signals: Option<Vec<Signal>>,
    pending: Vec<SignalIntent>,
}

struct Ledger<'a> {
    config: RunConfiguration<'a>,
    timing: ExecutionTiming,
    account: Account,
    fills: FillRecorder,
    count: usize,
    result: BacktestResult,
}

impl Ledger<'_> {
    fn capture(&mut self, timestamp: i64) -> Result<()> {
        self.account.capture(
            timestamp,
            self.account.equity()?,
            &mut self.result.portfolio_snapshots,
            &mut self.result.position_snapshots,
        )
    }
}

fn is_short(side: SignalSide) -> bool {
    matches!(side, SignalSide::OpenShort | SignalSide::CloseShort)
}

impl<'a> Instrument<'a> {
    fn new(
        input: &'a ExecutionInput<'a>,
        index: usize,
        settings: &BacktestRunConfiguration,
        timing: ExecutionTiming,
    ) -> Result<Self> {
        let strategy = input.strategy;
        strategy.validate_strategy()?;
        if strategy
            .symbol()
            .is_some_and(|s| s != input.universe.symbol)
        {
            return Err(BacktestError::InvalidInput(
                "strategy symbol must match the study universe",
            ));
        }
        let fraction = strategy.position_fraction();
        if strategy
            .fixed_amount()
            .is_some_and(|n| !n.is_finite() || n <= 0.)
        {
            return Err(BacktestError::InvalidInput(
                "fixed allocation must be positive and finite",
            ));
        }
        if !fraction.is_finite() || fraction <= 0. || fraction > 1. {
            return Err(BacktestError::InvalidInput(
                "position fraction must be greater than zero and at most one",
            ));
        }
        let rules = [strategy.long_rules(), strategy.short_rules()];
        let scaling = strategy.scaling_rules();
        validate_rules(rules[0], scaling.as_ref())?;
        validate_rules(rules[1], None)?;
        strategy.start_run();
        let signals =
            if timing == ExecutionTiming::SignalClose && !strategy.uses_contextual_signals() {
                Some(batch_signals(strategy, input.bars)?)
            } else {
                None
            };
        let cost = settings.trading_cost(input.universe);
        Ok(Self {
            input,
            index,
            legs: Default::default(),
            rules,
            scaling,
            fraction,
            fee: cost.fee_percentage / 100.,
            slip: cost.slippage_percentage / 100.,
            signals,
            pending: Vec::new(),
        })
    }

    fn execution_bar(&self, i: usize, timing: ExecutionTiming) -> Bar {
        if let (ExecutionTiming::NextBar, Some(candles)) = (timing, self.input.candles) {
            Bar::from_close(candles[i].timestamp, candles[i].open)
        } else {
            self.input.bars[i]
        }
    }

    fn decide(&mut self, i: usize, ledger: &Ledger<'_>) -> Result<Vec<SignalIntent>> {
        let holding = ledger.account.position(self.index);
        let [long, short] = &self.legs;
        let context = StrategyContext {
            evaluate_entry_signals: true,
            symbol: holding.symbol.clone(),
            bar_index: i,
            long_units: holding.long_amount,
            short_units: holding.short_amount,
            long_opened_at: long.opened,
            short_opened_at: short.opened,
            long_entry_count: long.entries,
            short_entry_count: short.entries,
            scale_out_count: long.reductions,
        };
        let strategy = self.input.strategy;
        let history = &self.input.bars[..=i];
        let mut intents = if strategy.uses_contextual_signals() {
            strategy.generate_intents(history, &context)?
        } else {
            let signal = match &self.signals {
                Some(values) => values[i],
                None => batch_signals(strategy, history)?[i],
            };
            legacy_intent(signal, strategy.name(), &context)
                .into_iter()
                .collect()
        };
        if intents.iter().any(|intent| intent.symbol != context.symbol) {
            return Err(BacktestError::InvalidInput(
                "signal intent symbol must match the study universe",
            ));
        }
        if !ledger.config.settings.protective_orders {
            for short in [false, true] {
                if self.trigger(short, self.input.bars[i], false).is_some() {
                    intents.retain(|intent| is_short(intent.side) != short);
                    intents.push(self.exit(short));
                }
            }
        }
        // Exit before entering on a reversal. For simultaneous entries the long gets first use of cash.
        intents.sort_by_key(|intent| match intent.side {
            SignalSide::CloseLong | SignalSide::CloseShort => 0,
            SignalSide::ScaleOut => 1,
            SignalSide::ScaleIn => 2,
            SignalSide::OpenLong => 3,
            SignalSide::OpenShort => 4,
        });
        let mut seen = [false; 2];
        intents.retain(|intent| {
            !std::mem::replace(&mut seen[usize::from(is_short(intent.side))], true)
        });
        Ok(intents)
    }

    fn exit(&self, short: bool) -> SignalIntent {
        risk_exit(
            self.input.strategy.name(),
            &self.input.universe.symbol,
            if short {
                SignalSide::CloseShort
            } else {
                SignalSide::CloseLong
            },
        )
    }

    fn trigger(&mut self, short: bool, bar: Bar, protective: bool) -> Option<f64> {
        let rules = self.rules[usize::from(short)];
        let leg = &mut self.legs[usize::from(short)];
        leg.opened?;
        let direction = if short { -1. } else { 1. };
        let (low, high) = if protective {
            (bar.low, bar.high)
        } else {
            (bar.close, bar.close)
        };
        // Only the previous peak is known before an intrabar stop. When both
        // thresholds are crossed, assume the adverse one was reached first.
        let stop = rules.stop_loss.map(|stop| match stop {
            StopLoss::Fixed(loss) => leg.entry * (1. - direction * loss),
            StopLoss::Trailing(loss) => leg.peak * (1. - direction * loss),
        });
        leg.peak = if short {
            leg.peak.min(bar.close)
        } else {
            leg.peak.max(bar.close)
        };
        stop.filter(|&price| if short { high >= price } else { low <= price })
            .or_else(|| {
                rules
                    .take_profit
                    .map(|gain| leg.entry * (1. + direction * gain))
                    .filter(|&price| if short { low <= price } else { high >= price })
            })
    }

    fn execute(
        &mut self,
        ledger: &mut Ledger<'_>,
        i: usize,
        bar: Bar,
        intent: SignalIntent,
    ) -> Result<()> {
        let short = is_short(intent.side);
        let leg_index = usize::from(short);
        let side = match intent.side {
            SignalSide::OpenLong | SignalSide::ScaleIn => OrderSide::Buy,
            SignalSide::CloseLong | SignalSide::ScaleOut => OrderSide::Sell,
            SignalSide::OpenShort => OrderSide::Short,
            SignalSide::CloseShort => OrderSide::Cover,
        };
        let price = bar.close
            * if matches!(side, OrderSide::Buy | OrderSide::Cover) {
                1. + self.slip
            } else {
                1. - self.slip
            };
        let settings = ledger.config.settings;
        let holding = ledger.account.position(self.index);
        let units = if short {
            holding.short_amount
        } else {
            holding.long_amount
        };
        let opposite = if short {
            holding.long_amount
        } else {
            holding.short_amount
        };
        let scaling = self.scaling.as_ref();
        let rules = self.rules[leg_index];
        let cooldown = rules
            .entry_cooldown_bars
            .max(scaling.map_or(0, |r| r.cooldown_bars));
        let last = if settings.hedge_mode {
            self.legs[leg_index].last
        } else {
            self.legs.iter().filter_map(|leg| leg.last).max()
        };
        let leg = &mut self.legs[leg_index];
        let mut blocked = |reason: &str| {
            ledger.result.signal_events.push(SignalEvent {
                timestamp: bar.timestamp,
                symbol: holding.symbol.clone(),
                signal: to_legacy_signal(intent.side),
                source: intent.source.clone(),
                reason: reason.into(),
                fill_index: None,
            });
            Ok(())
        };
        let entry_blocked = (side.is_entry() || intent.side == SignalSide::ScaleOut)
            && last.is_some_and(|last| i - last < cooldown);
        let exit_blocked = !side.is_entry()
            && !intent.source.ends_with(":risk")
            && leg
                .opened
                .is_some_and(|opened| i - opened < rules.exit_cooldown_bars);
        if entry_blocked || exit_blocked {
            return blocked("in_cooldown_rule");
        }

        let (quantity, fee) = if side.is_entry() {
            if !settings.hedge_mode && opposite > 0. {
                return blocked("opposite_position");
            }
            let allocation = match intent.side {
                SignalSide::ScaleIn => {
                    let Some(rules) = scaling else {
                        return blocked("scaling_disabled");
                    };
                    if units <= 0.
                        || leg.entries >= rules.max_entries
                        || intent.scale_in_stage != Some(leg.entries - 1)
                    {
                        return blocked("inactive_stage");
                    }
                    rules.scale_in_fraction(leg.entries - 1)
                }
                _ if units > 0. => return blocked("already_in_position"),
                SignalSide::OpenLong => scaling.map_or(1., |r| r.initial_entry_fraction),
                _ => 1.,
            };
            let equity = ledger.account.equity()?;
            let base = if settings.dynamic_position_sizing || rules.size_from_equity {
                equity
            } else {
                ledger.config.study.initial_capital
            };
            let cash = ledger.account.buying_power();
            let requested = self
                .input
                .strategy
                .fixed_amount()
                .unwrap_or(base * self.fraction)
                * allocation;
            if cash <= 0. || (settings.hedge_mode && requested > cash) {
                return blocked("insufficient_capital");
            }
            let budget = requested.min(cash);
            if !exposure_allows(budget, units * bar.close, equity, cash, rules, scaling) {
                return blocked("exposure_limit");
            }
            if ledger.timing == ExecutionTiming::SignalClose {
                let fee = budget * self.fee;
                ((budget - fee) / price, fee)
            } else {
                let quantity = (budget / bar.close).min(cash / (price * (1. + self.fee)));
                (quantity, quantity * price * self.fee)
            }
        } else {
            if units <= 0. {
                return blocked("no_position");
            }
            let fraction = if intent.side == SignalSide::ScaleOut {
                intent.scale_out_fraction.unwrap_or(0.5)
            } else {
                1.
            };
            if !fraction.is_finite() || fraction <= 0. || fraction > 1. {
                return Err(BacktestError::InvalidInput(
                    "scale-out fraction must be in (0, 1]",
                ));
            }
            (units * fraction, units * fraction * price * self.fee)
        };
        ensure_quantity(quantity)?;
        let name = self.input.strategy.name();
        ledger.account.fill(
            self.index,
            side,
            quantity,
            Bar::from_close(bar.timestamp, price),
            name,
            fee,
        )?;
        if side.is_entry() {
            if leg.entries == 0 {
                leg.opened = Some(i);
                leg.entry = price;
                leg.peak = price;
            }
            leg.entries += 1;
        } else if quantity == units {
            *leg = Leg::default();
        } else {
            leg.reductions += 1;
        }
        leg.last = Some(i);
        if settings.snapshot_interval == SnapshotInterval::EveryTransaction {
            ledger.capture(bar.timestamp)?;
        }
        let mut event = SignalEvent {
            timestamp: bar.timestamp,
            symbol: self.input.universe.symbol.clone(),
            signal: to_legacy_signal(intent.side),
            source: intent.source.clone(),
            reason: "executed".into(),
            fill_index: Some(ledger.count),
        };
        if intent.source.ends_with(":risk") {
            event.reason = "risk".into();
        }
        ledger.fills.record_fill(Fill {
            position_id: ledger.account.position(self.index).id,
            symbol: event.symbol.clone(),
            strategy_id: name.into(),
            fee,
            slippage: (price - bar.close).abs() * quantity,
            timestamp: bar.timestamp,
            signal: event.signal,
            price,
            quantity,
            source: intent.source,
            decision_trace: intent.decision_trace,
        })?;
        ledger.result.signal_events.push(event);
        ledger.count += 1;
        Ok(())
    }
}

struct Funding {
    next: Option<i64>,
    interval: Option<i64>,
    amount: f64,
}

impl Funding {
    fn new(deposit: ScheduledDeposit, start: i64) -> Self {
        match deposit {
            ScheduledDeposit::Once { timestamp, amount } => Self {
                next: (timestamp >= start).then_some(timestamp),
                interval: None,
                amount,
            },
            ScheduledDeposit::Recurring {
                interval_seconds,
                amount,
            } => Self {
                next: start.checked_add(interval_seconds),
                interval: Some(interval_seconds),
                amount,
            },
        }
    }
}

impl Ledger<'_> {
    fn credit(&mut self, funding: &mut [Funding], through: i64) -> Result<()> {
        while let Some((timestamp, index)) = funding
            .iter()
            .enumerate()
            .filter_map(|(index, f)| Some((f.next?, index)))
            .min()
        {
            if timestamp > through {
                break;
            }
            let item = &mut funding[index];
            self.account.deposit(item.amount)?;
            self.result.deposits.push((timestamp, item.amount));
            item.next = item
                .interval
                .and_then(|seconds| timestamp.checked_add(seconds));
        }
        Ok(())
    }
}

pub(crate) fn simulate(
    timing: ExecutionTiming,
    config: RunConfiguration<'_>,
    inputs: &[ExecutionInput<'_>],
    create_repository: impl FnOnce() -> Box<dyn TradeRepository>,
    monitor: &mut BacktestResourceMonitor,
    mut records: Option<&mut Vec<SignalRecord>>,
) -> Result<BacktestResult> {
    let settings = config.settings;
    let study = config.study;
    let range = study.window.train_range;
    let primary = inputs.first().ok_or(BacktestError::NoData)?;
    let bars = primary.bars;
    if bars.windows(2).any(|w| w[0].timestamp >= w[1].timestamp)
        || bars.last().is_some_and(|bar| bar.timestamp > range.end())
    {
        return Err(BacktestError::InvalidInput(
            "bars must be strictly ordered and end within the range",
        ));
    }
    let first = bars.partition_point(|bar| bar.timestamp < range.start());
    if first == bars.len() {
        return Err(BacktestError::NoData);
    }
    if !study.initial_capital.is_finite() || study.initial_capital <= 0. {
        return Err(BacktestError::InvalidInput(
            "initial capital must be finite and positive",
        ));
    }
    let state = if timing == ExecutionTiming::NextBar {
        settings.event_state_backend
    } else {
        EventStateBackend::Rust
    };
    if settings.hedge_mode && state != EventStateBackend::Rust {
        return Err(BacktestError::InvalidInput(
            "hedging requires native accounting",
        ));
    }
    let mut account = Account::new(study, state)?;
    let mut instruments = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        if input.bars.len() != bars.len()
            || input
                .bars
                .iter()
                .zip(bars)
                .any(|(a, b)| a.timestamp != b.timestamp)
            || input.universe.market != study.universe.market
            || input.universe.trading_symbol != study.universe.trading_symbol
        {
            return Err(BacktestError::InvalidInput(
                "combined strategies require one market, quote and aligned clock",
            ));
        }
        if input.bars.iter().any(|b| {
            !b.high.is_finite()
                || !b.low.is_finite()
                || !b.close.is_finite()
                || b.low <= 0.
                || b.low > b.close
                || b.close > b.high
        }) {
            return Err(BacktestError::InvalidInput(
                "prices must be finite and satisfy 0 < low <= close <= high",
            ));
        }
        if let Some(candles) = input.candles {
            if candles.len() < bars.len()
                || candles.iter().zip(bars).enumerate().any(|(i, (c, b))| {
                    !c.open.is_finite()
                        || c.open <= 0.
                        || c.timestamp >= b.timestamp
                        || (i > 0 && c.timestamp < bars[i - 1].timestamp)
                        || primary
                            .candles
                            .is_none_or(|p| p[i].timestamp != c.timestamp)
                })
            {
                return Err(BacktestError::InvalidInput(
                    "invalid or unaligned execution candles",
                ));
            }
        } else if primary.candles.is_some() {
            return Err(BacktestError::InvalidInput(
                "cannot mix close-only and indexed clocks",
            ));
        }
        account.add_symbol(&input.universe.symbol)?;
        instruments.push(Instrument::new(input, index, settings, timing)?);
    }
    let mut funding: Vec<_> = settings
        .deposit_schedule
        .iter()
        .map(|d| Funding::new(*d, range.start()))
        .collect();
    let mut ledger = Ledger {
        config,
        timing,
        account,
        count: 0,
        fills: FillRecorder::new(create_repository()),
        result: BacktestResult {
            trading_symbol: study.universe.trading_symbol.clone(),
            event_driven: timing == ExecutionTiming::NextBar,
            metadata: if inputs.len() == 1 {
                primary.strategy.strategy_metadata()
            } else {
                inputs
                    .iter()
                    .map(|input| {
                        (
                            input.strategy.name().into(),
                            serde_json::Value::Object(input.strategy.strategy_metadata()),
                        )
                    })
                    .collect()
            },
            deposits: Vec::new(),
            signal_events: Vec::new(),
            run_reports: Vec::new(),
            run_id: None,
            study_name: study.name.clone(),
            strategy_name: inputs
                .iter()
                .map(|x| x.strategy.name())
                .collect::<Vec<_>>()
                .join("+"),
            fills: Vec::new(),
            portfolio_snapshots: Vec::new(),
            position_snapshots: Vec::new(),
            equity: Vec::with_capacity(bars.len() - first),
            final_equity: study.initial_capital,
            decision_traces: Vec::new(),
        },
    };
    for i in first..bars.len() {
        monitor.check_periodically()?;
        let timestamp = bars[i].timestamp;
        let before = ledger.count;
        ledger.credit(
            &mut funding,
            instruments[0].execution_bar(i, timing).timestamp,
        )?;
        for instrument in &instruments {
            ledger
                .account
                .mark(instrument.index, instrument.execution_bar(i, timing).close);
        }
        // No strategy can see the current close while next-open fills are settling.
        if timing == ExecutionTiming::NextBar {
            for instrument in &mut instruments {
                let bar = instrument.execution_bar(i, timing);
                for intent in std::mem::take(&mut instrument.pending) {
                    instrument.execute(&mut ledger, i, bar, intent)?;
                }
            }
            ledger.credit(&mut funding, timestamp)?;
            for instrument in &instruments {
                ledger
                    .account
                    .mark(instrument.index, instrument.input.bars[i].close);
            }
        }
        for instrument in &mut instruments {
            let bar = instrument.input.bars[i];
            let mut decision = Signal::Hold;
            let mut protected = [false; 2];
            if settings.protective_orders {
                for short in [false, true] {
                    if timing == ExecutionTiming::NextBar
                        && instrument.input.candles.is_none()
                        && instrument.legs[usize::from(short)].opened == Some(i)
                    {
                        continue;
                    }
                    if let Some(price) = instrument.trigger(short, bar, true) {
                        protected[usize::from(short)] = true;
                        let intent = instrument.exit(short);
                        decision = to_legacy_signal(intent.side);
                        if let Some(records) = &mut records {
                            records.push(SignalRecord {
                                timestamp,
                                signal: decision,
                            });
                        }
                        instrument.execute(
                            &mut ledger,
                            i,
                            Bar::from_close(timestamp, price),
                            intent,
                        )?;
                    }
                }
            }
            let mut intents = instrument.decide(i, &ledger)?;
            if decision != Signal::Hold {
                intents.retain(|intent| {
                    settings.hedge_mode && !protected[usize::from(is_short(intent.side))]
                });
            }
            if let Some(intent) = intents.first() {
                decision = to_legacy_signal(intent.side);
            }
            if let Some(records) = &mut records {
                if decision == Signal::Hold {
                    records.push(SignalRecord {
                        timestamp,
                        signal: decision,
                    });
                } else {
                    records.extend(intents.iter().map(|intent| SignalRecord {
                        timestamp,
                        signal: to_legacy_signal(intent.side),
                    }));
                }
            }
            if timing == ExecutionTiming::SignalClose {
                for intent in intents {
                    instrument.execute(&mut ledger, i, bar, intent)?;
                }
            } else {
                instrument.pending = intents;
            }
            if settings.capture_run_reports {
                ledger.result.run_reports.push(RunReport {
                    timestamp,
                    cash: ledger.account.cash(),
                    position: ledger.account.position(instrument.index).amount,
                    equity: ledger.account.equity()?,
                    decision,
                    fill_index: (ledger.count > before).then_some(before),
                });
            }
        }
        let value = ledger.account.equity()?;
        ledger.result.final_equity = value;
        ledger.result.equity.push(EquityPoint { timestamp, value });
        let capture = match settings.snapshot_interval {
            SnapshotInterval::Daily => bars
                .get(i + 1)
                .is_none_or(|next| next.timestamp.div_euclid(86400) != timestamp.div_euclid(86400)),
            SnapshotInterval::EveryTransaction => false,
            SnapshotInterval::StrategyIteration => true,
        };
        if capture {
            ledger.capture(timestamp)?;
        }
    }
    for input in inputs {
        ledger
            .result
            .decision_traces
            .extend(input.strategy.decision_traces());
    }
    ledger.result.fills = ledger.fills.into_fills()?;
    Ok(ledger.result)
}
