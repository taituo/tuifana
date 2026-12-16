//! `tuifana-frame` — columnar data frames, statistical calcs, min-max downsampling,
//! and panel transformations.
//!
//! Rule: no IO, no clock reads.

pub mod calcs;
pub mod downsample;
pub mod frame;
pub mod transform;

pub use calcs::{
    CalcKind, SeriesSummary, ThresholdStatus, Trend, evaluate_threshold_history, summarize_values,
};
pub use downsample::{ColumnBucket, downsample_min_max, should_connect};
pub use frame::{
    DataFrame, ExtractedSeries, Field, FieldKind, FieldValues, FrameMeta, FrameNotice,
    extract_time_series,
};
pub use transform::{TransformOutput, apply_transformations};
