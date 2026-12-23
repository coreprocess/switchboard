//! What model requests use, and what they cost.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::money::Usd;

/// Tokens and what they cost at list prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Usage {
    /// Input tokens that were neither read from nor written to a cache.
    pub input_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub cache_creation_input_tokens: i64,
    pub output_tokens: i64,
    /// Zero for models without a known price.
    pub list_cost_usd: Usd,
}

impl Usage {
    /// Everything the model read and wrote in one request: the size of the conversation after it.
    pub const fn context_tokens(&self) -> i64 {
        self.input_tokens
            + self.cache_read_input_tokens
            + self.cache_creation_input_tokens
            + self.output_tokens
    }
}
