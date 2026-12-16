//! Deterministic demo dashboards and time-series generators.
//!
//! Uses fixed reference timestamps and deterministic analytic + PRNG waveforms
//! so golden tests and `tuifana render` produce identical output on every run.

use serde_json::json;
use tuifana_frame::{DataFrame, Field};
use tuifana_model::{
    Annotation, Dashboard, FieldConfig, FieldConfigSource, FieldCustomConfig, GradientMode,
    GridPos, LegendDisplayMode, LegendOptions, LegendPlacement, Panel, PanelType, QueryTarget,
    RawTimeRange, SpanNulls, ThresholdMode, ThresholdStep, ThresholdsConfig, ThresholdsStyleConfig,
    ThresholdsStyleMode, TimeRange,
};

/// Canonical demo reference time: `2024-12-16T12:00:00Z`.
pub const DEMO_NOW_MS: i64 = 1_734_350_400_000;

/// Default demo time window: 1 hour ending at `DEMO_NOW_MS` (`11:00`–`12:00 UTC`).
#[must_use]
pub const fn demo_time_range() -> TimeRange {
    TimeRange::new(DEMO_NOW_MS - 3_600_000, DEMO_NOW_MS)
}

/// Deterministic 64-bit SplitMix PRNG for reproducible synthetic jitter.
#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[-1.0, 1.0]`.
    pub fn next_signed_unit(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        let unit = (bits as f64) / ((1_u64 << 53) as f64);
        unit * 2.0 - 1.0
    }
}

/// Build the primary showcase timeseries panel ("API Request Latency").
#[must_use]
pub fn demo_timeseries_panel() -> Panel {
    let mut panel = Panel::new(1, "API Request Latency", PanelType::Timeseries);
    panel.grid_pos = GridPos {
        x: 0,
        y: 0,
        w: 24,
        h: 10,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:api_latency_ms".to_owned()),
        legend_format: Some("{{service}}".to_owned()),
        interval: Some("15s".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:api_latency_ms"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("ms".to_owned()),
            decimals: Some(1),
            min: Some(0.0),
            max: None,
            thresholds: ThresholdsConfig {
                mode: ThresholdMode::Absolute,
                steps: vec![
                    ThresholdStep {
                        value: None,
                        color: "green".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(80.0),
                        color: "yellow".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(120.0),
                        color: "red".to_owned(),
                    },
                ],
            },
            custom: FieldCustomConfig {
                fill_opacity: Some(18),
                gradient_mode: GradientMode::Opacity,
                span_nulls: SpanNulls::Never,
                thresholds_style: ThresholdsStyleConfig {
                    mode: ThresholdsStyleMode::Dashed,
                },
                ..FieldCustomConfig::default()
            },
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    let legend = LegendOptions {
        show_legend: true,
        display_mode: LegendDisplayMode::List,
        placement: LegendPlacement::Bottom,
        calcs: vec!["lastNotNull".to_owned(), "max".to_owned()],
    };
    panel.options = json!({ "legend": legend });
    panel
}

/// Generate deterministic frames for the showcase timeseries panel across `range`.
///
/// Includes:
/// - `api-gateway`: smooth wave + sharp transient spike to ~134 ms (proves min-max preservation)
/// - `auth-service`: steady mid-band latency (~35-58 ms)
/// - `billing-worker`: lower latency with an explicit 6-minute outage gap (proves gaps stay gaps)
#[must_use]
pub fn demo_timeseries_frames(range: TimeRange) -> Vec<DataFrame> {
    let sample_count: usize = 241; // 15s step over 1h
    let span_ms = range.duration_ms().max(1_000);
    let mut times = Vec::with_capacity(sample_count);
    let mut gw = Vec::with_capacity(sample_count);
    let mut auth = Vec::with_capacity(sample_count);
    let mut billing = Vec::with_capacity(sample_count);

    let mut rng = DeterministicRng::new(0x701F_A4A0_0001);

    for i in 0..sample_count {
        let frac = (i as f64) / ((sample_count - 1) as f64);
        let t = range.from_ms + (frac * (span_ms as f64)).round() as i64;
        times.push(Some(t));

        let phase = frac * std::f64::consts::TAU;

        // api-gateway: diurnal swell + crisp spike around t = 62% of window
        let mut gw_val = 48.0 + 18.0 * (phase * 1.5).sin() + 6.0 * (phase * 4.0).cos();
        gw_val += rng.next_signed_unit() * 2.8;
        if i == 149 {
            gw_val = 134.6; // sharp single-sample spike above crit threshold!
        } else if i == 148 || i == 150 {
            gw_val = 96.2;
        }
        gw.push(Some(gw_val.max(4.0)));

        // auth-service: moderate oscillation
        let auth_val = 32.0
            + 11.0 * (phase * 2.0 + 0.8).sin()
            + 4.0 * (phase * 5.0).sin()
            + rng.next_signed_unit() * 1.8;
        auth.push(Some(auth_val.max(5.0)));

        // billing-worker: explicit gap from indices 88..112 (~6 minutes of missing telemetry)
        if (88..112).contains(&i) {
            billing.push(None);
        } else {
            let bill_val = 19.0 + 7.5 * (phase * 1.2 + 2.1).cos() + rng.next_signed_unit() * 1.4;
            billing.push(Some(bill_val.max(3.0)));
        }
    }

    let mut frame = DataFrame::new("api_latency");
    frame.ref_id = Some("A".to_owned());
    frame.meta.executed_query = Some("demo:api_latency_ms".to_owned());
    frame.fields.push(Field::time("Time", times));
    frame.fields.push(Field::number("api-gateway", gw));
    frame.fields.push(Field::number("auth-service", auth));
    frame.fields.push(Field::number("billing-worker", billing));
    vec![frame]
}

/// Deterministic annotation for the demo dashboard (deployment marker at 11:25 UTC).
#[must_use]
pub fn demo_annotations(range: TimeRange) -> Vec<Annotation> {
    let deploy_t = range.from_ms + (range.duration_ms() * 5) / 12;
    vec![Annotation {
        time_ms: deploy_t,
        time_end_ms: None,
        title: "deploy v2.14".to_owned(),
        text: "Rolled out api-gateway v2.14.0".to_owned(),
        tags: vec!["deploy".to_owned()],
        color: None,
    }]
}

/// Build a demo section row panel.
#[must_use]
pub fn demo_row_panel(id: u32, title: &str, y: u16) -> Panel {
    let mut panel = Panel::new(id, title, PanelType::Row);
    panel.grid_pos = GridPos {
        x: 0,
        y,
        w: 24,
        h: 1,
    };
    panel
}

/// Build the demo multi-series `stat` panel.
#[must_use]
pub fn demo_stat_panel() -> Panel {
    let mut panel = Panel::new(2, "Service Availability", PanelType::Stat);
    panel.grid_pos = GridPos {
        x: 0,
        y: 11,
        w: 12,
        h: 6,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:availability_pct".to_owned()),
        legend_format: None,
        interval: Some("1m".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:availability_pct"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("percent".to_owned()),
            decimals: Some(2),
            thresholds: ThresholdsConfig {
                mode: ThresholdMode::Absolute,
                steps: vec![
                    ThresholdStep {
                        value: None,
                        color: "red".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(98.0),
                        color: "yellow".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(99.5),
                        color: "green".to_owned(),
                    },
                ],
            },
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({
        "colorMode": "value",
        "graphMode": "area",
        "showPercentChange": true,
        "reduceOptions": { "calcs": ["lastNotNull"] }
    });
    panel
}

/// Deterministic frames for the demo `stat` panel (2 series: Checkout & Search).
#[must_use]
pub fn demo_stat_frames(range: TimeRange) -> Vec<DataFrame> {
    let n = 48usize;
    let step = range.duration_ms() / (n as i64 - 1).max(1);
    let mut times = Vec::with_capacity(n);
    let mut checkout = Vec::with_capacity(n);
    let mut search = Vec::with_capacity(n);
    for i in 0..n {
        times.push(Some(range.from_ms + (i as i64) * step));
        let f = (i as f64) / ((n - 1) as f64);
        checkout.push(Some(99.2 + 0.65 * f + 0.08 * (f * 9.0).sin()));
        search.push(Some(99.6 - 1.15 * f - 0.12 * (f * 6.0).cos()));
    }
    let mut df = DataFrame::new("availability");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::time("Time", times));
    df.fields.push(Field::number("checkout", checkout));
    df.fields.push(Field::number("search", search));
    vec![df]
}

/// Build the demo multi-series `gauge` panel.
#[must_use]
pub fn demo_gauge_panel() -> Panel {
    let mut panel = Panel::new(3, "Cluster Resource Pressure", PanelType::Gauge);
    panel.grid_pos = GridPos {
        x: 12,
        y: 11,
        w: 12,
        h: 6,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:resource_pressure".to_owned()),
        legend_format: None,
        interval: Some("1m".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:resource_pressure"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("percent".to_owned()),
            decimals: Some(0),
            min: Some(0.0),
            max: Some(100.0),
            thresholds: ThresholdsConfig {
                mode: ThresholdMode::Absolute,
                steps: vec![
                    ThresholdStep {
                        value: None,
                        color: "green".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(70.0),
                        color: "yellow".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(85.0),
                        color: "red".to_owned(),
                    },
                ],
            },
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({
        "showThresholdMarkers": true,
        "showThresholdLabels": true,
        "reduceOptions": { "calcs": ["lastNotNull"] }
    });
    panel
}

/// Deterministic frames for the demo `gauge` panel (CPU 64%, Memory 78%, Disk 91%).
#[must_use]
pub fn demo_gauge_frames(range: TimeRange) -> Vec<DataFrame> {
    let mut df = DataFrame::new("pressure");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::time("Time", vec![Some(range.to_ms)]));
    df.fields.push(Field::number("CPU", vec![Some(64.0)]));
    df.fields.push(Field::number("Memory", vec![Some(78.0)]));
    df.fields.push(Field::number("Disk", vec![Some(91.0)]));
    vec![df]
}

/// Build the demo `bargauge` panel (horizontal LCD mode with thresholds).
#[must_use]
pub fn demo_bargauge_panel() -> Panel {
    let mut panel = Panel::new(4, "Worker Pool Saturation", PanelType::BarGauge);
    panel.grid_pos = GridPos {
        x: 0,
        y: 17,
        w: 12,
        h: 7,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:worker_saturation".to_owned()),
        legend_format: None,
        interval: Some("1m".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:worker_saturation"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("percent".to_owned()),
            decimals: Some(1),
            min: Some(0.0),
            max: Some(100.0),
            thresholds: ThresholdsConfig {
                mode: ThresholdMode::Absolute,
                steps: vec![
                    ThresholdStep {
                        value: None,
                        color: "green".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(65.0),
                        color: "yellow".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(85.0),
                        color: "red".to_owned(),
                    },
                ],
            },
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({
        "displayMode": "gradient",
        "orientation": "horizontal",
        "reduceOptions": { "calcs": ["lastNotNull"] }
    });
    panel
}

/// Deterministic frames for `bargauge` (4 worker pools across ok/warn/crit).
#[must_use]
pub fn demo_bargauge_frames(range: TimeRange) -> Vec<DataFrame> {
    let mut df = DataFrame::new("workers");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::time("Time", vec![Some(range.to_ms)]));
    df.fields
        .push(Field::number("checkout-workers", vec![Some(92.4)]));
    df.fields
        .push(Field::number("payment-queue", vec![Some(74.8)]));
    df.fields
        .push(Field::number("search-indexer", vec![Some(53.2)]));
    df.fields
        .push(Field::number("email-dispatch", vec![Some(28.5)]));
    vec![df]
}

/// Build the demo `state-timeline` panel (service health transitions with gap).
#[must_use]
pub fn demo_state_timeline_panel() -> Panel {
    let mut panel = Panel::new(5, "Service Health Timeline", PanelType::StateTimeline);
    panel.grid_pos = GridPos {
        x: 12,
        y: 17,
        w: 12,
        h: 7,
    };
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            mappings: vec![tuifana_model::ValueMapping::Value {
                options: [
                    ("OK", "green"),
                    ("WARN", "yellow"),
                    ("DEGRADED", "yellow"),
                    ("DOWN", "red"),
                    ("WARMING", "blue"),
                ]
                .into_iter()
                .map(|(k, c)| {
                    (
                        k.to_owned(),
                        tuifana_model::MappingResult {
                            text: None,
                            color: Some(c.to_owned()),
                            index: None,
                        },
                    )
                })
                .collect(),
            }],
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:service_states".to_owned()),
        legend_format: None,
        interval: Some("2m".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:service_states"}),
    }];
    panel
}

/// Deterministic frames for `state-timeline` (3 services with OK, DEGRADED, DOWN, and an outage gap).
#[must_use]
pub fn demo_state_timeline_frames(range: TimeRange) -> Vec<DataFrame> {
    let n = 25usize;
    let step = range.duration_ms() / (n as i64 - 1).max(1);
    let mut times = Vec::with_capacity(n);
    let mut api = Vec::with_capacity(n);
    let mut db = Vec::with_capacity(n);
    let mut cache = Vec::with_capacity(n);

    for i in 0..n {
        times.push(Some(range.from_ms + (i as i64) * step));
        api.push(Some(if (10..15).contains(&i) {
            "DEGRADED".to_owned()
        } else if (15..18).contains(&i) {
            "DOWN".to_owned()
        } else {
            "OK".to_owned()
        }));
        db.push(if (12..16).contains(&i) {
            None
        } else if (8..12).contains(&i) {
            Some("WARN".to_owned())
        } else {
            Some("OK".to_owned())
        });
        cache.push(Some(if i >= 18 {
            "WARMING".to_owned()
        } else {
            "OK".to_owned()
        }));
    }

    let mut df = DataFrame::new("service_states");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::time("Time", times));
    df.fields.push(Field::string("api-gateway", api));
    df.fields.push(Field::string("postgres-primary", db));
    df.fields.push(Field::string("redis-cluster", cache));
    vec![df]
}

/// Build the demo `status-history` panel (discrete probe check grid across time).
#[must_use]
pub fn demo_status_history_panel() -> Panel {
    let mut panel = Panel::new(6, "Endpoint Probe History", PanelType::StatusHistory);
    panel.grid_pos = GridPos {
        x: 0,
        y: 25,
        w: 12,
        h: 7,
    };
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            mappings: vec![tuifana_model::ValueMapping::Value {
                options: [("OK", "green"), ("WRN", "yellow"), ("ERR", "red")]
                    .into_iter()
                    .map(|(k, c)| {
                        (
                            k.to_owned(),
                            tuifana_model::MappingResult {
                                text: None,
                                color: Some(c.to_owned()),
                                index: None,
                            },
                        )
                    })
                    .collect(),
            }],
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:probe_history".to_owned()),
        legend_format: None,
        interval: Some("4m".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:probe_history"}),
    }];
    panel
}

/// Deterministic frames for `status-history` (3 regions with 200/503/429 & gaps).
#[must_use]
pub fn demo_status_history_frames(range: TimeRange) -> Vec<DataFrame> {
    let n = 16usize;
    let step = range.duration_ms() / (n as i64 - 1).max(1);
    let mut times = Vec::with_capacity(n);
    let mut eu = Vec::with_capacity(n);
    let mut us = Vec::with_capacity(n);
    let mut ap = Vec::with_capacity(n);

    for i in 0..n {
        times.push(Some(range.from_ms + (i as i64) * step));
        eu.push(Some(if i == 9 || i == 10 {
            "ERR".to_owned()
        } else if i == 8 {
            "WRN".to_owned()
        } else {
            "OK".to_owned()
        }));
        us.push(if i == 6 || i == 7 {
            None
        } else {
            Some("OK".to_owned())
        });
        ap.push(Some(if i == 11 {
            "WRN".to_owned()
        } else {
            "OK".to_owned()
        }));
    }

    let mut df = DataFrame::new("probes");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::time("Time", times));
    df.fields.push(Field::string("eu-north-1", eu));
    df.fields.push(Field::string("us-east-1", us));
    df.fields.push(Field::string("ap-northeast-1", ap));
    vec![df]
}

/// Build the demo `table` panel showcasing cell modes (color-text, color-background, gauge, sparkline) and footer calcs.
#[must_use]
pub fn demo_table_panel() -> Panel {
    let mut panel = Panel::new(7, "Service SLO Breakdown", PanelType::Table);
    panel.grid_pos = GridPos {
        x: 12,
        y: 25,
        w: 12,
        h: 7,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:service_slo_table".to_owned()),
        legend_format: None,
        interval: None,
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:service_slo_table"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig::default(),
        overrides: vec![
            tuifana_model::FieldOverride {
                matcher: tuifana_model::MatcherConfig {
                    id: "byName".to_owned(),
                    options: json!("p99"),
                },
                properties: vec![
                    tuifana_model::OverrideProperty {
                        id: "unit".to_owned(),
                        value: json!("ms"),
                    },
                    tuifana_model::OverrideProperty {
                        id: "decimals".to_owned(),
                        value: json!(1),
                    },
                    tuifana_model::OverrideProperty {
                        id: "custom.cellOptions".to_owned(),
                        value: json!({"type": "color-text"}),
                    },
                    tuifana_model::OverrideProperty {
                        id: "thresholds".to_owned(),
                        value: json!({
                            "mode": "absolute",
                            "steps": [
                                {"value": null, "color": "green"},
                                {"value": 80.0, "color": "yellow"},
                                {"value": 120.0, "color": "red"}
                            ]
                        }),
                    },
                ],
            },
            tuifana_model::FieldOverride {
                matcher: tuifana_model::MatcherConfig {
                    id: "byName".to_owned(),
                    options: json!("Load"),
                },
                properties: vec![
                    tuifana_model::OverrideProperty {
                        id: "unit".to_owned(),
                        value: json!("percent"),
                    },
                    tuifana_model::OverrideProperty {
                        id: "decimals".to_owned(),
                        value: json!(0),
                    },
                    tuifana_model::OverrideProperty {
                        id: "custom.cellOptions".to_owned(),
                        value: json!({"type": "gauge"}),
                    },
                    tuifana_model::OverrideProperty {
                        id: "thresholds".to_owned(),
                        value: json!({
                            "mode": "absolute",
                            "steps": [
                                {"value": null, "color": "green"},
                                {"value": 70.0, "color": "yellow"},
                                {"value": 85.0, "color": "red"}
                            ]
                        }),
                    },
                ],
            },
            tuifana_model::FieldOverride {
                matcher: tuifana_model::MatcherConfig {
                    id: "byName".to_owned(),
                    options: json!("Errors"),
                },
                properties: vec![
                    tuifana_model::OverrideProperty {
                        id: "unit".to_owned(),
                        value: json!("percent"),
                    },
                    tuifana_model::OverrideProperty {
                        id: "decimals".to_owned(),
                        value: json!(2),
                    },
                    tuifana_model::OverrideProperty {
                        id: "custom.cellOptions".to_owned(),
                        value: json!({"type": "color-background"}),
                    },
                    tuifana_model::OverrideProperty {
                        id: "thresholds".to_owned(),
                        value: json!({
                            "mode": "absolute",
                            "steps": [
                                {"value": null, "color": "green"},
                                {"value": 0.5, "color": "yellow"},
                                {"value": 1.5, "color": "red"}
                            ]
                        }),
                    },
                ],
            },
            tuifana_model::FieldOverride {
                matcher: tuifana_model::MatcherConfig {
                    id: "byName".to_owned(),
                    options: json!("Trend"),
                },
                properties: vec![tuifana_model::OverrideProperty {
                    id: "custom.cellOptions".to_owned(),
                    value: json!({"type": "sparkline"}),
                }],
            },
        ],
    };
    panel.options = json!({
        "footer": { "show": true, "reducer": ["mean"] },
        "sortBy": [{ "displayName": "p99", "desc": true }]
    });
    panel
}

/// Deterministic table frame for `demo_table_panel`.
#[must_use]
pub fn demo_table_frames() -> Vec<DataFrame> {
    let mut df = DataFrame::new("slo_table");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::string(
        "Service",
        vec![
            Some("checkout".to_owned()),
            Some("api-gateway".to_owned()),
            Some("auth".to_owned()),
            Some("search".to_owned()),
            Some("billing".to_owned()),
        ],
    ));
    df.fields.push(Field::number(
        "p99",
        vec![Some(142.3), Some(91.4), Some(48.2), Some(63.8), Some(31.5)],
    ));
    df.fields.push(Field::number(
        "Load",
        vec![Some(91.0), Some(74.0), Some(42.0), Some(66.0), Some(28.0)],
    ));
    df.fields.push(Field::number(
        "Errors",
        vec![Some(2.14), Some(0.62), Some(0.08), Some(0.31), Some(0.02)],
    ));
    df.fields.push(Field::string(
        "Trend",
        vec![
            Some("20,35,48,92,142,110,88".to_owned()),
            Some("40,44,52,80,91,72,58".to_owned()),
            Some("45,48,46,49,48,47,48".to_owned()),
            Some("30,38,44,55,60,64,63".to_owned()),
            Some("32,31,30,33,31,32,31".to_owned()),
        ],
    ));
    vec![df]
}

/// Build the demo `piechart` panel (donut showing request distribution by region).
#[must_use]
pub fn demo_piechart_panel() -> Panel {
    let mut panel = Panel::new(8, "Traffic Share by Region", PanelType::PieChart);
    panel.grid_pos = GridPos {
        x: 0,
        y: 32,
        w: 12,
        h: 8,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:region_traffic".to_owned()),
        legend_format: None,
        interval: None,
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:region_traffic"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("reqps".to_owned()),
            decimals: None,
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({
        "pieType": "donut",
        "reduceOptions": { "values": true, "calcs": ["lastNotNull"] }
    });
    panel
}

/// Deterministic frames for `piechart` (5 regions).
#[must_use]
pub fn demo_piechart_frames() -> Vec<DataFrame> {
    let mut df = DataFrame::new("regions");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::string(
        "Region",
        vec![
            Some("eu-north-1".to_owned()),
            Some("us-east-1".to_owned()),
            Some("eu-central-1".to_owned()),
            Some("ap-northeast-1".to_owned()),
            Some("sa-east-1".to_owned()),
        ],
    ));
    df.fields.push(Field::number(
        "Requests",
        vec![
            Some(4820.0),
            Some(3940.0),
            Some(2180.0),
            Some(1460.0),
            Some(600.0),
        ],
    ));
    vec![df]
}

/// Build the demo `barchart` panel (grouped HTTP status breakdown by service).
#[must_use]
pub fn demo_barchart_panel() -> Panel {
    let mut panel = Panel::new(9, "Requests by Service & Status", PanelType::BarChart);
    panel.grid_pos = GridPos {
        x: 12,
        y: 32,
        w: 12,
        h: 8,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:requests_by_service".to_owned()),
        legend_format: None,
        interval: None,
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:requests_by_service"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("reqps".to_owned()),
            decimals: None,
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({
        "orientation": "vertical",
        "stacking": "normal",
        "legend": { "showLegend": true, "displayMode": "list", "placement": "bottom" }
    });
    panel
}

/// Deterministic frames for `barchart` (5 services x 3 status buckets).
#[must_use]
pub fn demo_barchart_frames() -> Vec<DataFrame> {
    let mut df = DataFrame::new("req_by_service");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::string(
        "Service",
        vec![
            Some("api".to_owned()),
            Some("checkout".to_owned()),
            Some("search".to_owned()),
            Some("auth".to_owned()),
            Some("billing".to_owned()),
        ],
    ));
    df.fields.push(Field::number(
        "2xx",
        vec![
            Some(840.0),
            Some(620.0),
            Some(710.0),
            Some(490.0),
            Some(280.0),
        ],
    ));
    df.fields.push(Field::number(
        "4xx",
        vec![Some(95.0), Some(110.0), Some(65.0), Some(80.0), Some(30.0)],
    ));
    df.fields.push(Field::number(
        "5xx",
        vec![Some(25.0), Some(140.0), Some(18.0), Some(12.0), Some(5.0)],
    ));
    vec![df]
}

/// Build the demo `text` panel (markdown runbook notes).
#[must_use]
pub fn demo_text_panel() -> Panel {
    let mut panel = Panel::new(10, "On-Call Runbook Notes", PanelType::Text);
    panel.grid_pos = GridPos {
        x: 0,
        y: 41,
        w: 8,
        h: 8,
    };
    panel.options = json!({
        "mode": "markdown",
        "content": "# Incident Playbook\n\n## Checkout Latency Spike\n- Inspect **api-gateway** spike past `120 ms`.\n- Check `postgres-primary` gap at **11:30 UTC**.\n- Verify deploy `v2.14.0` rollout annotations.\n\n> Read-only viewer: TUIFANA never mutates Grafana."
    });
    panel
}

/// Build the demo `heatmap` panel (pre-bucketed request latency heatmap).
#[must_use]
pub fn demo_heatmap_panel() -> Panel {
    let mut panel = Panel::new(11, "Latency Distribution Heatmap", PanelType::Heatmap);
    panel.grid_pos = GridPos {
        x: 8,
        y: 41,
        w: 8,
        h: 8,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:latency_heatmap".to_owned()),
        legend_format: None,
        interval: Some("2m".to_owned()),
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:latency_heatmap"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("ms".to_owned()),
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({ "calculate": false });
    panel
}

/// Deterministic pre-bucketed latency heatmap frames (bimodal wave + incident hot band).
#[must_use]
pub fn demo_heatmap_frames(range: TimeRange) -> Vec<DataFrame> {
    let n = 36usize;
    let step = range.duration_ms() / (n as i64 - 1).max(1);
    let bucket_bounds = ["10", "20", "35", "50", "75", "100", "150", "200"];
    let mut times = Vec::with_capacity(n);
    let mut cols: Vec<Vec<Option<f64>>> = vec![Vec::with_capacity(n); bucket_bounds.len()];

    for i in 0..n {
        times.push(Some(range.from_ms + (i as i64) * step));
        let frac = (i as f64) / ((n - 1) as f64);
        // Center shifts upward during the 11:28–11:40 incident spike
        let incident = (-((frac - 0.60) / 0.10).powi(2)).exp();
        let center = 2.0 + 3.2 * incident + 0.6 * (frac * std::f64::consts::TAU).sin();
        for (bi, col) in cols.iter_mut().enumerate() {
            let d = (bi as f64) - center;
            let count = (120.0 * (-0.5 * (d / 1.15).powi(2)).exp()).round();
            col.push(if count >= 4.0 { Some(count) } else { Some(0.0) });
        }
    }

    let mut df = DataFrame::new("latency_heatmap");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::time("Time", times));
    for (bound, values) in bucket_bounds.iter().zip(cols) {
        df.fields.push(Field::number(*bound, values));
    }
    vec![df]
}

/// Build the demo `histogram` panel (computed response payload size distribution).
#[must_use]
pub fn demo_histogram_panel() -> Panel {
    let mut panel = Panel::new(12, "Payload Size Histogram", PanelType::Histogram);
    panel.grid_pos = GridPos {
        x: 16,
        y: 41,
        w: 8,
        h: 8,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:payload_bytes".to_owned()),
        legend_format: None,
        interval: None,
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:payload_bytes"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("bytes".to_owned()),
            decimals: Some(0),
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({ "bucketCount": 10 });
    panel
}

/// Deterministic raw payload size samples for `histogram` (log-normal-like bell curve).
#[must_use]
pub fn demo_histogram_frames() -> Vec<DataFrame> {
    let mut rng = DeterministicRng::new(0x701F_A4A0_1212);
    let mut vals = Vec::with_capacity(240);
    for _ in 0..240 {
        // Sum 4 uniforms (Irwin-Hall bell curve) centered around ~12 KiB
        let sum = rng.next_signed_unit()
            + rng.next_signed_unit()
            + rng.next_signed_unit()
            + rng.next_signed_unit();
        let bytes = (12_288.0 + sum * 3_200.0).clamp(1_024.0, 28_672.0);
        vals.push(Some(bytes));
    }
    let mut df = DataFrame::new("payloads");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::number("response_bytes", vals));
    vec![df]
}

/// Build the demo `geomap` panel (global edge POP latency with clustering).
#[must_use]
pub fn demo_geomap_panel() -> Panel {
    let mut panel = Panel::new(13, "Global Edge POP Latency", PanelType::Geomap);
    panel.grid_pos = GridPos {
        x: 0,
        y: 49,
        w: 24,
        h: 10,
    };
    panel.targets = vec![QueryTarget {
        ref_id: "A".to_owned(),
        datasource: None,
        expr: Some("demo:edge_pop_geo".to_owned()),
        legend_format: None,
        interval: None,
        hide: false,
        raw: json!({"refId": "A", "expr": "demo:edge_pop_geo"}),
    }];
    panel.field_config = FieldConfigSource {
        defaults: FieldConfig {
            unit: Some("ms".to_owned()),
            decimals: Some(0),
            thresholds: ThresholdsConfig {
                mode: ThresholdMode::Absolute,
                steps: vec![
                    ThresholdStep {
                        value: None,
                        color: "green".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(65.0),
                        color: "yellow".to_owned(),
                    },
                    ThresholdStep {
                        value: Some(110.0),
                        color: "red".to_owned(),
                    },
                ],
            },
            ..FieldConfig::default()
        },
        overrides: Vec::new(),
    };
    panel.options = json!({
        "view": { "lat": 20.0, "lon": 12.0, "zoom": 1.0 }
    });
    panel
}

/// Deterministic geo marker frame for `geomap` (9 global edge POPs including a tight EU cluster).
#[must_use]
pub fn demo_geomap_frames() -> Vec<DataFrame> {
    let mut df = DataFrame::new("edge_pops");
    df.ref_id = Some("A".to_owned());
    df.fields.push(Field::string(
        "pop",
        vec![
            Some("HEL".to_owned()),
            Some("STO".to_owned()),
            Some("FRA".to_owned()),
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
            Some(18.0),
            Some(22.0),
            Some(84.0),
            Some(31.0),
            Some(44.0),
            Some(52.0),
            Some(128.0),
            Some(76.0),
            Some(38.0),
        ],
    ));
    vec![df]
}

/// Construct the deterministic demo dashboard.
#[must_use]
pub fn demo_dashboard() -> Dashboard {
    let range = demo_time_range();
    let mut ts = demo_timeseries_panel();
    ts.grid_pos = GridPos {
        x: 0,
        y: 1,
        w: 24,
        h: 10,
    };
    Dashboard {
        uid: "demo-overview".to_owned(),
        title: "Polar Night Telemetry".to_owned(),
        tags: vec!["demo".to_owned(), "kaamos".to_owned()],
        timezone: "utc".to_owned(),
        refresh: Some("5s".to_owned()),
        time: RawTimeRange {
            from: "now-1h".to_owned(),
            to: "now".to_owned(),
        },
        variables: Vec::new(),
        panels: vec![
            demo_row_panel(100, "Core Telemetry", 0),
            ts,
            demo_stat_panel(),
            demo_gauge_panel(),
            demo_bargauge_panel(),
            demo_state_timeline_panel(),
            demo_row_panel(101, "Status, Distribution & Tables", 24),
            demo_status_history_panel(),
            demo_table_panel(),
            demo_piechart_panel(),
            demo_barchart_panel(),
            demo_row_panel(102, "Runbooks, Distributions & Geo", 40),
            demo_text_panel(),
            demo_heatmap_panel(),
            demo_histogram_panel(),
            demo_geomap_panel(),
        ],
        annotations: demo_annotations(range),
        links: Vec::new(),
        schema_version: 39,
    }
}

/// Deterministically resolve query data for a panel on the demo dashboard.
#[must_use]
pub fn query_demo_panel(panel: &Panel, range: TimeRange) -> Vec<DataFrame> {
    let expr = panel
        .targets
        .first()
        .and_then(|t| t.expr.as_deref())
        .unwrap_or("");
    match expr {
        "demo:api_latency_ms" => demo_timeseries_frames(range),
        "demo:availability_pct" => demo_stat_frames(range),
        "demo:resource_pressure" => demo_gauge_frames(range),
        "demo:worker_saturation" => demo_bargauge_frames(range),
        "demo:service_states" => demo_state_timeline_frames(range),
        "demo:probe_history" => demo_status_history_frames(range),
        "demo:service_slo_table" => demo_table_frames(),
        "demo:region_traffic" => demo_piechart_frames(),
        "demo:requests_by_service" => demo_barchart_frames(),
        "demo:latency_heatmap" => demo_heatmap_frames(range),
        "demo:payload_bytes" => demo_histogram_frames(),
        "demo:edge_pop_geo" => demo_geomap_frames(),
        _ => demo_timeseries_frames(range),
    }
}
