pub mod in_memory_portfolio_repository;
pub mod in_memory_portfolio_snapshot_repository;
pub mod sqlite_portfolio_repository;
pub mod sqlite_portfolio_snapshot_repository;
pub use in_memory_portfolio_repository::InMemoryPortfolioRepository;
pub use in_memory_portfolio_snapshot_repository::InMemoryPortfolioSnapshotRepository;
pub use sqlite_portfolio_repository::SqlitePortfolioRepository;
pub use sqlite_portfolio_snapshot_repository::SqlitePortfolioSnapshotRepository;

use super::crud::{Collection, Memory, Record};
use crate::domain::models::{Portfolio, PortfolioSnapshot};
use crate::domain::repositories::{PortfolioQuery, PortfolioSnapshotQuery};
use std::cell::RefCell;

impl Record for Portfolio {
    const KIND: &'static str = "portfolios";
    type Query = PortfolioQuery;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>> {
        &memory.portfolios
    }
    fn id(&self) -> u64 {
        self.id
    }
    fn assign_id(&mut self, id: u64) {
        self.id = id;
    }
}

impl Record for PortfolioSnapshot {
    const KIND: &'static str = "portfolio_snapshots";
    type Query = PortfolioSnapshotQuery;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>> {
        &memory.portfolio_snapshots
    }
    fn id(&self) -> u64 {
        self.id
    }
    fn assign_id(&mut self, id: u64) {
        self.id = id;
        self.link_positions();
    }
}
