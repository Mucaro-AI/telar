//! What tokens cost, for spend limits: Anthropic and Cloudflare report tokens but no
//! dollars. A model whose price isn't known has none here, and the agent says so when a
//! limit is set, instead of counting it as free.

use serde_json::Value;

/// USD per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    /// Input read from the prompt cache.
    pub cached: f64,
    /// Input written to the prompt cache.
    pub write: f64,
    pub output: f64,
    /// Factor on the whole request once its prompt passes 100,000 tokens (Claude Haiku 5.5).
    pub long: f64,
}

/// Anthropic's list prices: model, input, cache read, output, and the factor for long
/// prompts. A 5-minute cache write is 1.25 times the input price on every model.
/// Source: https://platform.claude.com/docs/en/about-claude/pricing, read 2026-12-28.
// ponytail: a dated table, since the Models API has no prices; a model that isn't here
// has no price, so update it when Anthropic releases one or changes a price.
const ANTHROPIC: &[(&str, f64, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 0.20, 40.0, 1.0),
    ("claude-mythos-5-2", 8.0, 0.20, 40.0, 1.0),
    ("claude-fable-5-1", 10.0, 0.25, 50.0, 1.0),
    ("claude-mythos-5-1", 10.0, 0.25, 50.0, 1.0),
    ("claude-fable-5", 10.0, 1.0, 50.0, 1.0),
    ("claude-mythos-5", 10.0, 1.0, 50.0, 1.0),
    ("claude-opus-5-6", 4.0, 0.20, 20.0, 1.0),
    ("claude-opus-5-5", 4.0, 0.20, 20.0, 1.0),
    ("claude-opus-5", 5.0, 0.50, 25.0, 1.0),
    ("claude-opus-4-8", 5.0, 0.50, 25.0, 1.0),
    ("claude-opus-4-7", 5.0, 0.50, 25.0, 1.0),
    ("claude-opus-4-6", 5.0, 0.50, 25.0, 1.0),
    ("claude-opus-4-5", 5.0, 0.50, 25.0, 1.0),
    ("claude-sonnet-5-6", 2.0, 0.10, 10.0, 1.0),
    ("claude-sonnet-5-5", 2.0, 0.10, 10.0, 1.0),
    ("claude-sonnet-5", 2.0, 0.20, 10.0, 1.0),
    ("claude-sonnet-4-6", 3.0, 0.30, 15.0, 1.0),
    ("claude-haiku-5-5", 0.10, 0.01, 0.50, 5.0),
    ("claude-haiku-4-5", 1.0, 0.10, 5.0, 1.0),
];

impl Price {
    /// Models that run on the user's own machines.
    pub const FREE: Self = Self { input: 0.0, cached: 0.0, write: 0.0, output: 0.0, long: 1.0 };

    /// Dollars for one request. `input` is the whole prompt, `cached` and `write` the parts
    /// of it read from and written to the cache.
    pub fn cost(&self, input: u64, cached: u64, write: u64, output: u64) -> f64 {
        let plain = input.saturating_sub(cached + write) as f64;
        let usd = (plain * self.input + cached as f64 * self.cached + write as f64 * self.write + output as f64 * self.output) / 1e6;
        if input > 100_000 { usd * self.long } else { usd }
    }

    /// By model id, with or without its release date (`claude-haiku-4-5-20251001`).
    pub fn anthropic(model: &str) -> Option<Self> {
        let id = model.rsplit_once('-').filter(|(_, d)| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).map_or(model, |(id, _)| id);
        ANTHROPIC.iter().find(|p| p.0 == id).map(|&(_, input, cached, output, long)| Self { input, cached, write: input * 1.25, output, long })
    }

    /// The highest prices among a model's OpenRouter endpoints, since routing may pick any.
    /// Only a fallback: OpenRouter reports the real cost of each request.
    pub fn openrouter(endpoints: &[Value]) -> Option<Self> {
        let usd = |e: &Value, k: &str| e["pricing"][k].as_str().and_then(|s| s.parse::<f64>().ok()).filter(|p| *p >= 0.0).map(|p| p * 1e6);
        endpoints
            .iter()
            .filter_map(|e| {
                let input = usd(e, "prompt")?;
                Some(Self { input, cached: usd(e, "input_cache_read").unwrap_or(input), write: usd(e, "input_cache_write").unwrap_or(input), output: usd(e, "completion")?, long: 1.0 })
            })
            .reduce(|a, b| Self { input: a.input.max(b.input), cached: a.cached.max(b.cached), write: a.write.max(b.write), output: a.output.max(b.output), long: 1.0 })
    }

    /// From a Workers AI catalog record: `{"property_id": "price", "value": [{"unit":
    /// "per M input tokens", "price": 0.29, "currency": "USD"}, ...]}`.
    pub fn cloudflare(record: &Value) -> Option<Self> {
        let list = cloudflare_property(record, "price")?.as_array()?;
        let usd = |unit: &str| list.iter().find(|p| p["unit"] == unit && p["currency"] == "USD").and_then(|p| p["price"].as_f64());
        let input = usd("per M input tokens")?;
        Some(Self { input, cached: usd("per M cached input tokens").unwrap_or(input), write: input, output: usd("per M output tokens")?, long: 1.0 })
    }
}

pub fn cloudflare_property<'a>(record: &'a Value, id: &str) -> Option<&'a Value> {
    record["properties"].as_array()?.iter().find(|p| p["property_id"] == id).map(|p| &p["value"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prices_a_claude_request_with_its_cache() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} != {b}");
        let opus = Price::anthropic("claude-opus-5-6").unwrap();
        // Anthropic's worked example: 10k uncached, 40k cache reads, 15k output on Opus 5.6.
        near(opus.cost(50_000, 40_000, 0, 15_000), 0.04 + 0.008 + 0.30);
        near(opus.cost(1_000_000, 0, 1_000_000, 0), 5.0);
        let haiku = Price::anthropic("claude-haiku-5-5").unwrap();
        near(haiku.cost(100_000, 0, 0, 0), 0.01);
        near(haiku.cost(200_000, 0, 0, 1000), 0.10 + 0.0025);
        assert_eq!(Price::anthropic("claude-haiku-4-5-20251001"), Price::anthropic("claude-haiku-4-5"));
        assert_ne!(Price::anthropic("claude-opus-5"), Price::anthropic("claude-opus-5-5"));
        assert_eq!(Price::anthropic("claude-opus-9"), None, "an unknown model has no price, not a guess");
    }

    #[test]
    fn reads_prices_from_the_openrouter_and_cloudflare_catalogs() {
        let eps = [json!({"pricing": {"prompt": "0.000001", "completion": "0.000004", "input_cache_read": "0.0000001"}}), json!({"pricing": {"prompt": "0.000002", "completion": "0.000003"}})];
        let p = Price::openrouter(&eps).unwrap();
        assert!((p.input - 2.0).abs() < 1e-9 && (p.output - 4.0).abs() < 1e-9 && (p.cached - 2.0).abs() < 1e-9, "{p:?}");
        assert_eq!(Price::openrouter(&[json!({"pricing": {"prompt": "-1", "completion": "-1"}})]), None);
        let r = json!({"properties": [{"property_id": "context_window", "value": "24000"}, {"property_id": "price", "value": [{"unit": "per M input tokens", "price": 0.293, "currency": "USD"}, {"unit": "per M output tokens", "price": 2.253, "currency": "USD"}]}]});
        assert_eq!(Price::cloudflare(&r).map(|p| (p.input, p.output)), Some((0.293, 2.253)));
        assert_eq!(Price::cloudflare(&json!({"properties": []})), None);
    }
}
