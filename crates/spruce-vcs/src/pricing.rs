//! Model prices of the coding agents spruce integrates with (spruce-vcs-core knows no vendor).

use spruce_vcs_core::Repo;
use spruce_vcs_core::usage::{ModelPrice, Price, Pricing, p};

struct Builtin {
    ids: &'static [&'static str],
    price: ModelPrice,
}

const fn m(ids: &'static [&'static str], base: Price) -> Builtin {
    Builtin { ids, price: ModelPrice { base, long: None, fast: None } }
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
        },
    },
    Builtin {
        ids: &["claude-opus-5"],
        price: ModelPrice {
            base: p(5.0, 25.0, 6.25, 10.0, 0.50),
            long: None,
            fast: Some(p(10.0, 50.0, 12.5, 20.0, 1.0)),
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
        },
    },
    m(&["claude-haiku-4-5"], p(1.0, 5.0, 1.25, 2.0, 0.10)),
];

/// Built-in prices overlaid with the repository's `[pricing]`.
pub fn of(repo: &Repo) -> Pricing {
    let table = BUILTIN.iter().map(|b| (b.ids.iter().map(|s| s.to_string()).collect(), b.price)).collect();
    Pricing::new(table, normalize, &repo.config.pricing)
}

/// Model id without provider prefixes and version suffixes: `us.anthropic.claude-opus-4-1-20250805-v1:0`,
/// `claude-opus-4-5@20251101` and `claude-opus-4-6[1m]` → `claude-opus-4-1`, `claude-opus-4-5`, `claude-opus-4-6`.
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
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use spruce_vcs_core::usage::{PriceOverride, Row, Tokens};
    use std::collections::BTreeMap;

    fn table() -> Vec<(Vec<String>, ModelPrice)> {
        BUILTIN.iter().map(|b| (b.ids.iter().map(|s| s.to_string()).collect(), b.price)).collect()
    }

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
        ] {
            assert_eq!(normalize(raw), id, "{raw}");
        }
    }

    #[test]
    fn price_tiers_and_overrides() {
        let pr = Pricing::new(table(), normalize, &BTreeMap::new());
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
        };
        let long = pr.cost(&row("claude-haiku-5-5", Some("long"), big)).unwrap();
        assert!((long - (0.15 * 0.5 + 2.5)).abs() < 1e-9, "{long}");
        let fast = pr.cost(&row("claude-opus-5-5", Some("fast"), small)).unwrap();
        assert!((fast - (0.05 * 8.0 + 40.0)).abs() < 1e-9, "{fast}");

        let mut cfg = BTreeMap::new();
        cfg.insert("my-model".to_string(), PriceOverride { input: Some(2.0), output: Some(8.0), ..Default::default() });
        cfg.insert("half".to_string(), PriceOverride { input: Some(1.0), ..Default::default() });
        let pr = Pricing::new(table(), normalize, &cfg);
        let p = pr.price("my-model-20260101", None).unwrap();
        assert_eq!((p.cache_write, p.cache_write_1h, p.cache_read), (2.5, 4.0, 0.2));
        assert!(pr.price("half", None).is_none(), "an unknown model needs input and output");
    }
}
