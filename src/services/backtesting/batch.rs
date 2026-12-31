use super::{BacktestResourceMonitor, strategy_data::WithData};
use crate::domain::backtesting::{
    BacktestEngine, BacktestResult, DataProvider, EquityPoint, ExecutionInput, RunConfiguration,
    RunReport,
};
use crate::domain::{BacktestError, Result, models::DataSource};
use crate::services::market_data::{
    DataProviderIndex, PreparedData, PreparedMarketData, PreparedMarketDataContext,
};
use crate::strategies::{ConfluenceScoringEngine, Strategy};
use std::{
    sync::{Arc, mpsc},
    thread,
};

type Outcome = Result<BacktestResult>;

pub(crate) fn run_windows(
    strategies: &[&dyn Strategy],
    studies: &[crate::domain::backtesting::Study],
    window_filter: impl Fn(&BacktestResult) -> bool,
    final_filter: impl Fn(&[BacktestResult]) -> bool,
    run: impl Fn(&[&dyn Strategy], &crate::domain::backtesting::Study) -> Result<Vec<BacktestResult>>,
) -> Result<Vec<Vec<BacktestResult>>> {
    if strategies.is_empty() || studies.is_empty() {
        return Err(BacktestError::InvalidInput(
            "expected strategies and study windows",
        ));
    }
    let mut active: Vec<_> = strategies.iter().map(|&s| (s, Vec::new())).collect();
    for study in studies {
        if active.is_empty() {
            break;
        }
        let current: Vec<_> = active.iter().map(|(strategy, _)| *strategy).collect();
        let results = run(&current, study)?;
        active = active
            .into_iter()
            .zip(results)
            .filter_map(|((strategy, mut history), result)| {
                if !window_filter(&result) {
                    return None;
                }
                history.push(result);
                Some((strategy, history))
            })
            .collect();
    }
    Ok(active
        .into_iter()
        .map(|(_, runs)| runs)
        .filter(|runs| final_filter(runs))
        .collect())
}
type Engine = dyn BacktestEngine + Send + Sync;

/// Providers stay on the coordinator. Workers receive immutable, shared histories
/// and own their scoring state, fill buffer and accounting independently.
pub(crate) struct BatchExecutor<'a> {
    config: RunConfiguration<'a>,
    engine: &'a Engine,
    providers: &'a DataProviderIndex<'a>,
    source: Option<&'a DataSource>,
    cache: PreparedMarketDataContext<'a>,
    default: Option<Arc<PreparedMarketData>>,
}

struct Task {
    inputs: PreparedData,
    scoring: Option<ConfluenceScoringEngine>,
    execution: Option<String>,
    default: Option<Arc<PreparedMarketData>>,
}

impl Task {
    fn run(
        mut self,
        strategy: &dyn Strategy,
        config: RunConfiguration<'_>,
        engine: &Engine,
    ) -> Outcome {
        let data = match self.execution {
            Some(id) => self.inputs.execution_data(&id)?,
            None => self.default.as_deref().ok_or(BacktestError::NoData)?,
        };
        let strategy: &dyn Strategy = match &mut self.scoring {
            Some(scoring) => {
                scoring.prepare(data.history(), Some(&self.inputs))?;
                scoring
            }
            None => strategy,
        };
        engine.run_configured(
            RunConfiguration {
                candles: data.execution_candles(),
                ..config
            },
            &WithData {
                strategy,
                data: &self.inputs,
            },
            data.bars(&config.study.universe, config.study.window.train_range)?,
        )
    }
}

impl<'a> BatchExecutor<'a> {
    pub(crate) fn combined(
        mut self,
        strategies: &[&dyn crate::strategies::ConfluenceScoringStrategy],
    ) -> Outcome {
        let mut monitor = BacktestResourceMonitor::new(self.config.settings)?;
        if strategies.len() < 2
            || self.config.settings.n_workers.unwrap_or(0) != 0
            || self.config.settings.skip_data_sources_initialization
        {
            return Err(BacktestError::InvalidInput(
                "combined execution needs at least two strategies and serial data preparation",
            ));
        }
        let mut prepared = Vec::with_capacity(strategies.len());
        for definition in strategies {
            monitor.require(0)?;
            let mut scoring = ConfluenceScoringEngine::compile(*definition, None)?;
            let selected = scoring.execution_source();
            let (data, _) = self.cache.prepare_strategy(
                &scoring.data_sources(),
                self.config.study.window.fetch_range()?,
                &selected.universe,
                Some(selected),
            )?;
            scoring.prepare(
                data.execution_data(&selected.identifier)?.history(),
                Some(&data),
            )?;
            prepared.push((scoring, data));
        }
        let bound: Vec<_> = prepared
            .iter()
            .map(|(strategy, data)| WithData { strategy, data })
            .collect();
        let inputs = prepared
            .iter()
            .zip(&bound)
            .map(|((scoring, data), strategy)| {
                let source = scoring.execution_source();
                let execution = data.execution_data(&source.identifier)?;
                Ok(ExecutionInput {
                    strategy,
                    universe: &source.universe,
                    bars: execution.history(),
                    candles: execution.execution_candles(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.engine.run_combined(self.config, &inputs)
    }

    pub(crate) fn new(
        config: RunConfiguration<'a>,
        providers: &'a DataProviderIndex<'a>,
        source: Option<&'a DataSource>,
        engine: &'a Engine,
    ) -> Result<Self> {
        config.settings.validate()?;
        let budget = config.settings.memory_budget_mb.map_or(usize::MAX, |n| {
            usize::try_from(n << 20).unwrap_or(usize::MAX) / 2
        });
        let mut cache = PreparedMarketDataContext::new(providers, budget)?;
        cache.fill_missing_data = config.settings.fill_missing_data;
        Ok(Self {
            config,
            engine,
            providers,
            source,
            cache,
            default: None,
        })
    }

    fn prepare(
        &mut self,
        strategy: &dyn Strategy,
        monitor: &mut BacktestResourceMonitor,
    ) -> Result<Task> {
        monitor.require(0)?;
        if self.config.settings.skip_data_sources_initialization {
            return Err(BacktestError::InvalidInput(
                "use Backtester with prepared data to skip provider initialization",
            ));
        }
        let study = self.config.study;
        let range = study.window.fetch_range()?;
        let scoring = strategy
            .confluence_definition()
            .map(|d| ConfluenceScoringEngine::compile(d, Some(&study.universe)))
            .transpose()?;
        let (sources, selected) = if let Some(engine) = &scoring {
            let selected = engine.execution_source();
            if self.source.is_some_and(|s| s != selected) {
                return Err(BacktestError::InvalidInput(
                    "execution source conflicts with strategy schedule",
                ));
            }
            (engine.data_sources(), Some(selected))
        } else {
            let mut sources = strategy.data_sources();
            sources.extend(self.source.cloned());
            (sources, self.source)
        };
        let (inputs, execution) =
            self.cache
                .prepare_strategy(&sources, range, &study.universe, selected)?;
        if execution.is_none() && self.default.is_none() {
            self.default = Some(Arc::new(self.providers.prepare(
                "default",
                &study.universe,
                range,
            )?));
        }
        let rows = match &execution {
            Some(id) => inputs.execution_data(id)?.history().len(),
            None => self
                .default
                .as_ref()
                .ok_or(BacktestError::NoData)?
                .history()
                .len(),
        };
        let mut bytes = size_of::<EquityPoint>();
        if self.config.settings.capture_run_reports {
            bytes += size_of::<RunReport>();
        }
        monitor.require(rows.saturating_mul(bytes) as u64)?;
        Ok(Task {
            inputs,
            scoring,
            execution,
            default: self.default.clone(),
        })
    }

    pub(crate) fn sequential(self, strategies: &[&dyn Strategy]) -> Result<Vec<Outcome>> {
        BacktestResourceMonitor::new(self.config.settings)?.run_serial(self, strategies)
    }

    pub(crate) fn parallel(self, strategies: &[&(dyn Strategy + Sync)]) -> Result<Vec<Outcome>> {
        BacktestResourceMonitor::new(self.config.settings)?.run_workers(self, strategies)
    }
}

impl BacktestResourceMonitor {
    fn run_serial(
        &mut self,
        mut batch: BatchExecutor<'_>,
        strategies: &[&dyn Strategy],
    ) -> Result<Vec<Outcome>> {
        if strategies.is_empty() {
            return Err(BacktestError::InvalidInput(
                "at least one strategy is required",
            ));
        }
        if batch.config.settings.n_workers.unwrap_or(0) != 0 {
            return Err(BacktestError::InvalidInput(
                "worker settings require run_backtests_parallel",
            ));
        }
        strategies
            .iter()
            .enumerate()
            .map(|(i, strategy)| {
                let result = batch
                    .prepare(*strategy, self)
                    .and_then(|task| task.run(*strategy, batch.config, batch.engine));
                self.complete(batch.config.settings, result, i + 1, strategies.len())
            })
            .collect()
    }

    fn run_workers(
        &mut self,
        mut batch: BatchExecutor<'_>,
        strategies: &[&(dyn Strategy + Sync)],
    ) -> Result<Vec<Outcome>> {
        let config = batch.config;
        let engine = batch.engine;
        let workers = config.settings.n_workers.unwrap_or(0);
        if workers == 0 {
            let local: Vec<&dyn Strategy> =
                strategies.iter().map(|s| *s as &dyn Strategy).collect();
            return self.run_serial(batch, &local);
        }
        let total = strategies.len();
        if total == 0 {
            return Err(BacktestError::InvalidInput(
                "at least one strategy is required",
            ));
        }
        let mut results = Vec::with_capacity(total);
        while results.len() < total {
            // Reserve a thread stack per worker; input buffers are shared, not cloned.
            let slots = self.worker_capacity(workers, total - results.len(), 2 << 20)?;
            thread::scope(|scope| -> Result<()> {
                let mut pool = Vec::with_capacity(slots);
                for _ in 0..slots {
                    let (send, jobs) = mpsc::sync_channel::<(usize, Task)>(0);
                    let (done, receive) = mpsc::sync_channel(1);
                    thread::Builder::new()
                        .stack_size(2 << 20)
                        .spawn_scoped(scope, move || {
                            while let Ok((index, task)) = jobs.recv() {
                                if done
                                    .send(task.run(strategies[index], config, engine))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        })
                        .map_err(|e| BacktestError::Resource(e.to_string()))?;
                    pool.push((send, receive));
                }
                for round in 0..config.settings.max_tasks_per_child.unwrap_or(usize::MAX) {
                    let start = results.len();
                    if start == total {
                        break;
                    }
                    if round != 0
                        && slots > 1
                        && self.worker_capacity(workers, total - start, 2 << 20)?
                            < slots.min(total - start)
                    {
                        break;
                    }
                    let count = slots.min(total - start);
                    let mut ready = Vec::with_capacity(count);
                    for (offset, (send, _)) in pool.iter().take(count).enumerate() {
                        let index = start + offset;
                        match batch.prepare(strategies[index], self) {
                            Ok(task) => {
                                send.send((index, task)).map_err(|_| {
                                    BacktestError::Resource("worker stopped".into())
                                })?;
                                ready.push(None);
                            }
                            Err(e)
                                if config.settings.continue_on_error
                                    && !matches!(e, BacktestError::Resource(_)) =>
                            {
                                ready.push(Some(Err(e)))
                            }
                            Err(e) => return Err(e),
                        }
                    }
                    for (outcome, (_, receive)) in ready.into_iter().zip(&pool) {
                        let outcome = match outcome {
                            Some(result) => result,
                            None => receive
                                .recv()
                                .map_err(|e| BacktestError::Resource(e.to_string()))?,
                        };
                        results.push(self.complete(
                            config.settings,
                            outcome,
                            results.len() + 1,
                            total,
                        )?);
                    }
                }
                Ok(())
            })?;
        }
        Ok(results)
    }
}
