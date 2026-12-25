use crate::domain::Result;
use crate::domain::backtesting::{Fill, TradeRepository};

#[derive(Default)]
pub(crate) struct InMemoryTradeRepository(Vec<Fill>);

impl TradeRepository for InMemoryTradeRepository {
    fn record(&mut self, fill: Fill) -> Result<()> {
        self.0.push(fill);
        Ok(())
    }

    fn into_fills(self: Box<Self>) -> Result<Vec<Fill>> {
        Ok(self.0)
    }
}
