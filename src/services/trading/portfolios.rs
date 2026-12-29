use crate::domain::models::{Order, Portfolio, Position};
use crate::domain::repositories::{OrderQuery, PortfolioQuery, RepositoryProvider};
use crate::domain::{BacktestError, Result};

/// Actual fees and slippage incurred by the portfolio, not a forecast.
#[derive(Debug, PartialEq)]
pub struct OrderCostOverview {
    pub portfolio_id: u64,
    pub identifier: String,
    pub market: String,
    pub trading_symbol: String,
    pub number_of_orders: usize,
    pub number_of_filled_orders: usize,
    pub total_order_fee: f64,
    pub total_slippage: f64,
}

/// Owns portfolio initialization and account-level reporting across markets.
pub struct PortfolioService<'a> {
    repositories: &'a dyn RepositoryProvider,
}

impl<'a> PortfolioService<'a> {
    pub(crate) fn new(repositories: &'a dyn RepositoryProvider) -> Self {
        Self { repositories }
    }

    /// Create a funded portfolio and quote holding together. Matching configurations
    /// reuse the account; conflicting settings never reset balances or open orders.
    pub fn create(&self, mut portfolio: Portfolio) -> Result<Portfolio> {
        if portfolio.identifier.trim().is_empty() || !super::positive(portfolio.available_cash) {
            return Err(BacktestError::InvalidInput(
                "a portfolio requires an identifier and positive funding",
            ));
        }
        let tx = self.repositories.begin()?;
        let query = PortfolioQuery {
            identifier: Some(portfolio.identifier.clone()),
            ..Default::default()
        };
        if let Some(existing) = self.repositories.portfolios().list(&query, 0, 1)?.pop() {
            if existing.initial_cash != portfolio.initial_cash
                || existing.trading_symbol != portfolio.trading_symbol
                || existing.market != portfolio.market
            {
                return Err(BacktestError::InvalidInput(
                    "portfolio identifier already has different settings",
                ));
            }
            tx.commit()?;
            return Ok(existing);
        }
        portfolio.initial_cash = portfolio.available_cash;
        portfolio.initialized = true;
        let portfolio = self.repositories.portfolios().create(portfolio)?;
        let mut quote = Position::new(&portfolio.trading_symbol, portfolio.available_cash, 0.0)?;
        quote.portfolio_id = portfolio.id;
        self.repositories.positions().create(quote)?;
        tx.commit()?;
        Ok(portfolio)
    }

    /// Read a portfolio by its storage ID.
    pub fn get(&self, id: u64) -> Result<Portfolio> {
        self.repositories.portfolios().get(id)
    }

    pub fn find(&self, query: &PortfolioQuery) -> Result<Portfolio> {
        self.repositories.portfolios().find(query)
    }

    pub fn get_all(&self, query: &PortfolioQuery) -> Result<Vec<Portfolio>> {
        self.repositories.portfolios().get_all(query)
    }

    pub fn exists(&self, query: &PortfolioQuery) -> Result<bool> {
        self.repositories.portfolios().exists(query)
    }

    /// Aggregate costs for each selected portfolio, including partially filled orders.
    pub fn get_order_cost_overview(
        &self,
        query: &PortfolioQuery,
    ) -> Result<Vec<OrderCostOverview>> {
        self.get_all(query)?
            .into_iter()
            .map(|p| {
                let orders = self.repositories.orders().get_all(&OrderQuery {
                    portfolio_id: Some(p.id),
                    ..Default::default()
                })?;
                Ok(OrderCostOverview {
                    portfolio_id: p.id,
                    identifier: p.identifier,
                    market: p.market,
                    trading_symbol: p.trading_symbol,
                    number_of_orders: orders.len(),
                    number_of_filled_orders: orders
                        .iter()
                        .filter(|order| order.filled_quantity > 0.0)
                        .count(),
                    total_order_fee: orders.iter().map(|order| order.fees).sum(),
                    total_slippage: orders
                        .iter()
                        .filter_map(|order| order.details.slippage)
                        .sum(),
                })
            })
            .collect()
    }

    /// Apply only this execution's cash movement, not the cumulative filled value.
    pub(super) fn settle(
        portfolio: &mut Portfolio,
        order: &Order,
        notional: f64,
        fee: f64,
        release: f64,
        realized_pnl: f64,
        allow_cover_deficit: bool,
    ) -> Result<()> {
        use crate::domain::models::OrderSide;
        let buys = matches!(order.request.side, OrderSide::Buy | OrderSide::Cover);
        let payment = if buys { notional } else { -notional } + fee;
        let available = super::subtract(portfolio.available_cash + release, payment);
        if buys && available < 0.0 && !allow_cover_deficit {
            return Err(BacktestError::InvalidInput(
                "insufficient cash to settle fill and fee",
            ));
        }
        portfolio.available_cash = available;
        portfolio.reserved_cash = super::subtract(portfolio.reserved_cash, release);
        portfolio.realized_pnl += realized_pnl;
        portfolio.fees += fee;
        portfolio.record_fill(order.request.side, notional)
    }
}
