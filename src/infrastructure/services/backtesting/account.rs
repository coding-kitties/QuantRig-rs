use std::collections::VecDeque;

use crate::domain::backtesting::{EventStateBackend, Study};
use crate::domain::models::{
    Bar, OrderSide, Portfolio, PortfolioSnapshot, Position, PositionSnapshot,
};
use crate::domain::repositories::RepositoryProvider;
use crate::domain::{BacktestError, Result};
use crate::infrastructure::repositories::Repositories;
use crate::services::trading::{OrderService, PortfolioService, PositionService, near, subtract};

struct Holding {
    position: Position,
    lots: [VecDeque<Lot>; 2],
    mark: f64,
}

struct Lot {
    units: f64,
    cost: f64,
    fee: f64,
}

/// Cash is shared; each instrument and direction has an independent FIFO.
pub(super) struct Account {
    portfolio: Portfolio,
    quote: Position,
    holdings: Vec<Holding>,
    cash_flow: f64,
    repositories: Option<Repositories>,
}

impl Account {
    pub fn new(study: &Study, state: EventStateBackend) -> Result<Self> {
        let u = &study.universe;
        let mut portfolio = Portfolio::new(
            "backtest",
            &u.trading_symbol,
            study.initial_capital,
            &u.market,
        )?;
        let repositories = match state {
            EventStateBackend::Rust => None,
            EventStateBackend::Memory => Some(Repositories::in_memory()),
            EventStateBackend::Sql => Some(Repositories::open_sqlite(":memory:")?),
        };
        if let Some(store) = &repositories {
            portfolio = PortfolioService::new(store).create(portfolio)?;
        } else {
            portfolio.id = 1;
            portfolio.initialized = true;
        }
        let mut quote = Position::new(&u.trading_symbol, study.initial_capital, 0.0)?;
        quote.id = 1;
        quote.portfolio_id = portfolio.id;
        Ok(Self {
            portfolio,
            quote,
            holdings: Vec::new(),
            cash_flow: 0.0,
            repositories,
        })
    }

    pub fn add_symbol(&mut self, symbol: &str) -> Result<()> {
        let mut position = Position::new(symbol, 0.0, 0.0)?;
        if position.symbol == self.quote.symbol
            || self
                .holdings
                .iter()
                .any(|h| h.position.symbol == position.symbol)
        {
            return Err(BacktestError::InvalidInput(
                "execution symbols must be distinct from each other and the quote",
            ));
        }
        position.portfolio_id = self.portfolio.id;
        self.holdings.push(Holding {
            position,
            lots: Default::default(),
            mark: 0.0,
        });
        Ok(())
    }

    pub fn deposit(&mut self, amount: f64) -> Result<()> {
        self.portfolio.available_cash += amount;
        self.cash_flow += amount;
        self.quote.set_net(self.portfolio.available_cash, 0.0)?;
        if let Some(store) = &self.repositories {
            let tx = store.begin()?;
            store
                .portfolios()
                .update(self.portfolio.id, self.portfolio.clone())?;
            store
                .positions()
                .update(self.quote.id, self.quote.clone())?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn position(&self, index: usize) -> &Position {
        &self.holdings[index].position
    }
    pub fn cash(&self) -> f64 {
        self.portfolio.cash()
    }
    pub fn buying_power(&self) -> f64 {
        // Short sale proceeds and the matching collateral cannot fund another entry.
        self.cash()
            - 2.0
                * self
                    .holdings
                    .iter()
                    .map(|h| h.position.short_cost)
                    .sum::<f64>()
    }
    pub fn mark(&mut self, index: usize, price: f64) {
        self.holdings[index].mark = price;
    }
    pub fn equity(&self) -> Result<f64> {
        let value = self
            .holdings
            .iter()
            .fold(self.cash(), |total, h| total + h.mark * h.position.amount);
        if !value.is_finite() {
            return Err(BacktestError::InvalidAccountValue);
        }
        Ok(value)
    }

    pub fn fill(
        &mut self,
        index: usize,
        side: OrderSide,
        quantity: f64,
        bar: Bar,
        strategy: &str,
        fee: f64,
    ) -> Result<()> {
        let holding = &mut self.holdings[index];
        let asset = &mut holding.position;
        if let Some(store) = &self.repositories {
            let id = self.portfolio.id;
            OrderService::for_backtest(store, id).execute_at_close(
                &asset.symbol,
                side,
                quantity,
                bar,
                strategy,
                fee,
            )?;
            self.portfolio = store.portfolios().get(id)?;
            *asset = PositionService::new(store, id)
                .get(&asset.symbol)?
                .ok_or(BacktestError::InvalidAccountValue)?;
        } else {
            let notional = bar.close * quantity;
            let short = matches!(side, OrderSide::Short | OrderSide::Cover);
            let lots = &mut holding.lots[usize::from(short)];
            let (basis, gain) = if side.is_entry() {
                lots.push_back(Lot {
                    units: quantity,
                    cost: notional,
                    fee,
                });
                (notional, 0.0)
            } else {
                let mut remaining = quantity;
                let mut cost = 0.0;
                let mut fees = fee;
                while remaining > 0.0 {
                    let Lot {
                        units,
                        cost: value,
                        fee: entry_fee,
                    } = lots.front_mut().ok_or(BacktestError::InvalidAccountValue)?;
                    if remaining >= *units || near(remaining, *units) {
                        cost += *value;
                        fees += *entry_fee;
                        remaining = subtract(remaining, *units);
                        lots.pop_front();
                    } else {
                        let share = *value * (remaining / *units);
                        let fee_share = *entry_fee * (remaining / *units);
                        fees += fee_share;
                        *entry_fee -= fee_share;
                        cost += share;
                        *units -= remaining;
                        *value -= share;
                        break;
                    }
                }
                (
                    cost,
                    if side == OrderSide::Sell {
                        notional - cost
                    } else {
                        cost - notional
                    } - fees,
                )
            };
            let (mut long, mut short_units, mut long_cost, mut short_cost) = (
                asset.long_amount,
                asset.short_amount,
                asset.long_cost,
                asset.short_cost,
            );
            let (units, cost) = if short {
                (&mut short_units, &mut short_cost)
            } else {
                (&mut long, &mut long_cost)
            };
            if side.is_entry() {
                *units += quantity;
                *cost += basis;
            } else {
                *units = subtract(*units, quantity);
                *cost = if *units == 0.0 {
                    0.0
                } else {
                    subtract(*cost, basis)
                };
            }
            *asset = Position::hedged(&asset.symbol, long, short_units, long_cost, short_cost)?;
            asset.id = index as u64 + 2;
            asset.portfolio_id = self.portfolio.id;
            PortfolioService::settle(
                &mut self.portfolio,
                side,
                notional,
                fee,
                0.0,
                gain,
                side == OrderSide::Cover,
            )?;
            self.portfolio.allocated = self.holdings.iter().map(|h| h.position.net_cost()).sum();
        }
        self.quote.set_net(self.portfolio.available_cash, 0.0)
    }

    pub fn capture(
        &mut self,
        timestamp: i64,
        equity: f64,
        parents: &mut Vec<PortfolioSnapshot>,
        children: &mut Vec<PositionSnapshot>,
    ) -> Result<()> {
        let positions =
            std::iter::once(&self.quote).chain(self.holdings.iter().map(|h| &h.position));
        let mut snapshot = PortfolioSnapshot::capture(
            parents.len() as u64 + 1,
            timestamp,
            &self.portfolio,
            positions.filter(|p| p.id != 0),
            0.0,
            equity,
        )?;
        snapshot.cash_flow = std::mem::take(&mut self.cash_flow);
        for child in &mut snapshot.position_snapshots {
            child.id = children.len() as u64 + 1;
            children.push(child.clone());
        }
        parents.push(snapshot);
        Ok(())
    }
}
