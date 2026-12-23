//! Model prices of the coding agents spruce integrates with (spruce-vcs-core knows no vendor).

use spruce_vcs_core::Repo;
use spruce_vcs_core::usage::{ModelPrice, Price, PriceOverride, Pricing, p};
use std::collections::BTreeMap;

struct Builtin {
    ids: &'static [&'static str],
    price: ModelPrice,
}

const fn only(base: Price) -> ModelPrice {
    ModelPrice { base, long: None, fast: None, fast_long: None }
}

const fn m(ids: &'static [&'static str], base: Price) -> Builtin {
    Builtin { ids, price: only(base) }
}

/// Anthropic list prices, <https://platform.claude.com/docs/en/about-claude/pricing> (read 2026-12-14).
/// Columns: input, output, 5-minute cache write, 1-hour cache write, cache read. Cache prices on top of fast
/// mode follow the same multipliers. Models not listed there (Claude 3.x) are left unpriced on purpose:
/// add them under `[pricing."<model>"]` in the config.
const BUILTIN: &[Builtin] = &[
    Builtin {
        ids: &["claude-fable-5-2", "claude-mythos-5-2"],
        price: ModelPrice {
            base: p(8.0, 40.0, 10.0, 16.0, 0.20),
            long: None,
            fast: Some(p(16.0, 80.0, 20.0, 32.0, 0.40)),
            fast_long: None,
        },
    },
    m(&["claude-fable-5-1", "claude-mythos-5-1"], p(10.0, 50.0, 12.5, 20.0, 0.25)),
    m(&["claude-fable-5", "claude-mythos-5"], p(10.0, 50.0, 12.5, 20.0, 1.0)),
    Builtin {
        ids: &["claude-opus-5-5"],
        price: ModelPrice {
            base: p(4.0, 20.0, 5.0, 8.0, 0.20),
            long: None,
            fast: Some(p(8.0, 40.0, 10.0, 16.0, 0.40)),
            fast_long: None,
        },
    },
    Builtin {
        ids: &["claude-opus-5"],
        price: ModelPrice {
            base: p(5.0, 25.0, 6.25, 10.0, 0.50),
            long: None,
            fast: Some(p(10.0, 50.0, 12.5, 20.0, 1.0)),
            fast_long: None,
        },
    },
    m(&["claude-opus-4-8", "claude-opus-4-7", "claude-opus-4-6", "claude-opus-4-5"], p(5.0, 25.0, 6.25, 10.0, 0.50)),
    m(&["claude-opus-4-1", "claude-opus-4"], p(15.0, 75.0, 18.75, 30.0, 1.50)),
    m(&["claude-sonnet-5-5"], p(2.0, 10.0, 2.5, 4.0, 0.10)),
    m(&["claude-sonnet-5"], p(2.0, 10.0, 2.5, 4.0, 0.20)),
    m(&["claude-sonnet-4-6", "claude-sonnet-4-5", "claude-sonnet-4"], p(3.0, 15.0, 3.75, 6.0, 0.30)),
    Builtin {
        ids: &["claude-haiku-5-5"],
        price: ModelPrice {
            base: p(0.10, 0.50, 0.125, 0.20, 0.01),
            long: Some((100_000, p(0.50, 2.50, 0.625, 1.0, 0.05))),
            fast: None,
            fast_long: None,
        },
    },
    m(&["claude-haiku-4-5"], p(1.0, 5.0, 1.25, 2.0, 0.10)),
];

/// A long-context price applies above this many input tokens, cached ones included (OpenAI).
const LONG: u64 = 272_000;

/// `Price` as OpenAI lists it: input, cached input, output, 30-minute cache write, 12-hour cache write.
const fn o(input: f64, cached: f64, output: f64, write: f64, write_long: f64) -> Price {
    p(input, output, write, write_long, cached)
}

/// The same for models whose cache writes have no price of their own: they are input.
const fn o3(input: f64, cached: f64, output: f64) -> Price {
    o(input, cached, output, input, input)
}

const fn twice(a: Price) -> Price {
    p(a.input * 2.0, a.output * 2.0, a.cache_write * 2.0, a.cache_write_1h * 2.0, a.cache_read * 2.0)
}

/// Fast mode costs twice the standard price, for short and for long prompts.
const fn gpt(ids: &'static [&'static str], base: Price, long: Price) -> Builtin {
    let (fast, fast_long) = (Some(twice(base)), Some(twice(long)));
    Builtin { ids, price: ModelPrice { base, long: Some((LONG, long)), fast, fast_long } }
}

/// OpenAI list prices, <https://developers.openai.com/api/docs/pricing> (read 2026-12-23). A ChatGPT plan is not billed
/// by them: they say what the same work costs over the API. Models the page does not list (gpt-5, gpt-5-codex, the
/// Codex variants of 5.1 and 5.2) and the ultrafast tier are left unpriced.
const OPENAI: &[Builtin] = &[
    gpt(&["gpt-6.3-astra", "gpt-6.2-astra"], o(8.0, 0.40, 40.0, 10.0, 20.0), o(16.0, 0.80, 60.0, 20.0, 40.0)),
    gpt(&["gpt-6-astra"], o(10.0, 1.0, 50.0, 12.5, 25.0), o(20.0, 2.0, 75.0, 25.0, 50.0)),
    gpt(&["gpt-6.2-sol", "gpt-6.1-sol"], o(2.0, 0.10, 10.0, 2.5, 5.0), o(4.0, 0.20, 15.0, 5.0, 10.0)),
    gpt(&["gpt-6-sol"], o(2.0, 0.20, 10.0, 2.5, 5.0), o(4.0, 0.40, 15.0, 5.0, 10.0)),
    gpt(&["gpt-6.1-terra"], o(1.0, 0.05, 5.0, 1.25, 2.5), o(2.0, 0.10, 7.5, 2.5, 5.0)),
    gpt(&["gpt-6-luna"], o(0.10, 0.01, 0.50, 0.125, 0.25), o(0.20, 0.02, 0.75, 0.25, 0.50)),
    gpt(&["gpt-5.6-sol"], o(5.0, 0.50, 30.0, 6.25, 12.5), o(10.0, 1.0, 45.0, 12.5, 25.0)),
    gpt(&["gpt-5.6-terra"], o(2.0, 0.20, 12.0, 2.5, 5.0), o(4.0, 0.40, 18.0, 5.0, 10.0)),
    gpt(&["gpt-5.6-luna"], o(0.20, 0.02, 1.20, 0.25, 0.50), o(0.40, 0.04, 1.80, 0.50, 1.0)),
    Builtin {
        ids: &["gpt-5.5"],
        price: ModelPrice {
            base: o3(5.0, 0.50, 30.0),
            long: Some((LONG, o3(10.0, 1.0, 45.0))),
            fast: Some(o3(12.5, 1.25, 75.0)),
            fast_long: None,
        },
    },
    Builtin {
        ids: &["gpt-5.4"],
        price: ModelPrice {
            base: o3(2.5, 0.25, 15.0),
            long: Some((LONG, o3(5.0, 0.50, 22.5))),
            fast: Some(o3(5.0, 0.50, 30.0)),
            fast_long: None,
        },
    },
    Builtin {
        ids: &["gpt-5.3-codex"],
        price: ModelPrice { base: o3(1.75, 0.175, 14.0), long: None, fast: Some(o3(3.5, 0.35, 28.0)), fast_long: None },
    },
    m(&["gpt-5.4-mini"], o3(0.75, 0.075, 4.5)),
    m(&["gpt-5.4-nano"], o3(0.20, 0.02, 1.25)),
    m(&["gpt-5.2"], o3(1.75, 0.175, 14.0)),
    m(&["gpt-5.1"], o3(1.25, 0.125, 10.0)),
    // no discount for cached input
    m(&["gpt-5.5-pro", "gpt-5.4-pro"], o3(30.0, 30.0, 180.0)),
    m(&["gpt-5.2-pro"], o3(21.0, 21.0, 168.0)),
];

/// Google list prices, <https://ai.google.dev/gemini-api/docs/pricing> (read 2026-12-23): input, cached input, output.
/// What is written to the cache is billed as input.
const GOOGLE: &[Builtin] = &[
    m(&["gemini-4-carbon"], o3(4.0, 0.20, 20.0)),
    m(&["gemini-4-neon"], o3(3.0, 0.15, 15.0)),
    m(&["gemini-4-hydrogen", "gemini-helium"], o3(1.5, 0.075, 7.5)),
    m(&["gemini-3.8-flash", "gemini-3.6-flash"], o3(0.75, 0.075, 3.75)),
    m(&["gemini-3.5-flash-lite"], o3(0.30, 0.03, 2.50)),
    m(&["gemini-3.1-flash-lite"], o3(0.25, 0.025, 1.50)),
    Builtin {
        ids: &["gemini-3.1-pro-preview"],
        price: ModelPrice {
            base: o3(2.0, 0.20, 12.0),
            long: Some((200_000, o3(4.0, 0.40, 18.0))),
            fast: None,
            fast_long: None,
        },
    },
    m(&["gemini-3-flash-preview"], o3(0.50, 0.05, 3.0)),
    m(&["gemini-2.5-flash-lite"], o3(0.10, 0.01, 0.40)),
];

/// 2027-01-01 and 2027-01-12, 00:00 UTC (ms).
const JAN_1: i64 = 1_798_761_600_000;
const JAN_12: i64 = 1_799_712_000_000;

/// A Gemini 4 price with cache writes at 1.25 times the input.
const fn written(input: f64, cached: f64, output: f64) -> Price {
    p(input, output, input * 1.25, input * 1.25, cached)
}

/// Changes the same page announces, the earliest first.
const CHANGES: &[(i64, Builtin)] = &[
    (JAN_1, m(&["gemini-3.8-flash", "gemini-3.6-flash"], o3(1.5, 0.15, 7.5))),
    (JAN_12, m(&["gemini-4-carbon"], written(4.0, 0.20, 20.0))),
    (JAN_12, m(&["gemini-4-neon"], written(3.0, 0.15, 15.0))),
    (JAN_12, m(&["gemini-4-hydrogen"], written(1.5, 0.075, 7.5))),
];

fn builtin() -> Vec<(Vec<String>, ModelPrice)> {
    let ids = |b: &Builtin| b.ids.iter().map(|s| s.to_string()).collect();
    [BUILTIN, OPENAI, GOOGLE].into_iter().flatten().map(|b| (ids(b), b.price)).collect()
}

fn with(cfg: &BTreeMap<String, PriceOverride>) -> Pricing {
    let ids = |b: &Builtin| b.ids.iter().map(|s| s.to_string()).collect();
    let changes = CHANGES.iter().map(|(from, b)| (ids(b), *from, b.price)).collect();
    Pricing::new(builtin(), normalize, cfg).changing(changes)
}

/// Built-in prices overlaid with the repository's `[pricing]`.
pub fn of(repo: &Repo) -> Pricing {
    with(&repo.config.pricing)
}

/// Model id without provider prefixes and version suffixes: `us.anthropic.claude-opus-4-1-20250805-v1:0`,
/// `claude-opus-4-5@20251101` and `claude-opus-4-6[1m]` → `claude-opus-4-1`, `claude-opus-4-5`, `claude-opus-4-6`;
/// `gpt-5.4-2026-03-05` → `gpt-5.4`; Antigravity puts the reasoning effort last: `gemini-4-neon-high` → `gemini-4-neon`.
/// A model of another provider (`openai/gpt-5.5` of a router) keeps its name: that provider has prices of its own.
pub fn normalize(model: &str) -> String {
    let mut s = model.trim().to_ascii_lowercase();
    if let Some(i) = s.rfind("anthropic.") {
        s = s[i + "anthropic.".len()..].to_string();
    }
    if let Some(i) = s.find(['[', '@']) {
        s.truncate(i);
    }
    if let Some(c) = s.find(':')
        && let Some(v) = s[..c].rfind("-v")
    {
        s.truncate(v);
    }
    let b = s.as_bytes();
    if b.len() > 9 && b[b.len() - 9] == b'-' && b[b.len() - 8..].iter().all(u8::is_ascii_digit) {
        s.truncate(b.len() - 9);
    }
    if s.starts_with("gemini-") {
        let effort = ["-minimal", "-low", "-medium", "-high", "-xhigh", "-max", "-none"];
        if let Some(e) = effort.iter().find(|e| s.ends_with(*e)) {
            s.truncate(s.len() - e.len());
        }
    }
    if s.starts_with("gpt-") && s.len() > 11 && s.is_ascii() {
        let date = &s.as_bytes()[s.len() - 11..];
        let dated = date.iter().enumerate().all(|(i, c)| match i {
            0 | 5 | 8 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
        if dated {
            s.truncate(s.len() - 11);
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use spruce_vcs_core::usage::{Row, Tokens};

    #[test]
    fn model_ids_normalize() {
        for (raw, id) in [
            ("claude-opus-5-5", "claude-opus-5-5"),
            ("claude-opus-4-5-20251101", "claude-opus-4-5"),
            ("claude-opus-4-5@20251101", "claude-opus-4-5"),
            ("us.anthropic.claude-opus-4-1-20250805-v1:0", "claude-opus-4-1"),
            ("anthropic.claude-opus-5-5", "claude-opus-5-5"),
            ("claude-opus-4-6[1m]", "claude-opus-4-6"),
            ("claude-sonnet-4-20250514", "claude-sonnet-4"),
            ("gpt-5.4-2026-03-05", "gpt-5.4"),
            ("gpt-6.2-astra", "gpt-6.2-astra"),
            ("gemini-4-neon-high", "gemini-4-neon"),
            ("gemini-3.1-flash-lite", "gemini-3.1-flash-lite"),
            ("openai/gpt-5.5", "openai/gpt-5.5"),
        ] {
            assert_eq!(normalize(raw), id, "{raw}");
        }
    }

    #[test]
    fn price_tiers_and_overrides() {
        let pr = with(&BTreeMap::new());
        assert!(pr.model("claude-3-5-sonnet-20241022").is_none(), "no guessing for unlisted models");
        let big = Tokens { input: 150_000, output: 1_000_000, ..Default::default() };
        let small = Tokens { input: 50_000, ..big };
        assert_eq!(pr.tier("claude-haiku-5-5", &json!({}), &big).as_deref(), Some("long"));
        assert_eq!(pr.tier("claude-haiku-5-5", &json!({}), &small), None);
        assert_eq!(pr.tier("claude-opus-5-5", &json!({}), &big), None);
        assert_eq!(pr.tier("claude-opus-5-5", &json!({ "speed": "fast" }), &small).as_deref(), Some("fast"));
        let row = |model: &str, tier: Option<&str>, t: Tokens| Row {
            model: model.into(),
            tier: tier.map(String::from),
            branch: None,
            tokens: t,
            missing: vec![],
        };
        let long = pr.cost(&row("claude-haiku-5-5", Some("long"), big)).unwrap();
        assert!((long - (0.15 * 0.5 + 2.5)).abs() < 1e-9, "{long}");
        let fast = pr.cost(&row("claude-opus-5-5", Some("fast"), small)).unwrap();
        assert!((fast - (0.05 * 8.0 + 40.0)).abs() < 1e-9, "{fast}");

        let mut cfg = BTreeMap::new();
        cfg.insert("my-model".to_string(), PriceOverride { input: Some(2.0), output: Some(8.0), ..Default::default() });
        cfg.insert("half".to_string(), PriceOverride { input: Some(1.0), ..Default::default() });
        let pr = with(&cfg);
        let p = pr.price("my-model-20260101", None).unwrap();
        assert_eq!((p.cache_write, p.cache_write_1h, p.cache_read), (2.5, 4.0, 0.2));
        assert!(pr.price("half", None).is_none(), "an unknown model needs input and output");
    }

    #[test]
    fn openai_and_google_prices() {
        let pr = with(&BTreeMap::new());
        let price = |m: &str, tier: Option<&str>| pr.price_at(m, tier, JAN_1 - 1);
        assert_eq!(price("gpt-6.3-astra", None), Some(p(8.0, 40.0, 10.0, 20.0, 0.40)));
        assert_eq!(price("gpt-6.3-astra", Some("long")), Some(p(16.0, 60.0, 20.0, 40.0, 0.80)));
        assert_eq!(price("gpt-6.3-astra", Some("fast")), Some(p(16.0, 80.0, 20.0, 40.0, 0.80)));
        assert_eq!(price("gpt-6.3-astra", Some("fast+long")), Some(p(32.0, 120.0, 40.0, 80.0, 1.60)));
        assert_eq!(price("gpt-5.5", Some("fast")), Some(p(12.5, 75.0, 12.5, 12.5, 1.25)));
        // what is not listed is not known
        for (model, tier) in [("gpt-5.5", "fast+long"), ("gpt-5.4-mini", "fast"), ("gpt-5-codex", "standard")] {
            assert_eq!(price(model, Some(tier)), None, "{model} {tier}");
        }
        let prompt = |n: u64| Tokens { input: n - 200_000, cache_read: 200_000, ..Default::default() };
        let fast = json!({ "speed": "fast" });
        assert_eq!(pr.tier("gpt-6.3-astra", &json!({}), &prompt(272_000)), None);
        assert_eq!(pr.tier("gpt-6.3-astra", &json!({}), &prompt(272_001)).as_deref(), Some("long"));
        assert_eq!(pr.tier("gpt-6.3-astra", &fast, &prompt(272_001)).as_deref(), Some("fast+long"));
        // announced changes take effect with the time of the request
        assert_eq!(pr.price_at("gemini-3.8-flash", None, JAN_1 - 1), Some(o3(0.75, 0.075, 3.75)));
        assert_eq!(pr.price_at("gemini-3.8-flash", None, JAN_1), Some(o3(1.5, 0.15, 7.5)));
        assert_eq!(pr.price_at("gemini-4-neon-high", None, JAN_12 - 1).unwrap().cache_write, 3.0);
        assert_eq!(pr.price_at("gemini-4-neon-high", None, JAN_12).unwrap().cache_write, 3.75);
        // an override replaces the price of every tier it has no list price for
        let mut cfg = BTreeMap::new();
        cfg.insert("gpt-5.4-mini".to_string(), PriceOverride { input: Some(1.0), ..Default::default() });
        let own = with(&cfg).price("gpt-5.4-mini", Some("fast")).unwrap();
        assert_eq!((own.input, own.output), (1.0, 4.5));
    }
}
