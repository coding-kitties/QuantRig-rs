use super::super::crud::{Memory, Store};
use crate::domain::Result;
use crate::domain::models::PositionSnapshot;
use crate::domain::repositories::{
    CrudRepository, PositionSnapshotQuery, PositionSnapshotRepository,
};
use std::rc::Rc;

#[derive(Default)]
pub struct InMemoryPositionSnapshotRepository(
    pub(in crate::infrastructure::repositories) Rc<Memory>,
);

impl InMemoryPositionSnapshotRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PositionSnapshotRepository for InMemoryPositionSnapshotRepository {}

impl CrudRepository<PositionSnapshot> for InMemoryPositionSnapshotRepository {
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
