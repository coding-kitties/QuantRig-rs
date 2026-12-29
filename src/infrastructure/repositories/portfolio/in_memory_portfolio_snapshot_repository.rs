use super::super::crud::{Memory, Store};
use crate::domain::Result;
use crate::domain::models::PortfolioSnapshot;
use crate::domain::repositories::{
    CrudRepository, PortfolioSnapshotQuery, PortfolioSnapshotRepository,
};
use std::rc::Rc;

#[derive(Default)]
pub struct InMemoryPortfolioSnapshotRepository(
    pub(in crate::infrastructure::repositories) Rc<Memory>,
);

impl InMemoryPortfolioSnapshotRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PortfolioSnapshotRepository for InMemoryPortfolioSnapshotRepository {}

impl CrudRepository<PortfolioSnapshot> for InMemoryPortfolioSnapshotRepository {
    type Query = PortfolioSnapshotQuery;
    fn create(&self, snapshot: PortfolioSnapshot) -> Result<PortfolioSnapshot> {
        self.0.create(snapshot)
    }
    fn get(&self, id: u64) -> Result<PortfolioSnapshot> {
        self.0.get(id)
    }
    fn update(&self, id: u64, snapshot: PortfolioSnapshot) -> Result<PortfolioSnapshot> {
        self.0.update(id, snapshot)
    }
    fn delete(&self, id: u64) -> Result<PortfolioSnapshot> {
        self.0.delete(id)
    }
    fn list(
        &self,
        query: &PortfolioSnapshotQuery,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<PortfolioSnapshot>> {
        self.0.list(query, offset, limit)
    }
    fn count(&self, query: &PortfolioSnapshotQuery) -> Result<usize> {
        self.0.count::<PortfolioSnapshot>(query)
    }
    fn exists(&self, query: &PortfolioSnapshotQuery) -> Result<bool> {
        self.0.exists::<PortfolioSnapshot>(query)
    }
}
