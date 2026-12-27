use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::RwLock;

const CACHE_TTL: Duration = Duration::from_secs(30);
const FETCH_TIMEOUT: Duration = Duration::from_secs(8);
const HALVING_INTERVAL: u64 = 210_000;
const INITIAL_REWARD_SATS: u64 = 5_000_000_000;

pub const POOL_API: &str = "https://public-pool.io:40557/api";
pub const MEMPOOL_API: &str = "https://mempool.space/api";

/// Real miner stats from the Public Pool client API. All zeros until the
/// pool has seen shares from this wallet.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct PoolStats {
    pub hashrate_10m: f64,
    pub hashrate_1h: f64,
    pub best_difficulty: f64,
    pub workers: u64,
    pub accepted_shares: u64,
}

/// Real network data from mempool.space. A field the API did not return is
/// `None` (serialized as `null`), never a made-up zero.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct NetworkStats {
    pub btc_usd: Option<f64>,
    pub block_height: u64,
    pub difficulty: Option<f64>,
    pub last_block_pool: Option<String>,
    pub block_reward_btc: f64,
    pub halving_blocks_left: u64,
    pub halving_days_left: u64,
}

/// Block subsidy at a given height: 50 BTC, halved every 210,000 blocks.
pub fn block_reward_btc(height: u64) -> f64 {
    let halvings = height / HALVING_INTERVAL;
    if halvings >= 64 {
        return 0.0;
    }
    (INITIAL_REWARD_SATS >> halvings) as f64 / 100_000_000.0
}

pub fn parse_pool_stats(v: &Value) -> PoolStats {
    let acc = &v["accounting"];
    // The pool reports a best difficulty in up to three places depending on
    // session state; take the max so it never shows 0 while shares exist.
    let workers_best = v["workers"]
        .as_array()
        .map(|ws| {
            ws.iter()
                .filter_map(|w| w["bestDifficulty"].as_f64())
                .fold(0.0, f64::max)
        })
        .unwrap_or(0.0);
    let best_difficulty = v["bestDifficulty"]
        .as_f64()
        .unwrap_or(0.0)
        .max(acc["bestSubmissionDifficulty"].as_f64().unwrap_or(0.0))
        .max(workers_best);

    PoolStats {
        hashrate_10m: acc["hashRateLast10Minutes"].as_f64().unwrap_or(0.0),
        hashrate_1h: acc["hashRateLastHour"].as_f64().unwrap_or(0.0),
        best_difficulty,
        workers: v["workersCount"].as_u64().unwrap_or(0),
        accepted_shares: acc["totalAcceptedShares"].as_u64().unwrap_or(0),
    }
}

pub fn parse_network_stats(prices: &Value, height: u64, blocks: &Value) -> NetworkStats {
    let tip = &blocks[0];
    let next_halving = (height / HALVING_INTERVAL + 1) * HALVING_INTERVAL;
    let blocks_left = next_halving - height;
    NetworkStats {
        btc_usd: prices["USD"].as_f64(),
        block_height: height,
        difficulty: tip["difficulty"].as_f64(),
        last_block_pool: tip["extras"]["pool"]["name"]
            .as_str()
            .or_else(|| tip["pool"]["name"].as_str())
            .map(str::to_string),
        block_reward_btc: block_reward_btc(height),
        halving_blocks_left: blocks_left,
        // ~10 minutes per block
        halving_days_left: blocks_left * 10 / 1440,
    }
}

/// `None` until the first successful fetch, so the dashboard never shows a
/// default as if it were data.
#[derive(Default)]
struct Cached {
    pool: Option<PoolStats>,
    network: Option<NetworkStats>,
    fetched_at: Option<Instant>,
}

impl Cached {
    /// Keeps the previous value when a fetch failed.
    fn merge(&mut self, pool: Option<PoolStats>, network: Option<NetworkStats>) {
        if pool.is_some() {
            self.pool = pool;
        }
        if network.is_some() {
            self.network = network;
        }
    }
}

/// TTL cache in front of the external APIs so the dashboard can poll
/// aggressively without hammering them.
pub struct StatsCache {
    client: reqwest::Client,
    inner: RwLock<Cached>,
}

impl StatsCache {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(FETCH_TIMEOUT)
            .user_agent(concat!("fullsystem-miner/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("failed to build http client");
        Self {
            client,
            inner: RwLock::new(Cached::default()),
        }
    }

    /// `wallet` is `None` when the miner does not use Public Pool: its API
    /// knows nothing about that miner, so there are no pool stats to show.
    pub async fn get(&self, wallet: Option<&str>) -> (Option<PoolStats>, Option<NetworkStats>) {
        {
            let cached = self.inner.read().await;
            if cached.fetched_at.is_some_and(|t| t.elapsed() < CACHE_TTL) {
                return (cached.pool.clone(), cached.network.clone());
            }
        }

        let (pool, network) = tokio::join!(self.fetch_pool(wallet), self.fetch_network());

        let mut cached = self.inner.write().await;
        cached.merge(pool, network);
        cached.fetched_at = Some(Instant::now());
        (cached.pool.clone(), cached.network.clone())
    }

    async fn fetch_json(&self, url: String) -> Option<Value> {
        match self.client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => resp.json().await.ok(),
            Ok(resp) => {
                tracing::warn!(url, status = %resp.status(), "stats fetch failed");
                None
            }
            Err(e) => {
                tracing::warn!(url, error = %e, "stats fetch failed");
                None
            }
        }
    }

    async fn fetch_pool(&self, wallet: Option<&str>) -> Option<PoolStats> {
        let wallet = wallet?;
        let v = self.fetch_json(format!("{POOL_API}/client/{wallet}")).await?;
        Some(parse_pool_stats(&v))
    }

    async fn fetch_network(&self) -> Option<NetworkStats> {
        let (prices, height, blocks) = tokio::join!(
            self.fetch_json(format!("{MEMPOOL_API}/v1/prices")),
            self.fetch_text(format!("{MEMPOOL_API}/blocks/tip/height")),
            self.fetch_json(format!("{MEMPOOL_API}/v1/blocks")),
        );
        let height: u64 = height?.trim().parse().ok()?;
        Some(parse_network_stats(&prices?, height, &blocks?))
    }

    async fn fetch_text(&self, url: String) -> Option<String> {
        match self.client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => resp.text().await.ok(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Trimmed real response from public-pool.io:40557/api/client/{address}
    fn pool_fixture() -> Value {
        json!({
            "bestDifficulty": 1423190.5,
            "workersCount": 2,
            "accounting": {
                "totalAcceptedShares": 1784,
                "hashRateLast10Minutes": 9_300_000.0,
                "hashRateLastHour": 8_100_000.0
            },
            "workers": []
        })
    }

    #[test]
    fn parses_pool_stats_from_real_shape() {
        let s = parse_pool_stats(&pool_fixture());
        assert_eq!(
            s,
            PoolStats {
                hashrate_10m: 9_300_000.0,
                hashrate_1h: 8_100_000.0,
                best_difficulty: 1_423_190.5,
                workers: 2,
                accepted_shares: 1784,
            }
        );
    }

    #[test]
    fn pool_stats_default_to_zero_on_missing_fields() {
        assert_eq!(parse_pool_stats(&json!({})), PoolStats::default());
    }

    #[test]
    fn best_difficulty_takes_the_max_across_all_sources() {
        // Live sessions sometimes report 0 at the top level while the real
        // best sits in accounting or per-worker data
        let v = json!({
            "bestDifficulty": 0,
            "workersCount": 1,
            "accounting": {"totalAcceptedShares": 117, "bestSubmissionDifficulty": 8500.0},
            "workers": [{"name": "homelab", "bestDifficulty": 12000.5}]
        });
        assert_eq!(parse_pool_stats(&v).best_difficulty, 12000.5);
    }

    #[test]
    fn parses_network_stats_from_real_shapes() {
        let prices = json!({"time": 1783004712, "USD": 61539});
        let blocks = json!([{
            "height": 956368,
            "difficulty": 133869853540305.4,
            "extras": {"pool": {"id": 111, "name": "Foundry USA"}}
        }]);
        let n = parse_network_stats(&prices, 956_368, &blocks);
        assert_eq!(n.btc_usd, Some(61539.0));
        assert_eq!(n.block_height, 956_368);
        assert_eq!(n.difficulty, Some(133869853540305.4));
        assert_eq!(n.last_block_pool.as_deref(), Some("Foundry USA"));
        assert_eq!(n.block_reward_btc, 3.125);
        assert_eq!(n.halving_blocks_left, 1_050_000 - 956_368);
        assert_eq!(n.halving_days_left, (1_050_000 - 956_368) * 10 / 1440);
    }

    #[test]
    fn missing_network_fields_are_absent_not_zero() {
        let n = parse_network_stats(&json!({}), 956_368, &json!([{}]));
        assert_eq!(n.btc_usd, None);
        assert_eq!(n.difficulty, None);
        assert_eq!(n.last_block_pool, None);
    }

    #[test]
    fn block_reward_halves_every_210_000_blocks() {
        assert_eq!(block_reward_btc(0), 50.0);
        assert_eq!(block_reward_btc(209_999), 50.0);
        assert_eq!(block_reward_btc(210_000), 25.0);
        assert_eq!(block_reward_btc(840_000), 3.125);
        assert_eq!(block_reward_btc(1_050_000), 1.5625);
        // 64 halvings shift every satoshi out
        assert_eq!(block_reward_btc(64 * 210_000), 0.0);
    }

    #[test]
    fn halving_countdown_targets_the_next_halving_after_each_one() {
        let n = parse_network_stats(&json!({}), 1_060_000, &json!([{}]));
        assert_eq!(n.block_reward_btc, 1.5625);
        assert_eq!(n.halving_blocks_left, 1_260_000 - 1_060_000);
    }

    #[test]
    fn cache_holds_nothing_until_a_fetch_succeeds() {
        let mut c = Cached::default();
        c.merge(None, None);
        assert_eq!(c.pool, None);
        assert_eq!(c.network, None);
    }

    #[test]
    fn cache_keeps_previous_values_when_a_fetch_fails() {
        let pool = parse_pool_stats(&pool_fixture());
        let mut c = Cached::default();
        c.merge(Some(pool.clone()), None);
        c.merge(None, None);
        assert_eq!(c.pool, Some(pool));
        assert_eq!(c.network, None);
    }
}
