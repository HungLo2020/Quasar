use quasar_profile::{Distribution, FrameProfiler, FrameSample, ProfileThresholds, RendererStats};

#[test]
fn distribution_reports_order_statistics_and_percentiles() {
    let distribution = Distribution::from_values(1..=100);
    assert_eq!(distribution.samples, 100);
    assert_eq!(distribution.min, 1);
    assert_eq!(distribution.p50, 50);
    assert_eq!(distribution.p95, 95);
    assert_eq!(distribution.p99, 99);
    assert_eq!(distribution.max, 100);
    assert!((distribution.mean - 50.5).abs() < 1e-9);
    assert_eq!(Distribution::from_values([]), Distribution::default());
}

#[test]
fn profiler_ring_retains_window_but_counts_total_frames() {
    let mut profiler = FrameProfiler::new(2);
    for frame in 1..=5 {
        profiler.record(FrameSample {
            frame,
            cpu_frame_nanos: frame * 100,
            ..FrameSample::default()
        });
    }
    assert_eq!(profiler.len(), 2);
    assert_eq!(profiler.total_frames(), 5);
    let summary = profiler.summary();
    assert_eq!(summary.frames, 5);
    assert_eq!(summary.window_samples, 2);
    assert_eq!(summary.cpu_frame.min, 400);
    assert_eq!(summary.cpu_frame.max, 500);
    assert_eq!(summary.cpu_frame.p99, 500);
    profiler.clear();
    assert!(profiler.is_empty());
    assert_eq!(profiler.total_frames(), 0);
}

#[test]
fn optional_gpu_and_renderer_fields_are_aggregated() {
    let mut profiler = FrameProfiler::new(4);
    for (frame, gpu) in [(1, None), (2, Some(1_000)), (3, Some(2_000))] {
        let mut sample = FrameSample {
            frame,
            gpu_frame_nanos: gpu,
            gpu_step_nanos: gpu.map_or_else(Vec::new, |gpu| {
                vec![("shadows".into(), 100), ("bloom".into(), gpu / 10)]
            }),
            ..FrameSample::default()
        };
        sample.with_renderer_stats(RendererStats {
            draws: 10,
            geometry_upload_bytes: 2_000,
            texture_upload_bytes: 100,
            uniform_upload_bytes: 64,
        });
        profiler.record(sample);
    }
    let summary = profiler.summary();
    assert_eq!(summary.gpu_frame.samples, 2);
    assert_eq!(summary.gpu_frame.p50, 1_000);
    assert_eq!(summary.gpu_frame.p99, 2_000);
    let names: Vec<_> = summary.gpu_steps.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["shadows", "bloom"]);
    assert_eq!(summary.gpu_steps[0].gpu.p99, 100);
    assert_eq!(summary.gpu_steps[1].gpu.samples, 2);
    assert_eq!(summary.gpu_steps[1].gpu.max, 200);
    assert_eq!(summary.draws.p99, 10);
    assert_eq!(summary.geometry_upload_bytes.p99, 2_000);
}

#[test]
fn thresholds_only_check_supplied_metrics() {
    let mut profiler = FrameProfiler::new(10);
    for frame in 0..10 {
        profiler.record(FrameSample {
            frame,
            cpu_frame_nanos: 1_000,
            gpu_frame_nanos: Some(500),
            acquire_nanos: 10,
            present_nanos: 20,
            draws: 30,
            ..FrameSample::default()
        });
    }
    let summary = profiler.summary();
    ProfileThresholds::default().check(&summary).unwrap();
    let thresholds = ProfileThresholds {
        max_cpu_frame_p99_nanos: Some(999),
        ..ProfileThresholds::default()
    };
    let violation = thresholds.check(&summary).unwrap_err();
    assert_eq!(violation.metric, "cpu_frame.p99");
    assert_eq!(violation.observed, 1_000);
    assert_eq!(violation.limit, 999);
    let thresholds = ProfileThresholds {
        max_cpu_frame_p99_nanos: None,
        max_gpu_frame_p99_nanos: Some(499),
        ..ProfileThresholds::default()
    };
    assert_eq!(
        thresholds.check(&summary).unwrap_err().metric,
        "gpu_frame.p99"
    );
}

#[cfg(feature = "json")]
#[test]
fn json_summary_is_machine_readable() {
    let mut profiler = FrameProfiler::new(4);
    profiler.record(FrameSample {
        frame: 1,
        cpu_frame_nanos: 123,
        gpu_frame_nanos: Some(456),
        ..FrameSample::default()
    });
    let json = profiler.summary_json().unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["cpu_frame"]["p99"], 123);
    assert_eq!(value["gpu_frame"]["p99"], 456);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("profile.json");
    profiler.write_json(&path).unwrap();
    assert!(path.exists());
}

#[cfg(feature = "frame")]
#[test]
fn frame_reports_map_into_samples() {
    use quasar_frame::FrameReport;
    let report = FrameReport {
        prepare_nanos: 29,
        submit_nanos: 500,
        acquire_nanos: 10,
        present_nanos: 20,
        cpu_frame_nanos: 30,
        blocking_waits: 3,
        gpu_frame_nanos: Some(6000),
        ..Default::default()
    };
    let sample = FrameSample::from_frame_report(7, &report);
    assert_eq!(sample.frame, 7);
    assert_eq!(sample.cpu_frame_nanos, 30);
    assert_eq!(sample.submit_nanos, 500);
    assert_eq!(sample.renderer_prepare_nanos, 29);
    assert_eq!(sample.gpu_frame_nanos, Some(6000));
    assert_eq!(sample.blocking_waits, 3);
}

#[test]
fn nearest_rank_percentiles_handle_unsorted_nonintegral_ranks_and_outliers() {
    // 101 values in a deterministic permutation: p50, p95 and p99 must round
    // their ranks up rather than down or interpolate.
    let distribution = Distribution::from_values((0..101).map(|i| (i * 37) % 101 + 1));
    assert_eq!(distribution.samples, 101);
    assert_eq!(distribution.min, 1);
    assert_eq!(distribution.max, 101);
    assert_eq!(distribution.p50, 51);
    assert_eq!(distribution.p95, 96);
    assert_eq!(distribution.p99, 100);
    assert_eq!(distribution.mean, 51.0);

    // At exactly 100 samples the single worst frame is not the p99 frame.
    let distribution = Distribution::from_values((1..=99).chain([10_000]));
    assert_eq!(distribution.p99, 99);
    assert_eq!(distribution.max, 10_000);
}

#[test]
fn every_threshold_accepts_equality_and_reports_its_own_metric() {
    let mut profiler = FrameProfiler::new(1);
    profiler.record(FrameSample {
        cpu_frame_nanos: 100,
        gpu_frame_nanos: Some(200),
        acquire_nanos: 300,
        present_nanos: 400,
        draws: 500,
        ..FrameSample::default()
    });
    let summary = profiler.summary();
    let limits = ProfileThresholds {
        max_cpu_frame_p99_nanos: Some(100),
        max_gpu_frame_p99_nanos: Some(200),
        max_acquire_p99_nanos: Some(300),
        max_present_p99_nanos: Some(400),
        max_draws_p99: Some(500),
    };
    assert_eq!(limits.check(&summary), Ok(()));
    for (thresholds, metric, observed) in [
        (
            ProfileThresholds {
                max_cpu_frame_p99_nanos: Some(99),
                ..limits
            },
            "cpu_frame.p99",
            100,
        ),
        (
            ProfileThresholds {
                max_gpu_frame_p99_nanos: Some(199),
                ..limits
            },
            "gpu_frame.p99",
            200,
        ),
        (
            ProfileThresholds {
                max_acquire_p99_nanos: Some(299),
                ..limits
            },
            "acquire.p99",
            300,
        ),
        (
            ProfileThresholds {
                max_present_p99_nanos: Some(399),
                ..limits
            },
            "present.p99",
            400,
        ),
        (
            ProfileThresholds {
                max_draws_p99: Some(499),
                ..limits
            },
            "draws.p99",
            500,
        ),
    ] {
        let violation = thresholds.check(&summary).unwrap_err();
        assert_eq!(violation.metric, metric);
        assert_eq!(violation.observed, observed);
        assert_eq!(violation.limit, observed - 1);
    }
}
