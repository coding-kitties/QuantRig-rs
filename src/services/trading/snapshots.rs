use crate::domain::Result;
use crate::domain::models::{OrderStatus, Portfolio, PortfolioSnapshot, PositionSnapshot};
use crate::domain::repositories::{
    OrderQuery, PortfolioSnapshotQuery, PositionSnapshotQuery, RepositoryProvider,
};

use super::PositionService;

/// Account history in capture order. Timestamps need not be unique.
pub struct PortfolioSnapshotService<'a> {
    repositories: &'a dyn RepositoryProvider,
    portfolio_id: u64,
}

impl<'a> PortfolioSnapshotService<'a> {
    pub(crate) fn new(repositories: &'a dyn RepositoryProvider, portfolio_id: u64) -> Self {
        Self {
            repositories,
            portfolio_id,
        }
    }

    pub fn all(&self) -> Result<Vec<PortfolioSnapshot>> {
        self.get_all(PortfolioSnapshotQuery::default())
    }

    pub fn get_all(&self, mut query: PortfolioSnapshotQuery) -> Result<Vec<PortfolioSnapshot>> {
        query.portfolio_id = Some(self.portfolio_id);
        self.repositories.portfolio_snapshots().get_all(&query)
    }

    pub fn latest(&self) -> Result<Option<PortfolioSnapshot>> {
        Ok(self.all()?.pop())
    }

    /// Backtests supply marked equity at the configured reporting interval.
    pub fn capture(&self, timestamp: i64, total_value: f64) -> Result<PortfolioSnapshot> {
        let tx = self.repositories.begin()?;
        let portfolio = self.repositories.portfolios().get(self.portfolio_id)?;
        let snapshot = self.record(&portfolio, timestamp, total_value)?;
        tx.commit()?;
        Ok(snapshot)
    }

    /// Order settlement already holds the transaction when recording its snapshot.
    pub(super) fn record(
        &self,
        portfolio: &Portfolio,
        timestamp: i64,
        total_value: f64,
    ) -> Result<PortfolioSnapshot> {
        let positions = PositionService::new(self.repositories, self.portfolio_id).all()?;
        let pending_value = self
            .repositories
            .orders()
            .get_all(&OrderQuery {
                portfolio_id: Some(self.portfolio_id),
                status: Some(OrderStatus::Open),
                ..Default::default()
            })?
            .iter()
            .map(|o| o.remaining_quantity() * o.reservation_price())
            .sum();
        let snapshots = self.repositories.portfolio_snapshots();
        let mut snapshot = snapshots.create(PortfolioSnapshot::capture(
            0,
            timestamp,
            portfolio,
            &positions,
            pending_value,
            total_value,
        )?)?;
        for holding in &mut snapshot.position_snapshots {
            *holding = self
                .repositories
                .position_snapshots()
                .create(holding.clone())?;
        }
        snapshots.update(snapshot.id, snapshot)
    }
}

/// Historical holdings for a single portfolio, including its quote currency.
pub struct PositionSnapshotService<'a> {
    repositories: &'a dyn RepositoryProvider,
    portfolio_id: u64,
}

impl<'a> PositionSnapshotService<'a> {
    pub(crate) fn new(repositories: &'a dyn RepositoryProvider, portfolio_id: u64) -> Self {
        Self {
            repositories,
            portfolio_id,
        }
    }

    pub fn all(&self) -> Result<Vec<PositionSnapshot>> {
        self.repositories
            .position_snapshots()
            .get_all(&PositionSnapshotQuery {
                portfolio_id: Some(self.portfolio_id),
                ..Default::default()
            })
    }

    pub fn for_symbol(&self, symbol: &str) -> Result<Vec<PositionSnapshot>> {
        Ok(self
            .all()?
            .into_iter()
            .filter(|s| s.symbol.eq_ignore_ascii_case(symbol))
            .collect())
    }
}
