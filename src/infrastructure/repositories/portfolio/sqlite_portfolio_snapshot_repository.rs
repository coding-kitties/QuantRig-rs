use super::super::crud::{Sqlite, Store};
use crate::domain::repositories::{
    CrudRepository, PortfolioSnapshotQuery, PortfolioSnapshotRepository,
};
use crate::domain::{Result, models::PortfolioSnapshot};
use std::{path::Path, rc::Rc};

pub struct SqlitePortfolioSnapshotRepository(
    pub(in crate::infrastructure::repositories) Rc<Sqlite>,
);

impl SqlitePortfolioSnapshotRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self(Rc::new(Sqlite::open(path)?)))
    }
}

impl PortfolioSnapshotRepository for SqlitePortfolioSnapshotRepository {}

impl CrudRepository<PortfolioSnapshot> for SqlitePortfolioSnapshotRepository {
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
