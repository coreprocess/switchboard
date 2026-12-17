//! List prices that depend on the length of the prompt.

use switchboard_core::{model::Price, money::Usd, session::Usage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tariff {
    pub standard: Price,
    pub long: Option<LongContext>,
}

/// The price of a whole request whose prompt is longer than a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LongContext {
    pub above_prompt_tokens: i64,
    pub price: Price,
}

impl Tariff {
    pub const fn flat(price: Price) -> Self {
        Self {
            standard: price,
            long: None,
        }
    }

    pub fn cost(&self, usage: &Usage) -> Usd {
        let prompt =
            usage.input_tokens + usage.cache_read_input_tokens + usage.cache_creation_input_tokens;
        let price = match &self.long {
            Some(long) if prompt > long.above_prompt_tokens => &long.price,
            _ => &self.standard,
        };
        price.cost(usage)
    }
}
