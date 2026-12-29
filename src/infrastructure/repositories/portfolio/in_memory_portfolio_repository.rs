use super::super::crud::{Memory, Store};
use crate::domain::Result;
use crate::domain::models::Portfolio;
use crate::domain::repositories::{CrudRepository, PortfolioQuery, PortfolioRepository};
use std::rc::Rc;

#[derive(Default)]
pub struct InMemoryPortfolioRepository(pub(in crate::infrastructure::repositories) Rc<Memory>);

impl InMemoryPortfolioRepository {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PortfolioRepository for InMemoryPortfolioRepository {}

impl CrudRepository<Portfolio> for InMemoryPortfolioRepository {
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
