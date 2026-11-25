//! Rate limiter, ported from core/limiter.py.
//!
//! Python uses `limits` (FixedWindowRateLimiter + memory storage). Here we
//! implement the same fixed-window semantics with a global mutex map.
//! Limit strings use the same format: "30/5 minutes", "1000/60 minutes", "10/1 day".

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;

#[derive(Debug, Clone, Copy)]
pub struct Limit {
    pub amount: u64,
    pub window_secs: u64,
}

/// Parse one limit string like "30/5 minutes" (limits.parse_many grammar subset).
pub fn parse_limit(s: &str) -> Option<Limit> {
    let s = s.trim();
    let (count, rest) = s.split_once('/')?;
    let amount: u64 = count.trim().parse().ok()?;
    let rest = rest.trim();
    // grammar: [n] unit ; unit singular/plural accepted
    let mut tokens = rest.split_whitespace();
    let first = tokens.next()?;
    let unit = tokens.next().unwrap_or(first);
    let multiple: u64 = if first == unit {
        1
    } else {
        first.parse().ok()?
    };
    let unit_secs = match unit.trim_end_matches('s') {
        "second" | "sec" => 1,
        "minute" | "min" => 60,
        "hour" => 3600,
        "day" => 86400,
        "week" => 604800,
        "month" => 2592000,
        "year" => 31536000,
        _ => return None,
    };
    Some(Limit {
        amount,
        window_secs: multiple * unit_secs,
    })
}

pub fn parse_many(s: &str) -> Vec<Limit> {
    // `limits.parse_many` separates limits with ';', and a single limit keeps
    // its spaces ("30/5 minutes"), so splitting on whitespace here would break
    // every multi-token limit string.
    s.split(';')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                None
            } else {
                parse_limit(part)
            }
        })
        .collect()
}

struct Entry {
    window_start: u64,
    count: u64,
}

static STORE: Lazy<Mutex<HashMap<(String, String, u64), Entry>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn hit_one(l: &Limit, namespace: &str, key: &str, cost: u64) -> bool {
    let mut store = STORE.lock().unwrap();
    let window = now_secs() / l.window_secs;
    let k = (namespace.to_string(), key.to_string(), window);
    let entry = store.entry(k).or_insert(Entry {
        window_start: window,
        count: 0,
    });
    if entry.window_start != window {
        entry.window_start = window;
        entry.count = 0;
    }
    if entry.count + cost <= l.amount {
        entry.count += cost;
        true
    } else {
        false
    }
}

fn test_one(l: &Limit, namespace: &str, key: &str) -> bool {
    let store = STORE.lock().unwrap();
    let window = now_secs() / l.window_secs;
    let k = (namespace.to_string(), key.to_string(), window);
    match store.get(&k) {
        Some(e) if e.window_start == window => e.count < l.amount,
        _ => true,
    }
}

/// ArcLimiter equivalent: a set of limits + namespace, created at startup
/// from a config string.
#[derive(Debug, Clone)]
pub struct ArcLimiter {
    limits: Vec<Limit>,
    namespace: String,
}

impl ArcLimiter {
    pub fn new(limit_str: &str, namespace: &str) -> Self {
        Self {
            limits: parse_many(limit_str),
            namespace: namespace.to_string(),
        }
    }

    /// Consume one unit (or `cost`); returns true if allowed.
    pub fn hit(&self, key: &str) -> bool {
        self.hit_cost(key, 1)
    }

    pub fn hit_cost(&self, key: &str, cost: u64) -> bool {
        let mut ok = true;
        for l in &self.limits {
            ok &= hit_one(l, &self.namespace, key, cost);
        }
        ok
    }

    /// Check without consuming.
    pub fn test(&self, key: &str) -> bool {
        self.limits
            .iter()
            .all(|l| test_one(l, &self.namespace, key))
    }
}

#[cfg(test)]
mod parse_tests {
    use super::{parse_limit, parse_many};

    #[test]
    fn parses_single_spaced_limit() {
        let l = parse_limit("30/5 minutes").expect("limit must parse");
        assert_eq!(l.amount, 30);
        assert_eq!(l.window_secs, 300);

        let l = parse_limit("10/1 day").expect("limit must parse");
        assert_eq!(l.amount, 10);
        assert_eq!(l.window_secs, 86400);

        let l = parse_limit("1000/60 minutes").expect("limit must parse");
        assert_eq!(l.amount, 1000);
        assert_eq!(l.window_secs, 3600);
    }

    #[test]
    fn parses_many_and_plain_limits() {
        assert_eq!(parse_many("3000/day").len(), 1);

        let limits = parse_many("30/5 minutes");
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].amount, 30);
        assert_eq!(limits[0].window_secs, 300);

        let limits = parse_many("10/second; 100/minute");
        assert_eq!(limits.len(), 2);
        assert_eq!(limits[1].window_secs, 60);
    }
}
