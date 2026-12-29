//! In-memory and SQLite repositories for portfolio services.

mod crud;

pub mod order;
pub mod portfolio;
pub mod position;
mod sqlite;
pub mod trade;

pub(crate) mod fill_repository;

use crate::domain::Result;
use crate::domain::repositories::{
    OrderRepository, PortfolioRepository, PortfolioSnapshotRepository, PositionRepository,
    PositionSnapshotRepository, RepositoryProvider, RepositoryTransaction, TradeRepository,
};
use std::path::Path;
use std::rc::Rc;

pub use order::{InMemoryOrderRepository, SqliteOrderRepository};
pub use portfolio::{
    InMemoryPortfolioRepository, InMemoryPortfolioSnapshotRepository, SqlitePortfolioRepository,
    SqlitePortfolioSnapshotRepository,
};
pub use position::{
    InMemoryPositionRepository, InMemoryPositionSnapshotRepository, SqlitePositionRepository,
    SqlitePositionSnapshotRepository,
};
pub use trade::{InMemoryTradeRepository, SqliteTradeRepository};

enum Backend {
    Memory(Rc<crud::Memory>),
    Sqlite(Rc<crud::Sqlite>),
}

/// All repositories in a set share the same transaction and ID sequences.
pub struct Repositories {
    backend: Backend,
    orders: Box<dyn OrderRepository>,
    trades: Box<dyn TradeRepository>,
    positions: Box<dyn PositionRepository>,
    portfolios: Box<dyn PortfolioRepository>,
    position_snapshots: Box<dyn PositionSnapshotRepository>,
    portfolio_snapshots: Box<dyn PortfolioSnapshotRepository>,
}

impl Repositories {
    pub fn in_memory() -> Self {
        let store = Rc::new(crud::Memory::default());
        Self {
            backend: Backend::Memory(store.clone()),
            orders: Box::new(InMemoryOrderRepository(store.clone())),
            trades: Box::new(InMemoryTradeRepository(store.clone())),
            positions: Box::new(InMemoryPositionRepository(store.clone())),
            portfolios: Box::new(InMemoryPortfolioRepository(store.clone())),
            position_snapshots: Box::new(InMemoryPositionSnapshotRepository(store.clone())),
            portfolio_snapshots: Box::new(InMemoryPortfolioSnapshotRepository(store)),
        }
    }

    pub fn open_sqlite(path: impl AsRef<Path>) -> Result<Self> {
        let store = Rc::new(crud::Sqlite::open(path)?);
        Ok(Self {
            backend: Backend::Sqlite(store.clone()),
            orders: Box::new(SqliteOrderRepository(store.clone())),
            trades: Box::new(SqliteTradeRepository(store.clone())),
            positions: Box::new(SqlitePositionRepository(store.clone())),
            portfolios: Box::new(SqlitePortfolioRepository(store.clone())),
            position_snapshots: Box::new(SqlitePositionSnapshotRepository(store.clone())),
            portfolio_snapshots: Box::new(SqlitePortfolioSnapshotRepository(store)),
        })
    }
}

impl RepositoryProvider for Repositories {
    fn begin(&self) -> Result<Box<dyn RepositoryTransaction + '_>> {
        match &self.backend {
            Backend::Memory(store) => store.begin(),
            Backend::Sqlite(store) => store.begin(),
        }
    }

    fn orders(&self) -> &dyn OrderRepository {
        self.orders()
    }
    fn trades(&self) -> &dyn TradeRepository {
        self.trades()
    }
    fn positions(&self) -> &dyn PositionRepository {
        self.positions()
    }
    fn portfolios(&self) -> &dyn PortfolioRepository {
        self.portfolios()
    }
    fn position_snapshots(&self) -> &dyn PositionSnapshotRepository {
        self.position_snapshots()
    }
    fn portfolio_snapshots(&self) -> &dyn PortfolioSnapshotRepository {
        self.portfolio_snapshots()
    }
}

impl Repositories {
    pub fn orders(&self) -> &dyn OrderRepository {
        self.orders.as_ref()
    }
    pub fn trades(&self) -> &dyn TradeRepository {
        self.trades.as_ref()
    }
    pub fn positions(&self) -> &dyn PositionRepository {
        self.positions.as_ref()
    }
    pub fn portfolios(&self) -> &dyn PortfolioRepository {
        self.portfolios.as_ref()
    }
    pub fn position_snapshots(&self) -> &dyn PositionSnapshotRepository {
        self.position_snapshots.as_ref()
    }
    pub fn portfolio_snapshots(&self) -> &dyn PortfolioSnapshotRepository {
        self.portfolio_snapshots.as_ref()
    }
}
