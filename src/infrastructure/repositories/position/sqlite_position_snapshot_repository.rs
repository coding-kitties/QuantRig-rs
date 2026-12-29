use super::super::crud::{Sqlite, Store};
use crate::domain::repositories::{
    CrudRepository, PositionSnapshotQuery, PositionSnapshotRepository,
};
use crate::domain::{Result, models::PositionSnapshot};
use std::{path::Path, rc::Rc};

pub struct SqlitePositionSnapshotRepository(pub(in crate::infrastructure::repositories) Rc<Sqlite>);

impl SqlitePositionSnapshotRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self(Rc::new(Sqlite::open(path)?)))
    }
}

impl PositionSnapshotRepository for SqlitePositionSnapshotRepository {}

impl CrudRepository<PositionSnapshot> for SqlitePositionSnapshotRepository {
    type Query = PositionSnapshotQuery;
    fn create(&self, snapshot: PositionSnapshot) -> Result<PositionSnapshot> {
        self.0.create(snapshot)
    }
    fn get(&self, id: u64) -> Result<PositionSnapshot> {
        self.0.get(id)
    }
    fn update(&self, id: u64, snapshot: PositionSnapshot) -> Result<PositionSnapshot> {
        self.0.update(id, snapshot)
    }
    fn delete(&self, id: u64) -> Result<PositionSnapshot> {
        self.0.delete(id)
    }
    fn list(
        &self,
        query: &PositionSnapshotQuery,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<PositionSnapshot>> {
        self.0.list(query, offset, limit)
    }
    fn count(&self, query: &PositionSnapshotQuery) -> Result<usize> {
        self.0.count::<PositionSnapshot>(query)
    }
    fn exists(&self, query: &PositionSnapshotQuery) -> Result<bool> {
        self.0.exists::<PositionSnapshot>(query)
    }
}
