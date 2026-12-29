pub mod in_memory_trade_repository;
pub mod sqlite_trade_repository;
pub use in_memory_trade_repository::InMemoryTradeRepository;
pub use sqlite_trade_repository::SqliteTradeRepository;

use super::crud::{Collection, Memory, Record};
use crate::domain::{models::Trade, repositories::TradeQuery};
use std::cell::RefCell;

impl Record for Trade {
    const KIND: &'static str = "trades";
    type Query = TradeQuery;
    fn collection(memory: &Memory) -> &RefCell<Collection<Self>> {
        &memory.trades
    }
    fn id(&self) -> u64 {
        self.id
    }
    fn assign_id(&mut self, id: u64) {
        self.id = id;
        self.link_risk_levels();
    }
}
