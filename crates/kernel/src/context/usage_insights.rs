//! Usage by day: the accounting ledger (`usage_log`) summed per calendar
//! day and model, for usage reports.

use super::*;

/// One day's recorded usage of one provider model (UTC days).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DailyUsage {
    /// `YYYY-MM-DD`.
    pub day: String,
    pub provider: String,
    pub model: String,
    pub turns: u64,
    pub tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub tool_calls: u64,
    /// Cost from the configured pricing (zero when none is configured).
    pub cost_usd: f64,
}

impl SqliteContextManager {
    /// Usage recorded on or after `since` (RFC 3339 or `YYYY-MM-DD`), per
    /// day and model, oldest day first.
    pub fn usage_by_day(&self, since: &str) -> Vec<DailyUsage> {
        let conn = self.locked_conn();
        let Ok(mut statement) = conn.prepare(
            "SELECT substr(timestamp, 1, 10), COALESCE(provider, ''), COALESCE(model, ''), \
             COUNT(*), COALESCE(SUM(tokens_used), 0), COALESCE(SUM(input_tokens), 0), \
             COALESCE(SUM(output_tokens), 0), COALESCE(SUM(cached_tokens), 0), \
             COALESCE(SUM(tool_calls), 0), COALESCE(SUM(estimated_cost_usd), 0.0) \
             FROM usage_log WHERE timestamp >= ?1 GROUP BY 1, 2, 3 ORDER BY 1, 5 DESC",
        ) else {
            return Vec::new();
        };
        let count = |row: &rusqlite::Row<'_>, index| -> rusqlite::Result<u64> {
            Ok(row.get::<_, i64>(index)?.max(0) as u64)
        };
        statement
            .query_map([since], |row| {
                Ok(DailyUsage {
                    day: row.get(0)?,
                    provider: row.get(1)?,
                    model: row.get(2)?,
                    turns: count(row, 3)?,
                    tokens: count(row, 4)?,
                    input_tokens: count(row, 5)?,
                    output_tokens: count(row, 6)?,
                    cached_tokens: count(row, 7)?,
                    tool_calls: count(row, 8)?,
                    cost_usd: row.get(9)?,
                })
            })
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }
}
