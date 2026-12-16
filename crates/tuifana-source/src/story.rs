//! Deterministic seed-driven telemetry story for the fictional **NordShop** platform.
//!
//! Narrative (1-hour window, e.g. `11:00`–`12:00 UTC`):
//! - Services: `api-gateway`, `checkout`, `payments`, `search`, `inventory`,
//!   `postgres-primary`, `redis-cache`.
//! - Regions / edge POPs: `eu-north-1`, `eu-central-1`, `us-east-1`, `us-west-2`,
//!   `ap-northeast-1`, `sa-east-1`, `ap-southeast-2`.
//! - `11:00–11:22`: calm baseline (~12.4K req/s, checkout p99 ~34 ms, errors < 0.08%).
//! - `11:22`: deploy `checkout v4.18.0` triggers an unindexed cart-lock query on
//!   `postgres-primary`.
//! - `11:24–11:36`: DB connection pool climbs to 98% (with a 3-minute scrape outage gap
//!   at `11:31–11:34`), `checkout` p99 spikes past 150 ms to ~285 ms, 5xx errors jump
//!   to ~4.8%, `eu-north-1` & `eu-central-1` probes degrade to `WRN`/`ERR`.
//! - `11:37`: rollback `checkout v4.17.9`.
//! - `11:38–12:00`: smooth recovery back to baseline, `redis-cache` brief warming phase.

use crate::demo::{DEMO_NOW_MS, DeterministicRng, demo_time_range};
use tuifana_frame::{DataFrame, Field};
use tuifana_model::{Annotation, Panel, TimeRange};

/// Canonical default seed for the NordShop incident story.
pub const DEFAULT_STORY_SEED: u64 = 0xA02D_5409_2025;

/// Seed-deterministic telemetry generator for the fictional NordShop platform.
#[derive(Debug, Clone)]
pub struct ShopStory {
    pub seed: u64,
    pub range: TimeRange,
}

impl Default for ShopStory {
    fn default() -> Self {
        Self::new(DEFAULT_STORY_SEED, demo_time_range())
    }
}

impl ShopStory {
    /// Construct a deterministic story generator for `seed` over `range`.
    #[must_use]
    pub const fn new(seed: u64, range: TimeRange) -> Self {
        Self { seed, range }
    }

    /// Reference "now" timestamp at the end of the story window.
    #[must_use]
    pub const fn now_ms(&self) -> i64 {
        self.range.to_ms
    }

    /// Deploy and rollback annotations anchoring the incident timeline.
    #[must_use]
    pub fn annotations(&self) -> Vec<Annotation> {
        let span = self.range.duration_ms().max(60_000);
        let deploy_t = self.range.from_ms + (span * 22) / 60;
        let rollback_t = self.range.from_ms + (span * 37) / 60;
        vec![
            Annotation {
                time_ms: deploy_t,
                time_end_ms: None,
                title: "deploy checkout v4.18.0".to_owned(),
                text: "Rolled out checkout v4.18.0 (cart lock migration)".to_owned(),
                tags: vec!["deploy".to_owned(), "checkout".to_owned()],
                color: Some("orange".to_owned()),
            },
            Annotation {
                time_ms: rollback_t,
                time_end_ms: None,
                title: "rollback checkout v4.17.9".to_owned(),
                text: "Reverted checkout to v4.17.9 after DB pool saturation".to_owned(),
                tags: vec!["rollback".to_owned(), "checkout".to_owned()],
                color: Some("green".to_owned()),
            },
        ]
    }

    /// Incident envelope in `[0.0, 1.0]` as a function of window fraction `frac in [0, 1]`.
    /// Ramps up right after deploy (`0.37`), peaks around `0.50–0.58`, drops sharply after
    /// rollback (`0.62`), and settles cleanly into recovery.
    fn incident_curve(&self, frac: f64) -> f64 {
        let mut rng = DeterministicRng::new(self.seed ^ 0x1111_2222);
        let shift = rng.next_signed_unit() * 0.015;
        let f = frac - shift;
        if f < 0.37 {
            0.0
        } else if f < 0.45 {
            ((f - 0.37) / 0.08).clamp(0.0, 1.0)
        } else if f < 0.61 {
            1.0 - 0.08 * ((f - 0.53) / 0.08).abs()
        } else if f < 0.72 {
            let decay = (f - 0.61) / 0.11;
            (1.0 - decay).powi(2).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn seed_scale(&self, salt: u64) -> f64 {
        let mut rng = DeterministicRng::new(self.seed ^ salt);
        1.0 + rng.next_signed_unit() * 0.06
    }

    /// Resolve a `story:*` panel target into deterministic `DataFrame`s.
    #[must_use]
    pub fn query_panel(&self, panel: &Panel) -> Vec<DataFrame> {
        let expr = panel
            .targets
            .first()
            .and_then(|t| t.expr.as_deref())
            .unwrap_or("");
        self.query_expr(expr)
    }

    /// Resolve a `story:*` query expression directly.
    #[must_use]
    pub fn query_expr(&self, expr: &str) -> Vec<DataFrame> {
        match expr {
            "story:checkout_latency" => self.checkout_latency_frames(),
            "story:dual_axis_throughput_latency" => self.dual_axis_frames(),
            "story:service_share_stacked" => self.service_share_stacked_frames(),
            "story:error_rate_and_rps" => self.error_rate_and_rps_frames(),
            "story:availability_and_orders" => self.availability_stat_frames(),
            "story:resource_pressure" => self.resource_pressure_gauge_frames(),
            "story:worker_saturation" => self.worker_saturation_bargauge_frames(),
            "story:service_states" => self.service_health_timeline_frames(),
            "story:probe_history" => self.regional_probe_history_frames(),
            "story:service_slo_table" => self.service_slo_table_frames(),
            "story:traffic_by_region" => self.traffic_by_region_pie_frames(),
            "story:requests_by_status" => self.requests_by_service_barchart_frames(),
            "story:latency_heatmap" => self.checkout_latency_heatmap_frames(),
            "story:payload_histogram" => self.payload_histogram_frames(),
            "story:edge_pops" => self.edge_pop_geomap_frames(),
            "story:region_latency_eu" => self.region_repeat_frames("eu-north-1", 0xA1),
            "story:region_latency_us" => self.region_repeat_frames("us-east-1", 0xA2),
            "story:region_latency_ap" => self.region_repeat_frames("ap-northeast-1", 0xA3),
            _ => self.checkout_latency_frames(),
        }
    }

    /// Core checkout & gateway p99 latency with spike, incident surge, and explicit DB gap.
    #[must_use]
    pub fn checkout_latency_frames(&self) -> Vec<DataFrame> {
        let n = 241usize;
        let span = self.range.duration_ms().max(1_000) as f64;
        let mut times = Vec::with_capacity(n);
        let mut checkout = Vec::with_capacity(n);
        let mut gateway = Vec::with_capacity(n);
        let mut payments = Vec::with_capacity(n);
        let mut pg = Vec::with_capacity(n);

        let mut rng = DeterministicRng::new(self.seed ^ 0x1001);
        let s_chk = self.seed_scale(0x2001);

        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            let t = self.range.from_ms + (frac * span).round() as i64;
            times.push(Some(t));

            let inc = self.incident_curve(frac);
            let phase = frac * std::f64::consts::TAU;

            let mut chk_v = (34.0 + 6.0 * (phase * 1.5).sin() + 215.0 * inc) * s_chk
                + rng.next_signed_unit() * (2.5 + 9.0 * inc);
            if i == 134 {
                chk_v = 286.4 * s_chk; // single-sample peak spike
            }
            checkout.push(Some(chk_v.max(8.0)));

            let gw_v = (26.0 + 4.5 * (phase * 2.0).cos() + 104.0 * inc) * s_chk
                + rng.next_signed_unit() * (1.8 + 4.0 * inc);
            gateway.push(Some(gw_v.max(6.0)));

            let pay_v = (41.0 + 5.0 * (phase * 1.2 + 0.7).sin() + 72.0 * inc) * s_chk
                + rng.next_signed_unit() * 2.2;
            payments.push(Some(pay_v.max(10.0)));

            // Explicit 3-minute scrape gap during peak DB contention (indices 124..136)
            if (124..136).contains(&i) {
                pg.push(None);
            } else {
                let pg_v = (12.0 + 3.0 * (phase * 2.5).sin() + 92.0 * inc) * s_chk
                    + rng.next_signed_unit() * 1.5;
                pg.push(Some(pg_v.max(3.0)));
            }
        }

        let mut df = DataFrame::new("checkout_latency");
        df.ref_id = Some("A".to_owned());
        df.meta.executed_query = Some("story:checkout_latency".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number("checkout", checkout));
        df.fields.push(Field::number("api-gateway", gateway));
        df.fields.push(Field::number("payments", payments));
        df.fields.push(Field::number("postgres-primary", pg));
        vec![df]
    }

    /// Dual-axis frame: left axis latency (`ms`) + right axis throughput (`reqps`).
    #[must_use]
    pub fn dual_axis_frames(&self) -> Vec<DataFrame> {
        let n = 121usize;
        let span = self.range.duration_ms().max(1_000) as f64;
        let mut times = Vec::with_capacity(n);
        let mut p99_ms = Vec::with_capacity(n);
        let mut rps = Vec::with_capacity(n);
        let mut rng = DeterministicRng::new(self.seed ^ 0x1002);
        let scale = self.seed_scale(0x2002);

        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            times.push(Some(self.range.from_ms + (frac * span).round() as i64));
            let inc = self.incident_curve(frac);
            let phase = frac * std::f64::consts::TAU;
            let lat = (35.0 + 180.0 * inc + 5.0 * (phase * 2.0).sin()) * scale
                + rng.next_signed_unit() * 3.0;
            // Throughput dips during checkout timeout incident, then rebounds with retry burst
            let rebound = if (0.62..0.74).contains(&frac) {
                1_400.0 * (1.0 - (frac - 0.62) / 0.12)
            } else {
                0.0
            };
            let req = (12_400.0 + 900.0 * phase.sin() - 3_100.0 * inc + rebound) * scale
                + rng.next_signed_unit() * 140.0;
            p99_ms.push(Some(lat.max(10.0)));
            rps.push(Some(req.max(1_000.0)));
        }

        let mut df = DataFrame::new("throughput_vs_latency");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number("checkout_p99", p99_ms));
        df.fields.push(Field::number("total_rps", rps));
        vec![df]
    }

    /// Stacked service traffic share over time for percent-stacked timeseries.
    #[must_use]
    pub fn service_share_stacked_frames(&self) -> Vec<DataFrame> {
        let n = 61usize;
        let span = self.range.duration_ms().max(1_000) as f64;
        let mut times = Vec::with_capacity(n);
        let mut search = Vec::with_capacity(n);
        let mut checkout = Vec::with_capacity(n);
        let mut inventory = Vec::with_capacity(n);
        let mut payments = Vec::with_capacity(n);
        let mut rng = DeterministicRng::new(self.seed ^ 0x1003);

        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            times.push(Some(self.range.from_ms + (frac * span).round() as i64));
            let inc = self.incident_curve(frac);
            search.push(Some((5_200.0 + rng.next_signed_unit() * 180.0).max(500.0)));
            checkout.push(Some(
                (3_100.0 - 900.0 * inc + rng.next_signed_unit() * 120.0).max(400.0),
            ));
            inventory.push(Some((2_400.0 + rng.next_signed_unit() * 100.0).max(300.0)));
            payments.push(Some(
                (1_700.0 - 500.0 * inc + rng.next_signed_unit() * 80.0).max(200.0),
            ));
        }

        let mut df = DataFrame::new("service_traffic_share");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number("search", search));
        df.fields.push(Field::number("checkout", checkout));
        df.fields.push(Field::number("inventory", inventory));
        df.fields.push(Field::number("payments", payments));
        vec![df]
    }

    /// Dual-axis 5xx error rate (%) and orders/min throughput.
    #[must_use]
    pub fn error_rate_and_rps_frames(&self) -> Vec<DataFrame> {
        let n = 121usize;
        let span = self.range.duration_ms().max(1_000) as f64;
        let mut times = Vec::with_capacity(n);
        let mut err_pct = Vec::with_capacity(n);
        let mut orders_min = Vec::with_capacity(n);
        let mut rng = DeterministicRng::new(self.seed ^ 0x1004);
        let scale = self.seed_scale(0x2004);

        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            times.push(Some(self.range.from_ms + (frac * span).round() as i64));
            let inc = self.incident_curve(frac);
            let e = (0.06 + 4.75 * inc) * scale + rng.next_signed_unit() * (0.02 + 0.25 * inc);
            let ord = (420.0 - 165.0 * inc) * scale + rng.next_signed_unit() * 12.0;
            err_pct.push(Some(e.max(0.01)));
            orders_min.push(Some(ord.max(50.0)));
        }

        let mut df = DataFrame::new("errors_and_orders");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number("checkout_5xx_pct", err_pct));
        df.fields.push(Field::number("orders_per_min", orders_min));
        vec![df]
    }

    /// Multi-series stat frames: Checkout Availability, Search Availability, Payments Availability.
    #[must_use]
    pub fn availability_stat_frames(&self) -> Vec<DataFrame> {
        let n = 48usize;
        let span = self.range.duration_ms().max(1_000) as f64;
        let mut times = Vec::with_capacity(n);
        let mut checkout = Vec::with_capacity(n);
        let mut search = Vec::with_capacity(n);
        let mut payments = Vec::with_capacity(n);
        let mut rng = DeterministicRng::new(self.seed ^ 0x1005);

        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            times.push(Some(self.range.from_ms + (frac * span).round() as i64));
            let inc = self.incident_curve(frac);
            checkout.push(Some(
                (99.94 - 4.6 * inc + rng.next_signed_unit() * 0.03).clamp(90.0, 100.0),
            ));
            search.push(Some(
                (99.91 - 0.35 * inc + rng.next_signed_unit() * 0.02).clamp(95.0, 100.0),
            ));
            payments.push(Some(
                (99.85 - 1.8 * inc + rng.next_signed_unit() * 0.04).clamp(92.0, 100.0),
            ));
        }

        let mut df = DataFrame::new("slo_availability");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number("checkout", checkout));
        df.fields.push(Field::number("search", search));
        df.fields.push(Field::number("payments", payments));
        vec![df]
    }

    /// Gauge frames: DB Pool peak, Checkout CPU, Redis Memory.
    #[must_use]
    pub fn resource_pressure_gauge_frames(&self) -> Vec<DataFrame> {
        let s = self.seed_scale(0x2006);
        let mut df = DataFrame::new("cluster_pressure");
        df.ref_id = Some("A".to_owned());
        df.fields
            .push(Field::time("Time", vec![Some(self.range.to_ms)]));
        df.fields.push(Field::number(
            "DB Pool",
            vec![Some((94.0 * s).clamp(70.0, 99.0))],
        ));
        df.fields.push(Field::number(
            "API CPU",
            vec![Some((76.0 * s).clamp(50.0, 95.0))],
        ));
        df.fields.push(Field::number(
            "Redis Mem",
            vec![Some((61.0 * s).clamp(40.0, 88.0))],
        ));
        vec![df]
    }

    /// BarGauge frames: 5 worker & queue pools.
    #[must_use]
    pub fn worker_saturation_bargauge_frames(&self) -> Vec<DataFrame> {
        let s = self.seed_scale(0x2007);
        let mut df = DataFrame::new("pool_saturation");
        df.ref_id = Some("A".to_owned());
        df.fields
            .push(Field::time("Time", vec![Some(self.range.to_ms)]));
        df.fields.push(Field::number(
            "postgres-conn-pool",
            vec![Some((96.2 * s).clamp(75.0, 99.5))],
        ));
        df.fields.push(Field::number(
            "checkout-workers",
            vec![Some((89.4 * s).clamp(70.0, 98.0))],
        ));
        df.fields.push(Field::number(
            "payment-webhooks",
            vec![Some((73.8 * s).clamp(50.0, 92.0))],
        ));
        df.fields.push(Field::number(
            "search-indexer",
            vec![Some((48.5 * s).clamp(25.0, 75.0))],
        ));
        df.fields.push(Field::number(
            "inventory-sync",
            vec![Some((31.2 * s).clamp(15.0, 60.0))],
        ));
        vec![df]
    }

    /// State-timeline frames showing incident progression and recovery across 4 core services.
    #[must_use]
    pub fn service_health_timeline_frames(&self) -> Vec<DataFrame> {
        let n = 30usize;
        let step = self.range.duration_ms() / (n as i64 - 1).max(1);
        let mut times = Vec::with_capacity(n);
        let mut checkout = Vec::with_capacity(n);
        let mut gateway = Vec::with_capacity(n);
        let mut pg = Vec::with_capacity(n);
        let mut redis = Vec::with_capacity(n);

        for i in 0..n {
            times.push(Some(self.range.from_ms + (i as i64) * step));
            checkout.push(Some(if (11..14).contains(&i) {
                "DEGRADED".to_owned()
            } else if (14..19).contains(&i) {
                "DOWN".to_owned()
            } else if (19..21).contains(&i) {
                "DEGRADED".to_owned()
            } else {
                "OK".to_owned()
            }));
            gateway.push(Some(if (12..19).contains(&i) {
                "DEGRADED".to_owned()
            } else {
                "OK".to_owned()
            }));
            pg.push(if (15..18).contains(&i) {
                None
            } else if (11..15).contains(&i) || i == 18 {
                Some("WARN".to_owned())
            } else {
                Some("OK".to_owned())
            });
            redis.push(Some(if (19..24).contains(&i) {
                "WARMING".to_owned()
            } else {
                "OK".to_owned()
            }));
        }

        let mut df = DataFrame::new("service_lifecycle");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::string("checkout", checkout));
        df.fields.push(Field::string("api-gateway", gateway));
        df.fields.push(Field::string("postgres-primary", pg));
        df.fields.push(Field::string("redis-cache", redis));
        vec![df]
    }

    /// Status-history frames across 4 synthetic probe regions.
    #[must_use]
    pub fn regional_probe_history_frames(&self) -> Vec<DataFrame> {
        let n = 16usize;
        let step = self.range.duration_ms() / (n as i64 - 1).max(1);
        let mut times = Vec::with_capacity(n);
        let mut eu_n = Vec::with_capacity(n);
        let mut eu_c = Vec::with_capacity(n);
        let mut us_e = Vec::with_capacity(n);
        let mut ap_ne = Vec::with_capacity(n);

        for i in 0..n {
            times.push(Some(self.range.from_ms + (i as i64) * step));
            eu_n.push(Some(if (7..=9).contains(&i) {
                "ERR".to_owned()
            } else if i == 6 || i == 10 {
                "WRN".to_owned()
            } else {
                "OK".to_owned()
            }));
            eu_c.push(Some(if i == 8 || i == 9 {
                "ERR".to_owned()
            } else if i == 7 {
                "WRN".to_owned()
            } else {
                "OK".to_owned()
            }));
            us_e.push(if i == 8 {
                None
            } else if i == 9 {
                Some("WRN".to_owned())
            } else {
                Some("OK".to_owned())
            });
            ap_ne.push(Some(if i == 9 {
                "WRN".to_owned()
            } else {
                "OK".to_owned()
            }));
        }

        let mut df = DataFrame::new("regional_probes");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::string("eu-north-1", eu_n));
        df.fields.push(Field::string("eu-central-1", eu_c));
        df.fields.push(Field::string("us-east-1", us_e));
        df.fields.push(Field::string("ap-northeast-1", ap_ne));
        vec![df]
    }

    /// Rich SLO triage table across all 7 NordShop services.
    #[must_use]
    pub fn service_slo_table_frames(&self) -> Vec<DataFrame> {
        let s = self.seed_scale(0x2008);
        let mut df = DataFrame::new("nordshop_slo");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::string(
            "Service",
            vec![
                Some("checkout".to_owned()),
                Some("api-gateway".to_owned()),
                Some("payments".to_owned()),
                Some("postgres-primary".to_owned()),
                Some("search".to_owned()),
                Some("inventory".to_owned()),
                Some("redis-cache".to_owned()),
            ],
        ));
        df.fields.push(Field::number(
            "p99",
            vec![
                Some((286.4 * s).round() / 1.0),
                Some(134.8 * s),
                Some(112.5 * s),
                Some(104.2 * s),
                Some(58.4 * s),
                Some(44.1 * s),
                Some(6.8 * s),
            ],
        ));
        df.fields.push(Field::number(
            "Load",
            vec![
                Some((94.0 * s).min(99.0)),
                Some((78.0 * s).min(99.0)),
                Some((74.0 * s).min(99.0)),
                Some((96.0 * s).min(99.0)),
                Some((54.0 * s).min(99.0)),
                Some((39.0 * s).min(99.0)),
                Some((24.0 * s).min(99.0)),
            ],
        ));
        df.fields.push(Field::number(
            "Errors",
            vec![
                Some(4.82 * s),
                Some(1.64 * s),
                Some(0.92 * s),
                Some(0.48 * s),
                Some(0.09 * s),
                Some(0.04 * s),
                Some(0.01 * s),
            ],
        ));
        df.fields.push(Field::string(
            "Trend",
            vec![
                Some("32,35,38,140,248,286,95,38".to_owned()),
                Some("24,26,28,74,118,134,52,27".to_owned()),
                Some("40,42,45,78,104,112,68,44".to_owned()),
                Some("12,13,14,68,94,104,41,14".to_owned()),
                Some("54,56,55,61,58,57,55,54".to_owned()),
                Some("42,44,43,45,46,44,43,42".to_owned()),
                Some("6,7,6,8,11,9,7,6".to_owned()),
            ],
        ));
        vec![df]
    }

    /// PieChart frames: regional request distribution in `reqps`.
    #[must_use]
    pub fn traffic_by_region_pie_frames(&self) -> Vec<DataFrame> {
        let s = self.seed_scale(0x2009);
        let mut df = DataFrame::new("region_traffic");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::string(
            "Region",
            vec![
                Some("eu-north-1".to_owned()),
                Some("eu-central-1".to_owned()),
                Some("us-east-1".to_owned()),
                Some("us-west-2".to_owned()),
                Some("ap-northeast-1".to_owned()),
                Some("sa-east-1".to_owned()),
            ],
        ));
        df.fields.push(Field::number(
            "Requests",
            vec![
                Some((4_680.0 * s).round()),
                Some((3_240.0 * s).round()),
                Some((2_710.0 * s).round()),
                Some((1_190.0 * s).round()),
                Some((840.0 * s).round()),
                Some((410.0 * s).round()),
            ],
        ));
        vec![df]
    }

    /// BarChart frames: HTTP 2xx / 4xx / 5xx per service during the incident window.
    #[must_use]
    pub fn requests_by_service_barchart_frames(&self) -> Vec<DataFrame> {
        let s = self.seed_scale(0x200A);
        let mut df = DataFrame::new("service_status_codes");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::string(
            "Service",
            vec![
                Some("gateway".to_owned()),
                Some("checkout".to_owned()),
                Some("search".to_owned()),
                Some("payments".to_owned()),
                Some("inventory".to_owned()),
            ],
        ));
        df.fields.push(Field::number(
            "2xx",
            vec![
                Some((910.0 * s).round()),
                Some((580.0 * s).round()),
                Some((780.0 * s).round()),
                Some((460.0 * s).round()),
                Some((340.0 * s).round()),
            ],
        ));
        df.fields.push(Field::number(
            "4xx",
            vec![
                Some((72.0 * s).round()),
                Some((118.0 * s).round()),
                Some((44.0 * s).round()),
                Some((64.0 * s).round()),
                Some((22.0 * s).round()),
            ],
        ));
        df.fields.push(Field::number(
            "5xx",
            vec![
                Some((38.0 * s).round()),
                Some((194.0 * s).round()),
                Some((9.0 * s).round()),
                Some((58.0 * s).round()),
                Some((4.0 * s).round()),
            ],
        ));
        vec![df]
    }

    /// Pre-bucketed latency distribution heatmap highlighting the 11:24–11:36 incident band.
    #[must_use]
    pub fn checkout_latency_heatmap_frames(&self) -> Vec<DataFrame> {
        let n = 40usize;
        let step = self.range.duration_ms() / (n as i64 - 1).max(1);
        let bounds = ["15", "30", "50", "80", "120", "180", "250", "350"];
        let mut times = Vec::with_capacity(n);
        let mut cols: Vec<Vec<Option<f64>>> = vec![Vec::with_capacity(n); bounds.len()];
        let s = self.seed_scale(0x200B);

        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            times.push(Some(self.range.from_ms + (i as i64) * step));
            let inc = self.incident_curve(frac);
            let center = 1.6 + 4.3 * inc + 0.35 * (frac * std::f64::consts::TAU).sin();
            for (bi, col) in cols.iter_mut().enumerate() {
                let d = (bi as f64) - center;
                let cnt = (140.0 * s * (-0.5 * (d / (1.05 + 0.45 * inc)).powi(2)).exp()).round();
                col.push(if cnt >= 4.0 { Some(cnt) } else { Some(0.0) });
            }
        }

        let mut df = DataFrame::new("checkout_latency_buckets");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        for (b, values) in bounds.iter().zip(cols) {
            df.fields.push(Field::number(*b, values));
        }
        vec![df]
    }

    /// Raw response payload sizes (bytes) for histogram bucket calculation.
    #[must_use]
    pub fn payload_histogram_frames(&self) -> Vec<DataFrame> {
        let mut rng = DeterministicRng::new(self.seed ^ 0x100C);
        let mut vals = Vec::with_capacity(280);
        for _ in 0..280 {
            let z = rng.next_signed_unit()
                + rng.next_signed_unit()
                + rng.next_signed_unit()
                + rng.next_signed_unit();
            let bytes = (16_384.0 + z * 4_400.0).clamp(1_024.0, 38_912.0);
            vals.push(Some(bytes));
        }
        let mut df = DataFrame::new("checkout_payloads");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::number("payload_bytes", vals));
        vec![df]
    }

    /// Global NordShop edge POP latencies (ms) across 10 locations.
    #[must_use]
    pub fn edge_pop_geomap_frames(&self) -> Vec<DataFrame> {
        let s = self.seed_scale(0x200D);
        let mut df = DataFrame::new("nordshop_edge_pops");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::string(
            "pop",
            vec![
                Some("HEL".to_owned()),
                Some("STO".to_owned()),
                Some("FRA".to_owned()),
                Some("AMS".to_owned()),
                Some("LON".to_owned()),
                Some("IAD".to_owned()),
                Some("SFO".to_owned()),
                Some("GRU".to_owned()),
                Some("TYO".to_owned()),
                Some("SYD".to_owned()),
            ],
        ));
        df.fields.push(Field::number(
            "lat",
            vec![
                Some(60.17),
                Some(59.33),
                Some(50.11),
                Some(52.37),
                Some(51.51),
                Some(38.95),
                Some(37.77),
                Some(-23.55),
                Some(35.68),
                Some(-33.87),
            ],
        ));
        df.fields.push(Field::number(
            "lon",
            vec![
                Some(24.94),
                Some(18.07),
                Some(8.68),
                Some(4.90),
                Some(-0.13),
                Some(-77.45),
                Some(-122.42),
                Some(-46.63),
                Some(139.69),
                Some(151.21),
            ],
        ));
        df.fields.push(Field::number(
            "p95_ms",
            vec![
                Some((182.0 * s).round()), // eu-north-1 impacted by checkout incident!
                Some((168.0 * s).round()),
                Some((134.0 * s).round()),
                Some((96.0 * s).round()),
                Some((62.0 * s).round()),
                Some((48.0 * s).round()),
                Some((54.0 * s).round()),
                Some((88.0 * s).round()),
                Some((71.0 * s).round()),
                Some((41.0 * s).round()),
            ],
        ));
        vec![df]
    }

    fn region_repeat_frames(&self, region: &str, salt: u64) -> Vec<DataFrame> {
        let n = 61usize;
        let span = self.range.duration_ms().max(1_000) as f64;
        let mut times = Vec::with_capacity(n);
        let mut vals = Vec::with_capacity(n);
        let mut rng = DeterministicRng::new(self.seed ^ salt);
        let region_impact = match region {
            "eu-north-1" => 1.0,
            "us-east-1" => 0.45,
            _ => 0.25,
        };
        for i in 0..n {
            let frac = (i as f64) / ((n - 1) as f64);
            times.push(Some(self.range.from_ms + (frac * span).round() as i64));
            let inc = self.incident_curve(frac) * region_impact;
            let v = 28.0 + 160.0 * inc + rng.next_signed_unit() * 4.0;
            vals.push(Some(v.max(8.0)));
        }
        let mut df = DataFrame::new(format!("region_{region}"));
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number(region, vals));
        vec![df]
    }

    /// Canonical reference time (`DEMO_NOW_MS`).
    #[must_use]
    pub const fn default_now_ms() -> i64 {
        DEMO_NOW_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_is_deterministic_per_seed_and_varies_across_seeds() {
        let range = demo_time_range();
        let a1 = ShopStory::new(DEFAULT_STORY_SEED, range);
        let a2 = ShopStory::new(DEFAULT_STORY_SEED, range);
        let b = ShopStory::new(DEFAULT_STORY_SEED + 77, range);

        let f1 = a1.checkout_latency_frames();
        let f2 = a2.checkout_latency_frames();
        let fb = b.checkout_latency_frames();

        assert_eq!(f1, f2, "same seed must produce bit-identical frames");
        assert_ne!(f1, fb, "different seeds must vary deterministically");

        // Incident gap in postgres-primary must stay an explicit null gap!
        let pg = &f1[0].fields[4];
        assert!(pg.as_f64(130).is_none());
        assert!(pg.as_f64(10).is_some());
        assert!(pg.as_f64(220).is_some());
    }
}
