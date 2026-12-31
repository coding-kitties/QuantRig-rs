//! Process-wide admission checks shared by sequential and threaded backtests.

use crate::domain::backtesting::BacktestRunConfiguration;
use crate::domain::{BacktestError, Result};
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, Copy, Debug)]
pub struct MemorySample {
    pub rss: u64,
    pub available: u64,
}

/// The Rust workers are threads, so one RSS measurement covers the entire pool.
pub struct BacktestResourceMonitor {
    budget: Option<u64>,
    reserve: u64,
    system: Option<System>,
    last: Option<Instant>,
}

impl BacktestResourceMonitor {
    pub(super) fn complete<T>(
        &mut self,
        settings: &BacktestRunConfiguration,
        outcome: Result<T>,
        completed: usize,
        total: usize,
    ) -> Result<Result<T>> {
        if settings.show_progress && (completed == total || completed % (total / 100).max(1) == 0) {
            eprintln!("Backtests: {completed}/{total}");
        }
        self.require(0)?;
        match outcome {
            Err(e) if matches!(e, BacktestError::Resource(_)) || !settings.continue_on_error => {
                Err(e)
            }
            other => Ok(other),
        }
    }

    /// Bound simultaneous worker slots by both available CPUs and current headroom.
    pub fn worker_capacity(
        &mut self,
        requested: i32,
        remaining: usize,
        per_worker: u64,
    ) -> Result<usize> {
        if remaining == 0 {
            return Ok(0);
        }
        let requested = match requested {
            -1 => std::thread::available_parallelism()
                .map_err(|e| BacktestError::Resource(e.to_string()))?
                .get(),
            0 => 1,
            n => usize::try_from(n)
                .map_err(|_| BacktestError::InvalidInput("invalid worker count"))?,
        };
        let mut slots = requested.min(remaining);
        if self.budget.is_some() || self.reserve != 0 {
            let sample = self.sample()?;
            while slots > 0 && !self.fits(sample, per_worker.saturating_mul(slots as u64)) {
                slots -= 1;
            }
            if slots == 0 {
                return Err(BacktestError::Resource(
                    "insufficient memory for one worker".into(),
                ));
            }
        }
        Ok(slots)
    }

    pub fn new(config: &BacktestRunConfiguration) -> Result<Self> {
        config.validate()?;
        if let Some(limit) = config.hard_memory_limit_mb {
            verify_limit(limit << 20)?;
        }
        Ok(Self {
            budget: config.memory_budget_mb.map(|n| n << 20),
            reserve: config.min_available_memory_mb.unwrap_or(0) << 20,
            system: None,
            last: None,
        })
    }

    pub fn sample(&mut self) -> Result<MemorySample> {
        let pid = sysinfo::get_current_pid().map_err(|e| BacktestError::Resource(e.into()))?;
        let system = self.system.get_or_insert_with(System::new);
        system.refresh_memory();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        let rss = system.process(pid).map(|p| p.memory()).unwrap_or(0);
        let available = system.available_memory();
        if rss == 0 || system.total_memory() == 0 {
            return Err(BacktestError::Resource(
                "cannot measure process or system memory".into(),
            ));
        }
        #[cfg(target_os = "linux")]
        let available = linux::headroom(available)?;
        Ok(MemorySample { rss, available })
    }

    pub fn fits(&self, sample: MemorySample, additional: u64) -> bool {
        self.budget.is_none_or(|limit| {
            sample
                .rss
                .checked_add(additional)
                .is_some_and(|total| total <= limit)
        }) && sample
            .available
            .checked_sub(additional)
            .is_some_and(|free| free >= self.reserve)
    }

    pub fn require(&mut self, additional: u64) -> Result<()> {
        if self.budget.is_none() && self.reserve == 0 {
            return Ok(());
        }
        let sample = self.sample()?;
        if !self.fits(sample, additional) {
            return Err(BacktestError::Resource(format!(
                "memory admission denied: RSS {} bytes, available {} bytes, requested {} bytes",
                sample.rss, sample.available, additional
            )));
        }
        self.last = Some(Instant::now());
        Ok(())
    }

    pub fn check_periodically(&mut self) -> Result<()> {
        if (self.budget.is_some() || self.reserve != 0)
            && self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
        {
            self.require(0)?;
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
fn verify_limit(_: u64) -> Result<()> {
    Err(BacktestError::Resource(
        "hard limits require a verified Linux cgroup v2 cap with swap disabled".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_sampler_and_admission_limits() {
        let mut guard = BacktestResourceMonitor::new(&BacktestRunConfiguration {
            memory_budget_mb: Some(4),
            min_available_memory_mb: Some(2),
            ..Default::default()
        })
        .unwrap();
        assert!(guard.sample().unwrap().rss > 0);
        let sample = MemorySample {
            rss: 3 << 20,
            available: 3 << 20,
        };
        assert!(guard.fits(sample, 1 << 20));
        assert!(!guard.fits(sample, (1 << 20) + 1));
        assert!(!guard.fits(MemorySample { rss: 0, ..sample }, (1 << 20) + 1));
        assert!(!guard.fits(sample, u64::MAX));
        assert_eq!(guard.worker_capacity(-1, 0, 0).unwrap(), 0);
        assert!(matches!(
            guard.worker_capacity(4, 10, 5 << 20),
            Err(BacktestError::Resource(_))
        ));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn never_substitute_polling_for_a_hard_cap() {
        assert!(matches!(
            BacktestResourceMonitor::new(&BacktestRunConfiguration {
                hard_memory_limit_mb: Some(512),
                ..Default::default()
            }),
            Err(BacktestError::Resource(_))
        ));
    }

    #[test]
    fn environment_parses_worker_policy_and_rejects_bad_options() {
        let settings = BacktestRunConfiguration::from_environment(
            "TEST_",
            [
                ("TEST_N_WORKERS", "-1"),
                ("TEST_MAX_TASKS_PER_CHILD", "None"),
                ("TEST_CONTINUE_ON_ERROR", "OFF"),
                ("OTHER_SHOW_PROGRESS", "false"),
            ],
        )
        .unwrap();
        assert_eq!(settings.n_workers, Some(-1));
        assert_eq!(settings.max_tasks_per_child, None);
        assert!(!settings.continue_on_error && settings.show_progress);
        for option in [
            ("N_WORKERS", "-2"),
            ("USE_CHECKPOINTS", "sometimes"),
            ("MAX_TASKS_PER_CHILD", "0"),
            ("MEMORY_BUDGET_MB", "0"),
            ("PERSIST_RUN_REPORTS", "true"),
        ] {
            assert!(BacktestRunConfiguration::from_environment("", [option]).is_err());
        }
    }
}

#[cfg(target_os = "linux")]
use linux::verify_limit;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        fs,
        path::{Component, Path, PathBuf},
    };

    fn error(e: impl std::fmt::Display) -> BacktestError {
        BacktestError::Resource(e.to_string())
    }

    fn group() -> Result<Option<PathBuf>> {
        let membership = fs::read_to_string("/proc/self/cgroup").map_err(error)?;
        let Some(path) = membership
            .lines()
            .find_map(|line| line.strip_prefix("0::/"))
        else {
            return Ok(None);
        };
        if Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(error("cannot verify cgroup membership"));
        }
        Ok(Some(Path::new("/sys/fs/cgroup").join(path)))
    }

    fn number(path: PathBuf) -> Result<u64> {
        fs::read_to_string(path)
            .map_err(error)?
            .trim()
            .parse()
            .map_err(error)
    }

    pub(super) fn verify_limit(limit: u64) -> Result<()> {
        let dir = group()?.ok_or_else(|| error("hard memory limit requires Linux cgroup v2"))?;
        let pid = std::process::id().to_string();
        let members = fs::read_to_string(dir.join("cgroup.procs")).map_err(error)?;
        let cap = number(dir.join("memory.max"))?;
        if !members.lines().any(|id| id == pid)
            || cap == 0
            || cap > limit
            || number(dir.join("memory.swap.max"))? != 0
        {
            return Err(error(
                "current cgroup must enforce the requested cap and disable swap",
            ));
        }
        Ok(())
    }

    pub(super) fn headroom(mut available: u64) -> Result<u64> {
        if let Some(dir) = group()? {
            for ancestor in dir
                .ancestors()
                .take_while(|p| p.starts_with("/sys/fs/cgroup"))
            {
                let path = ancestor.join("memory.max");
                if !path.try_exists().map_err(error)? {
                    continue;
                }
                let value = fs::read_to_string(path).map_err(error)?;
                if value.trim() == "max" {
                    continue;
                }
                let limit: u64 = value.trim().parse().map_err(error)?;
                available =
                    available.min(limit.saturating_sub(number(ancestor.join("memory.current"))?));
            }
        }
        Ok(available)
    }
}
