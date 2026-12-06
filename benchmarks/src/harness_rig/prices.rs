//! Per-model token prices (`--prices <file>`) and the cost of a task.
//!
//! The file is TOML, one table per model id, prices in US dollars per
//! million tokens:
//!
//! ```toml
//! [models."claude-sonnet-4-5"]
//! input = 3.0
//! output = 15.0
//! cache_read = 0.30    # optional, defaults to input
//! cache_write = 3.75   # optional, defaults to input
//! ```
//!
//! The rig never looks prices up: the cost it reports is exactly what the
//! file says times the tokens the kernel recorded.

use std::collections::BTreeMap;
use std::path::Path;

use kernel::execution::UsageTelemetry;
use serde::{Deserialize, Serialize};

/// Prices of one model, US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    /// Prompt tokens not read from or written to a prompt cache.
    pub input: f64,
    /// Completion tokens.
    pub output: f64,
    /// Prompt tokens read from the provider's prompt cache.
    #[serde(default)]
    pub cache_read: Option<f64>,
    /// Prompt tokens written to the provider's prompt cache.
    #[serde(default)]
    pub cache_write: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriceFile {
    models: BTreeMap<String, ModelPrice>,
}

impl ModelPrice {
    /// Cost in US dollars of the tokens in `usage`. `input_tokens` includes
    /// the cached and cache-written tokens, which are priced separately.
    pub fn cost(&self, usage: &UsageTelemetry) -> f64 {
        let read = u64::from(usage.cached_tokens);
        let write = u64::from(usage.cache_write_tokens);
        let plain = u64::from(usage.input_tokens).saturating_sub(read + write);
        let per_token = |price: f64| price / 1_000_000.0;
        plain as f64 * per_token(self.input)
            + read as f64 * per_token(self.cache_read.unwrap_or(self.input))
            + write as f64 * per_token(self.cache_write.unwrap_or(self.input))
            + f64::from(usage.output_tokens) * per_token(self.output)
    }
}

/// Read `path` and return the prices of `model`.
pub fn load_price(path: &Path, model: &str) -> Result<ModelPrice, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read prices file {}: {error}", path.display()))?;
    let file: PriceFile =
        toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let price = file.models.get(model).copied().ok_or_else(|| {
        format!(
            "{} has no prices for model '{model}' (it lists: {})",
            path.display(),
            file.models.keys().cloned().collect::<Vec<_>>().join(", ")
        )
    })?;
    let values = [
        Some(price.input),
        Some(price.output),
        price.cache_read,
        price.cache_write,
    ];
    if values
        .into_iter()
        .flatten()
        .any(|value| !value.is_finite() || value < 0.0)
    {
        return Err(format!(
            "{}: prices for '{model}' must be finite and not negative",
            path.display()
        ));
    }
    Ok(price)
}
