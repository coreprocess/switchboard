//! What Switchboard knows about models without being told: their limits and list prices.
//!
//! Sources, read on 2026-12-17:
//! - Claude: https://platform.claude.com/docs/en/about-claude/pricing (Azure charges the same prices, and 1.1 times
//!   as much in the US data zone) and https://platform.claude.com/docs/en/about-claude/models/overview
//! - OpenAI prices: https://prices.azure.com/api/retail/prices, the meters "Std Gl" and "Std DZ" of the products
//!   "Azure OpenAI GPT5" and "Azure OpenAI GPT6". The data zone meters cost 1.1 times the global ones in the USA; in
//!   Europe 1.1 times for GPT-5.6 and 1.2 times for GPT-6 and later (region swedencentral).
//! - OpenAI limits:
//!   https://learn.microsoft.com/azure/foundry/foundry-models/concepts/models-sold-directly-by-azure
//! - The prompt length from which OpenAI's long-context prices apply: https://developers.openai.com/api/docs/models
//!
//! `MODEL_CATALOG` overrides all of it.

use switchboard_core::{
    model::{Price, Processing},
    money::Usd,
};

use super::tariff::{LongContext, Tariff};

pub(super) struct Limits {
    /// Input and output together.
    pub context_window: i64,
    pub max_output_tokens: i64,
}

/// Low enough for any current model.
const UNKNOWN: Limits = Limits {
    context_window: 200_000,
    max_output_tokens: 32_000,
};

struct Known {
    model: &'static str,
    limits: Limits,
    prices: Option<Prices>,
}

/// Prices for processing anywhere in the world, in micro-dollars per million tokens.
#[derive(Clone, Copy)]
struct Prices {
    input: i64,
    cached_input: i64,
    cache_write: i64,
    output: i64,
    long: Option<Long>,
    /// What data zones cost, in percent of these prices; nothing where the model is not offered.
    eu_percent: Option<i64>,
    us_percent: Option<i64>,
}

/// What long prompts cost, in percent of the normal price.
#[derive(Clone, Copy)]
struct Long {
    above_prompt_tokens: i64,
    input_percent: i64,
    output_percent: i64,
}

const CLAUDE_LIMITS: Limits = Limits {
    context_window: 1_000_000,
    max_output_tokens: 128_000,
};

const OPENAI_LIMITS: Limits = Limits {
    context_window: 1_050_000,
    max_output_tokens: 128_000,
};

const OPENAI_LONG: Long = Long {
    above_prompt_tokens: 272_000,
    input_percent: 200,
    output_percent: 150,
};

/// Claude's cache is written at 1.25 times the input price for the five minutes Switchboard uses.
const fn claude(model: &'static str, input: i64, cached_input: i64, output: i64) -> Known {
    Known {
        model,
        limits: CLAUDE_LIMITS,
        prices: Some(Prices {
            input,
            cached_input,
            cache_write: input * 5 / 4,
            output,
            long: None,
            eu_percent: None,
            us_percent: Some(110),
        }),
    }
}

/// OpenAI writes its cache at 1.25 times the input price, too.
const fn openai(
    model: &'static str,
    input: i64,
    cached_input: i64,
    output: i64,
    eu_percent: i64,
) -> Known {
    Known {
        model,
        limits: OPENAI_LIMITS,
        prices: Some(Prices {
            input,
            cached_input,
            cache_write: input * 5 / 4,
            output,
            long: Some(OPENAI_LONG),
            eu_percent: Some(eu_percent),
            us_percent: Some(110),
        }),
    }
}

const HAIKU_5_5: Known = Known {
    model: "claude-haiku-5-5",
    limits: CLAUDE_LIMITS,
    prices: Some(Prices {
        input: 100_000,
        cached_input: 10_000,
        cache_write: 125_000,
        output: 500_000,
        long: Some(Long {
            above_prompt_tokens: 100_000,
            input_percent: 500,
            output_percent: 500,
        }),
        eu_percent: None,
        us_percent: Some(110),
    }),
};

#[rustfmt::skip]
const MODELS: &[Known] = &[
    //     model                       input     cached     output
    claude("claude-fable-5-2",      8_000_000,   200_000, 40_000_000),
    claude("claude-fable-5-1",     10_000_000,   250_000, 50_000_000),
    claude("claude-opus-5-6",       4_000_000,   200_000, 20_000_000),
    claude("claude-opus-5-5",       4_000_000,   200_000, 20_000_000),
    claude("claude-opus-5-5-fast",  8_000_000,   400_000, 40_000_000),
    claude("claude-opus-5",         5_000_000,   500_000, 25_000_000),
    claude("claude-opus-4-8",       5_000_000,   500_000, 25_000_000),
    claude("claude-opus-4-7",       5_000_000,   500_000, 25_000_000),
    claude("claude-opus-4-6",       5_000_000,   500_000, 25_000_000),
    claude("claude-sonnet-5-6",     2_000_000,   100_000, 10_000_000),
    claude("claude-sonnet-5-5",     2_000_000,   100_000, 10_000_000),
    claude("claude-sonnet-5",       2_000_000,   200_000, 10_000_000),
    claude("claude-sonnet-4-6",     3_000_000,   300_000, 15_000_000),
    HAIKU_5_5,
    //     model                       input     cached     output    EU %
    openai("gpt-5.6-sol",           4_000_000,   400_000, 20_000_000, 110),
    openai("gpt-5.6-terra",         2_000_000,   200_000, 12_000_000, 110),
    openai("gpt-5.6-luna",            200_000,    20_000,  1_200_000, 110),
    openai("gpt-6-astra",          10_000_000, 1_000_000, 50_000_000, 120),
    openai("gpt-6-sol",             2_000_000,   200_000, 10_000_000, 120),
    openai("gpt-6-luna",              100_000,    10_000,    500_000, 120),
    openai("gpt-6.1-sol",           2_000_000,   100_000, 10_000_000, 120),
    openai("gpt-6.1-terra",         1_000_000,    50_000,  5_000_000, 120),
    openai("gpt-6.2-astra",         8_000_000,   400_000, 40_000_000, 120),
    openai("gpt-6.2-sol",           2_000_000,   100_000, 10_000_000, 120),
    openai("gpt-6.3-astra",         8_000_000,   400_000, 40_000_000, 110),
];

fn known(model: &str) -> Option<&'static Known> {
    MODELS.iter().find(|known| known.model == model)
}

pub(super) fn limits(model: &str) -> &'static Limits {
    known(model).map_or(&UNKNOWN, |known| &known.limits)
}

pub(super) fn tariff(model: &str, processing: &Processing) -> Option<Tariff> {
    let prices = known(model)?.prices?;
    let percent = match processing {
        Processing::Global => Some(100),
        Processing::Eu => prices.eu_percent,
        Processing::Us => prices.us_percent,
        // None of these models has a price for a single region.
        Processing::Region { .. } => None,
    }?;
    let price = |input_percent: i64, output_percent: i64| {
        let input = |micros: i64| Usd::from_micros(micros * percent * input_percent / 10_000);
        Price {
            input: input(prices.input),
            cached_input: input(prices.cached_input),
            cache_write: input(prices.cache_write),
            output: Usd::from_micros(prices.output * percent * output_percent / 10_000),
        }
    };
    Some(Tariff {
        standard: price(100, 100),
        long: prices.long.map(|long| LongContext {
            above_prompt_tokens: long.above_prompt_tokens,
            price: price(long.input_percent, long.output_percent),
        }),
    })
}

#[cfg(test)]
mod tests {
    use switchboard_core::usage::Usage;

    use super::*;

    fn micros(price: &Price) -> [i64; 4] {
        [
            price.input,
            price.cached_input,
            price.cache_write,
            price.output,
        ]
        .map(Usd::micros)
    }

    #[test]
    fn prices_of_the_eu_data_zone() {
        let sol = tariff("gpt-6-sol", &Processing::Eu).expect("a price");
        assert_eq!(
            micros(&sol.standard),
            [2_400_000, 240_000, 3_000_000, 12_000_000]
        );
        assert_eq!(
            micros(&sol.long.expect("a long-context price").price),
            [4_800_000, 480_000, 6_000_000, 18_000_000]
        );
        let luna = tariff("gpt-5.6-luna", &Processing::Eu).expect("a price");
        assert_eq!(
            micros(&luna.standard),
            [220_000, 22_000, 275_000, 1_320_000]
        );
        assert_eq!(
            micros(&luna.long.expect("a long-context price").price),
            [440_000, 44_000, 550_000, 1_980_000]
        );
        let astra = tariff("gpt-6.3-astra", &Processing::Eu).expect("a price");
        assert_eq!(
            micros(&astra.standard),
            [8_800_000, 440_000, 11_000_000, 44_000_000]
        );
        assert_eq!(
            micros(&astra.long.expect("a long-context price").price),
            [17_600_000, 880_000, 22_000_000, 66_000_000]
        );
        assert_eq!(tariff("claude-opus-5-5", &Processing::Eu), None);
    }

    #[test]
    fn prices_of_claude() {
        let opus = tariff("claude-opus-5-5", &Processing::Global).expect("a price");
        assert_eq!(
            micros(&opus.standard),
            [4_000_000, 200_000, 5_000_000, 20_000_000]
        );
        assert_eq!(opus.long, None);
    }

    #[test]
    fn a_long_prompt_costs_more_as_a_whole() {
        let haiku = tariff("claude-haiku-5-5", &Processing::Global).expect("a price");
        let usage = |cache_read_input_tokens: i64| Usage {
            input_tokens: 50_000,
            cache_read_input_tokens,
            output_tokens: 1000,
            ..Usage::default()
        };
        assert_eq!(haiku.cost(&usage(50_000)).micros(), 5000 + 500 + 500);
        assert_eq!(haiku.cost(&usage(60_000)).micros(), 25_000 + 3000 + 2500);
    }

    #[test]
    fn unknown_models_have_careful_limits_and_no_price() {
        assert_eq!(limits("gpt-9").context_window, 200_000);
        assert_eq!(limits("gpt-9").max_output_tokens, 32_000);
        assert_eq!(tariff("gpt-9", &Processing::Global), None);
    }
}
