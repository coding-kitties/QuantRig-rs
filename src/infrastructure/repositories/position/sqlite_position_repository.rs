use super::super::crud::{Sqlite, Store};
use crate::domain::repositories::{CrudRepository, PositionQuery, PositionRepository};
use crate::domain::{Result, models::Position};
use std::{path::Path, rc::Rc};

pub struct SqlitePositionRepository(pub(in crate::infrastructure::repositories) Rc<Sqlite>);

impl SqlitePositionRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self(Rc::new(Sqlite::open(path)?)))
    }
}

impl PositionRepository for SqlitePositionRepository {}

impl CrudRepository<Position> for SqlitePositionRepository {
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
