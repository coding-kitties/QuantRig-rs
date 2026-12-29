use super::super::crud::{Memory, Store};
use crate::domain::Result;
use crate::domain::models::Position;
use crate::domain::repositories::{CrudRepository, PositionQuery, PositionRepository};
use std::rc::Rc;

#[derive(Default)]
pub struct InMemoryPositionRepository(pub(in crate::infrastructure::repositories) Rc<Memory>);

impl InMemoryPositionRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PositionRepository for InMemoryPositionRepository {}

impl CrudRepository<Position> for InMemoryPositionRepository {
    type Query = PositionQuery;
    fn create(&self, position: Position) -> Result<Position> {
        self.0.create(position)
    }
    fn get(&self, id: u64) -> Result<Position> {
        self.0.get(id)
    }
    fn update(&self, id: u64, position: Position) -> Result<Position> {
        self.0.update(id, position)
    }
    fn delete(&self, id: u64) -> Result<Position> {
        self.0.delete(id)
    }
    fn list(&self, query: &PositionQuery, offset: usize, limit: usize) -> Result<Vec<Position>> {
        self.0.list(query, offset, limit)
    }
    fn count(&self, query: &PositionQuery) -> Result<usize> {
        self.0.count::<Position>(query)
    }
    fn exists(&self, query: &PositionQuery) -> Result<bool> {
        self.0.exists::<Position>(query)
    }
}
