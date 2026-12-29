use super::super::crud::{Sqlite, Store};
use crate::domain::repositories::{CrudRepository, PortfolioQuery, PortfolioRepository};
use crate::domain::{Result, models::Portfolio};
use std::{path::Path, rc::Rc};

pub struct SqlitePortfolioRepository(pub(in crate::infrastructure::repositories) Rc<Sqlite>);

impl SqlitePortfolioRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self(Rc::new(Sqlite::open(path)?)))
    }
}

impl PortfolioRepository for SqlitePortfolioRepository {}

impl CrudRepository<Portfolio> for SqlitePortfolioRepository {
    type Query = PortfolioQuery;
    fn create(&self, portfolio: Portfolio) -> Result<Portfolio> {
        self.0.create(portfolio)
    }
    fn get(&self, id: u64) -> Result<Portfolio> {
        self.0.get(id)
    }
    fn update(&self, id: u64, portfolio: Portfolio) -> Result<Portfolio> {
        self.0.update(id, portfolio)
    }
    fn delete(&self, id: u64) -> Result<Portfolio> {
        self.0.delete(id)
    }
    fn list(&self, query: &PortfolioQuery, offset: usize, limit: usize) -> Result<Vec<Portfolio>> {
        self.0.list(query, offset, limit)
    }
    fn count(&self, query: &PortfolioQuery) -> Result<usize> {
        self.0.count::<Portfolio>(query)
    }
    fn exists(&self, query: &PortfolioQuery) -> Result<bool> {
        self.0.exists::<Portfolio>(query)
    }
}
