use super::{SnapshotInterval, Study, Universe};
use crate::domain::market_data::OhlcvBar;
use crate::domain::{BacktestError, Result};
use std::path::PathBuf;

/// Both modes execute natively; Auto selects the available Rust implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Rust,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventStateBackend {
    Rust,
    Memory,
    Sql,
}

/// Costs in percentage points. A symbol match takes precedence over a market default.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TradingCost {
    pub symbol: Option<String>,
    pub market: Option<String>,
    pub fee_percentage: f64,
    pub slippage_percentage: f64,
}

/// Recurrences start one interval after the study's trading start, not its warm-up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScheduledDeposit {
    Once { timestamp: i64, amount: f64 },
    Recurring { interval_seconds: i64, amount: f64 },
}

/// Operational settings shared across studies. Memory units are MiB.
#[derive(Clone, Debug, PartialEq)]
pub struct BacktestRunConfiguration {
    /// Allow independent long and short positions on the same instrument.
    pub hedge_mode: bool,
    /// Execute protective orders at their threshold on a crossing, rather than queue a market exit.
    pub protective_orders: bool,
    /// Additional capital credited before decisions, never during warm-up.
    pub deposit_schedule: Vec<ScheduledDeposit>,
    /// Per-instrument execution fees and adverse slippage.
    pub trading_costs: Vec<TradingCost>,
    /// Finish independent tasks after strategy errors. Resource errors always stop admission.
    pub continue_on_error: bool,
    /// Resume matching completed runs and publish checkpoints after successful writes.
    pub use_checkpoints: bool,
    /// Root for compressed checkpoints and persisted event reports.
    pub backtest_storage_directory: Option<PathBuf>,
    /// Print batch completion counts to stderr.
    pub show_progress: bool,
    /// None or zero runs sequentially; -1 uses available parallelism.
    pub n_workers: Option<i32>,
    /// Soft ceiling for process RSS across all workers, in MiB.
    pub memory_budget_mb: Option<u64>,
    /// Minimum available system memory to leave free, in MiB.
    pub min_available_memory_mb: Option<u64>,
    /// Capture daily, after each settlement, or at every strategy iteration.
    pub snapshot_interval: SnapshotInterval,
    /// Require caller-prepared data instead of initializing registered providers.
    pub skip_data_sources_initialization: bool,
    /// Size new entries from current equity instead of initial capital.
    pub dynamic_position_sizing: bool,
    /// Forward-fill interior gaps on permissive indexed OHLCV sources.
    pub fill_missing_data: bool,
    /// Tasks per worker before recycling. None keeps the worker for the batch.
    pub max_tasks_per_child: Option<usize>,
    /// Requires a canonical CCXT cache and is rejected by native providers.
    pub save_filled_data_points: bool,
    /// Optional output directory for decisions, including holds.
    pub signal_storage_directory: Option<PathBuf>,
    /// Native execution policy selection.
    pub execution_backend: Backend,
    /// Requires an existing Linux cgroup v2 limit; never emulated with polling.
    pub hard_memory_limit_mb: Option<u64>,
    /// Implementation for settling pending event intents.
    pub event_fill_backend: Backend,
    /// Implementation for scheduling strategy decisions on closed bars.
    pub event_schedule_backend: Backend,
    /// Run-local accounting implementation, independent of standalone trading storage.
    pub event_state_backend: EventStateBackend,
    /// Retain sequential event decisions and balances; bypass checkpoint reuse.
    pub capture_run_reports: bool,
    /// Write captured reports to the backtest storage directory.
    pub persist_run_reports: bool,
}

static DEFAULTS: BacktestRunConfiguration = BacktestRunConfiguration {
    hedge_mode: false,
    protective_orders: false,
    deposit_schedule: Vec::new(),
    trading_costs: Vec::new(),
    continue_on_error: true,
    use_checkpoints: true,
    backtest_storage_directory: None,
    show_progress: true,
    n_workers: None,
    memory_budget_mb: None,
    min_available_memory_mb: None,
    snapshot_interval: SnapshotInterval::Daily,
    skip_data_sources_initialization: false,
    dynamic_position_sizing: false,
    fill_missing_data: true,
    max_tasks_per_child: Some(16),
    save_filled_data_points: false,
    signal_storage_directory: None,
    execution_backend: Backend::Rust,
    hard_memory_limit_mb: None,
    event_fill_backend: Backend::Rust,
    event_schedule_backend: Backend::Rust,
    event_state_backend: EventStateBackend::Rust,
    capture_run_reports: false,
    persist_run_reports: false,
};

impl Default for BacktestRunConfiguration {
    fn default() -> Self {
        DEFAULTS.clone()
    }
}

impl BacktestRunConfiguration {
    pub fn trading_cost(&self, universe: &Universe) -> TradingCost {
        self.trading_costs
            .iter()
            .filter(|cost| {
                cost.symbol
                    .as_ref()
                    .is_none_or(|s| s.eq_ignore_ascii_case(&universe.symbol))
                    && cost
                        .market
                        .as_ref()
                        .is_none_or(|m| m.eq_ignore_ascii_case(&universe.market))
            })
            .max_by_key(|cost| (cost.symbol.is_some(), cost.market.is_some()))
            .cloned()
            .unwrap_or_default()
    }

    pub fn validate(&self) -> Result<()> {
        for cost in &self.trading_costs {
            if ![cost.fee_percentage, cost.slippage_percentage]
                .into_iter()
                .all(|n| (0.0..100.0).contains(&n))
            {
                return Err(BacktestError::InvalidInput(
                    "cost percentages must be in [0, 100)",
                ));
            }
        }
        for deposit in &self.deposit_schedule {
            let amount = match *deposit {
                ScheduledDeposit::Once { amount, .. } => amount,
                ScheduledDeposit::Recurring {
                    interval_seconds,
                    amount,
                } if interval_seconds > 0 => amount,
                _ => {
                    return Err(BacktestError::InvalidInput(
                        "deposit interval must be positive",
                    ));
                }
            };
            if !amount.is_finite() || amount <= 0.0 {
                return Err(BacktestError::InvalidInput(
                    "deposit amount must be finite and positive",
                ));
            }
        }
        if self.n_workers.is_some_and(|n| n < -1) || self.max_tasks_per_child == Some(0) {
            return Err(BacktestError::InvalidInput(
                "invalid worker count or task limit",
            ));
        }
        for mb in [
            self.memory_budget_mb,
            self.min_available_memory_mb,
            self.hard_memory_limit_mb,
        ]
        .into_iter()
        .flatten()
        {
            if mb == 0 || mb > u64::MAX >> 20 {
                return Err(BacktestError::InvalidInput(
                    "memory limits must be positive and fit in bytes",
                ));
            }
        }
        if self.capture_run_reports && self.n_workers.unwrap_or(0) != 0 {
            return Err(BacktestError::InvalidInput(
                "report capture requires sequential execution",
            ));
        }
        if self.persist_run_reports
            && (!self.capture_run_reports || self.backtest_storage_directory.is_none())
        {
            return Err(BacktestError::InvalidInput(
                "report persistence requires capture and a storage directory",
            ));
        }
        if self.save_filled_data_points {
            return Err(BacktestError::InvalidInput(
                "saving synthetic rows requires a CCXT canonical cache",
            ));
        }
        Ok(())
    }

    pub fn from_env() -> Result<Self> {
        Self::from_environment(
            "IAF_BACKTEST_",
            std::env::vars_os().filter_map(|(key, value)| {
                Some((
                    key.into_string().ok()?,
                    value.to_string_lossy().into_owned(),
                ))
            }),
        )
    }

    /// Parse a supplied environment without mutating process-wide variables.
    pub fn from_environment(
        prefix: &str,
        vars: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>,
    ) -> Result<Self> {
        let mut c = Self::default();
        for (key, value) in vars {
            let Some(name) = key.as_ref().strip_prefix(prefix) else {
                continue;
            };
            let raw = value.as_ref().trim();
            let normalized = raw.to_ascii_lowercase();
            let v = normalized.as_str();
            let invalid = || BacktestError::Configuration(format!("invalid {prefix}{name} value"));
            let boolean = || match v {
                "true" | "1" | "yes" | "on" => Ok(true),
                "false" | "0" | "no" | "off" => Ok(false),
                _ => Err(invalid()),
            };
            let number = || {
                if v == "none" {
                    Ok(None)
                } else {
                    v.parse::<u64>().map(Some).map_err(|_| invalid())
                }
            };
            let backend = || match v {
                "rust" => Ok(Backend::Rust),
                "auto" => Ok(Backend::Auto),
                "python" => Err(BacktestError::Configuration(format!(
                    "{prefix}{name}: Python execution is not available"
                ))),
                _ => Err(invalid()),
            };
            match name {
                "HEDGE_MODE" => c.hedge_mode = boolean()?,
                "PROTECTIVE_ORDERS" => c.protective_orders = boolean()?,
                "CONTINUE_ON_ERROR" => c.continue_on_error = boolean()?,
                "USE_CHECKPOINTS" => c.use_checkpoints = boolean()?,
                "STORAGE_DIRECTORY" => {
                    c.backtest_storage_directory = (!raw.is_empty()).then(|| raw.into())
                }
                "SIGNAL_STORAGE_DIRECTORY" => {
                    c.signal_storage_directory = (!raw.is_empty()).then(|| raw.into())
                }
                "SHOW_PROGRESS" => c.show_progress = boolean()?,
                "N_WORKERS" => {
                    c.n_workers = if v == "none" {
                        None
                    } else {
                        Some(v.parse().map_err(|_| invalid())?)
                    }
                }
                "MEMORY_BUDGET_MB" => c.memory_budget_mb = number()?,
                "MIN_AVAILABLE_MEMORY_MB" => c.min_available_memory_mb = number()?,
                "HARD_MEMORY_LIMIT_MB" => c.hard_memory_limit_mb = number()?,
                "MAX_TASKS_PER_CHILD" => {
                    c.max_tasks_per_child = number()?
                        .map(usize::try_from)
                        .transpose()
                        .map_err(|_| invalid())?
                }
                "SNAPSHOT_INTERVAL" => {
                    c.snapshot_interval = match v {
                        "daily" => SnapshotInterval::Daily,
                        "strategy_iteration" => SnapshotInterval::StrategyIteration,
                        "every_transaction" => SnapshotInterval::EveryTransaction,
                        _ => return Err(invalid()),
                    }
                }
                "SKIP_DATA_SOURCES_INITIALIZATION" => {
                    c.skip_data_sources_initialization = boolean()?
                }
                "DYNAMIC_POSITION_SIZING" => c.dynamic_position_sizing = boolean()?,
                "FILL_MISSING_DATA" => c.fill_missing_data = boolean()?,
                "SAVE_FILLED_DATA_POINTS" => c.save_filled_data_points = boolean()?,
                "EXECUTION_BACKEND" => c.execution_backend = backend()?,
                "EVENT_FILL_BACKEND" => c.event_fill_backend = backend()?,
                "EVENT_SCHEDULE_BACKEND" => c.event_schedule_backend = backend()?,
                "EVENT_STATE_BACKEND" => {
                    c.event_state_backend = match v {
                        "rust" => EventStateBackend::Rust,
                        "memory" => EventStateBackend::Memory,
                        "sql" => EventStateBackend::Sql,
                        _ => return Err(invalid()),
                    }
                }
                "CAPTURE_RUN_REPORTS" => c.capture_run_reports = boolean()?,
                "PERSIST_RUN_REPORTS" => c.persist_run_reports = boolean()?,
                _ => {}
            }
        }
        c.validate()?;
        Ok(c)
    }

    pub fn for_study<'a>(&'a self, study: &'a Study) -> RunConfiguration<'a> {
        RunConfiguration {
            study,
            settings: self,
            candles: None,
        }
    }
}

/// Borrow the study and settings once, including across scoped worker threads.
#[derive(Clone, Copy, Debug)]
pub struct RunConfiguration<'a> {
    pub study: &'a Study,
    pub settings: &'a BacktestRunConfiguration,
    pub(crate) candles: Option<&'a [OhlcvBar]>,
}

impl<'a> From<&'a Study> for RunConfiguration<'a> {
    fn from(study: &'a Study) -> Self {
        DEFAULTS.for_study(study)
    }
}
