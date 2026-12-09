//! List prices of well-known models, for the cost the interactive client
//! shows when no pricing is configured. A configured price (`[budgets]
//! provider_model_token_pricing` and friends) always wins: the kernel records
//! the cost it charged, and these figures only fill in an estimate where it
//! recorded none. Unknown models have no estimate.

use kernel::context::ModelUsageTotal;

/// USD per million input, output and cache-read tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cached: f64,
}

const fn price(input: f64, output: f64, cached: f64) -> Price {
    Price {
        input,
        output,
        cached,
    }
}

/// List prices (USD per million tokens) of models served by first-party
/// APIs: Anthropic's, and the default models of other providers. A provider
/// may charge differently (batch, regional or long-context rates); a
/// configured price always wins.
const PRICES: &[(&str, Price)] = &[
    ("gpt-5", price(1.25, 10.0, 0.125)),
    ("gpt-5-mini", price(0.25, 2.0, 0.025)),
    ("gpt-5-nano", price(0.05, 0.4, 0.005)),
    ("grok-4", price(3.0, 15.0, 0.75)),
    ("deepseek-chat", price(0.28, 0.42, 0.028)),
    ("deepseek-reasoner", price(0.28, 0.42, 0.028)),
    ("llama-3.3-70b-versatile", price(0.59, 0.79, 0.59)),
    ("mistral-medium-latest", price(0.4, 2.0, 0.4)),
    ("sonar-pro", price(3.0, 15.0, 3.0)),
    ("sonar", price(1.0, 1.0, 1.0)),
    (
        "claude-fable-5-2",
        Price {
            input: 8.0,
            output: 40.0,
            cached: 0.2,
        },
    ),
    (
        "claude-mythos-5-2",
        Price {
            input: 8.0,
            output: 40.0,
            cached: 0.2,
        },
    ),
    (
        "claude-fable-5-1",
        Price {
            input: 10.0,
            output: 50.0,
            cached: 1.0,
        },
    ),
    (
        "claude-fable-5",
        Price {
            input: 10.0,
            output: 50.0,
            cached: 1.0,
        },
    ),
    (
        "claude-opus-5-5",
        Price {
            input: 4.0,
            output: 20.0,
            cached: 0.2,
        },
    ),
    (
        "claude-opus-5",
        Price {
            input: 5.0,
            output: 25.0,
            cached: 0.5,
        },
    ),
    (
        "claude-opus-4-8",
        Price {
            input: 5.0,
            output: 25.0,
            cached: 0.5,
        },
    ),
    (
        "claude-opus-4-7",
        Price {
            input: 5.0,
            output: 25.0,
            cached: 0.5,
        },
    ),
    (
        "claude-opus-4-6",
        Price {
            input: 5.0,
            output: 25.0,
            cached: 0.5,
        },
    ),
    (
        "claude-sonnet-5-5",
        Price {
            input: 2.0,
            output: 10.0,
            cached: 0.1,
        },
    ),
    (
        "claude-sonnet-5",
        Price {
            input: 2.0,
            output: 10.0,
            cached: 0.2,
        },
    ),
    (
        "claude-sonnet-4-6",
        Price {
            input: 3.0,
            output: 15.0,
            cached: 0.3,
        },
    ),
    (
        "claude-haiku-5-5",
        Price {
            input: 0.1,
            output: 0.5,
            cached: 0.01,
        },
    ),
    (
        "claude-haiku-4-5",
        Price {
            input: 1.0,
            output: 5.0,
            cached: 0.1,
        },
    ),
];

/// The list price of `model`, matching a provider prefix (`anthropic.`,
/// `us.anthropic.`) and a date suffix (`-20260101`) loosely.
pub fn list_price(model: &str) -> Option<Price> {
    // `openai/gpt-5` (OpenRouter), `us.anthropic.claude-...` (Bedrock).
    let model = model.rsplit('/').next().unwrap_or(model);
    let model = model.rsplit('.').next().unwrap_or(model);
    // Bedrock's version suffix: `-v1:0`.
    let model = model
        .rsplit_once("-v")
        .filter(|(_, version)| {
            version.split_once(':').is_some_and(|(major, minor)| {
                [major, minor]
                    .iter()
                    .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
            })
        })
        .map_or(model, |(name, _)| name);
    PRICES
        .iter()
        .filter(|(name, _)| {
            model == *name
                || model.strip_prefix(name).is_some_and(|rest| {
                    rest.starts_with(['-', '@']) && rest[1..].chars().all(|c| c.is_ascii_digit())
                })
        })
        .map(|(_, price)| *price)
        .next()
}

/// The cost of `usage`: what the kernel charged when it charged anything,
/// else the list-price estimate. `None` when neither is known; the flag is
/// true for an estimate.
pub fn cost(usage: &[ModelUsageTotal]) -> Option<(f64, bool)> {
    let mut total = 0.0;
    let mut estimated = false;
    let mut known = false;
    for row in usage {
        if row.cost_usd > 0.0 {
            total += row.cost_usd;
            known = true;
        } else if let Some(price) =
            list_price(&row.model).or_else(|| crate::catalog::price(&row.model))
        {
            let cached = row.cached_tokens.min(row.input_tokens);
            total += ((row.input_tokens - cached) as f64 * price.input
                + cached as f64 * price.cached
                + row.output_tokens as f64 * price.output)
                / 1_000_000.0;
            known = true;
            estimated = true;
        } else if row.tokens == 0 {
            known = true;
        }
    }
    known.then_some((total, estimated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_prices_match_ids_with_prefixes_and_dates() {
        assert_eq!(list_price("claude-haiku-5-5").unwrap().input, 0.1);
        assert_eq!(
            list_price("anthropic.claude-opus-5-5").unwrap().output,
            20.0
        );
        assert_eq!(list_price("claude-haiku-4-5-20251001").unwrap().input, 1.0);
        // `claude-opus-5` is not `claude-opus-5-5`, and unknown models have none.
        assert_eq!(list_price("claude-opus-5").unwrap().input, 5.0);
        assert!(list_price("gpt-unknown").is_none());
        // Bedrock, Vertex and OpenRouter spellings of the same models.
        assert_eq!(
            list_price("us.anthropic.claude-haiku-4-5-20251001-v1:0")
                .unwrap()
                .input,
            1.0
        );
        assert_eq!(list_price("claude-haiku-4-5@20251001").unwrap().output, 5.0);
        assert_eq!(list_price("openai/gpt-5").unwrap().input, 1.25);
        assert_eq!(list_price("grok-4").unwrap().output, 15.0);
        assert!(list_price("claude-opus-5-5-preview").is_none());
    }

    #[test]
    fn a_charged_cost_wins_over_the_estimate() {
        let row = |model: &str, cost_usd: f64| ModelUsageTotal {
            model: model.into(),
            tokens: 1_200_000,
            input_tokens: 1_000_000,
            output_tokens: 200_000,
            cached_tokens: 500_000,
            cost_usd,
            ..ModelUsageTotal::default()
        };
        assert_eq!(cost(&[row("claude-haiku-5-5", 0.5)]), Some((0.5, false)));
        let (estimate, estimated) = cost(&[row("claude-haiku-5-5", 0.0)]).unwrap();
        assert!(estimated);
        assert!((estimate - (0.05 + 0.005 + 0.1)).abs() < 1e-9, "{estimate}");
        assert_eq!(cost(&[row("mystery", 0.0)]), None);
        assert_eq!(cost(&[]), None);
    }
}
