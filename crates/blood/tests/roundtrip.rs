use liucast_blood::{roundtrip, roundtrip_with_capacity, take_callback_snapshot, ProbeError};

fn expected_callback_calls() -> usize {
    if cfg!(target_os = "windows") {
        0
    } else {
        1
    }
}

#[test]
fn rust_to_blood_and_blood_to_rust() {
    let payload = b"LiuCast\0Blood<->Rust\0\x01\x02\xff";
    let _ = take_callback_snapshot();

    let response = roundtrip(payload).expect("round trip should succeed");

    let expected: Vec<u8> = payload.iter().rev().copied().collect();
    assert_eq!(response, expected);

    let callback = take_callback_snapshot();
    assert_eq!(callback.calls, expected_callback_calls());
    #[cfg(not(target_os = "windows"))]
    assert_eq!(callback.bytes, payload);
}

#[test]
fn empty_payload_crosses_in_both_directions() {
    let _ = take_callback_snapshot();

    let response = roundtrip(&[]).expect("empty round trip should succeed");

    assert!(response.is_empty());
    let callback = take_callback_snapshot();
    assert_eq!(callback.calls, expected_callback_calls());
    assert!(callback.bytes.is_empty());
}

#[test]
fn short_output_buffer_is_reported_without_calling_rust() {
    let _ = take_callback_snapshot();

    let result = roundtrip_with_capacity(b"abc", 2);

    assert_eq!(result, Err(ProbeError::OutputTooSmall));
    assert_eq!(take_callback_snapshot().calls, 0);
}

#[test]
fn repeated_calls_do_not_corrupt_data() {
    for i in 0..1_000_u32 {
        let payload = format!("frame-{i:04}-{}", "x".repeat((i as usize) % 31));
        let response = roundtrip(payload.as_bytes()).expect("round trip should succeed");
        let expected: Vec<u8> = payload.bytes().rev().collect();
        assert_eq!(response, expected, "iteration {i}");
    }
}

#[test]
fn large_binary_payload_crosses_intact() {
    let payload: Vec<u8> = (0..65_536).map(|index| (index % 251) as u8).collect();
    let _ = take_callback_snapshot();

    let response = roundtrip(&payload).expect("large round trip should succeed");

    let expected: Vec<u8> = payload.iter().rev().copied().collect();
    assert_eq!(response, expected);
    assert_eq!(take_callback_snapshot().bytes, payload);
}

#[test]
fn worker_thread_can_call_blood_and_receive_callbacks() {
    let handle = std::thread::spawn(|| {
        let payload = b"worker-thread";
        let _ = take_callback_snapshot();
        let response = roundtrip(payload).expect("worker round trip should succeed");
        assert_eq!(response, b"daerht-rekrow");
        let callback = take_callback_snapshot();
        assert_eq!(callback.calls, expected_callback_calls());
        #[cfg(not(target_os = "windows"))]
        assert_eq!(callback.bytes, payload);
    });

    handle.join().expect("worker thread should not panic");
}

#[test]
fn primary_route_round_trips_and_excludes_sibling_producers() {
    let upstream = [None, None, Some(0), Some(1), Some(2)];
    assert_eq!(
        liucast_blood::dag_primary_route(0, 4, &upstream).unwrap(),
        [0, 2, 4]
    );
    assert!(liucast_blood::dag_primary_route(1, 4, &upstream)
        .unwrap()
        .is_empty());
    assert_eq!(
        liucast_blood::dag_primary_route(4, 4, &upstream).unwrap(),
        [4]
    );
    assert!(matches!(
        liucast_blood::dag_primary_route(0, 1, &[Some(1), Some(0)]),
        Err(liucast_blood::DagOrderError::Bounds)
    ));
}

#[test]
fn macro_budget_counts_repeated_children_and_limits_depth() {
    use liucast_blood::{dag_macro_budget, DagOrderError};
    assert_eq!(
        dag_macro_budget(&[(2048, 32768, &[]), (0, 0, &[0, 0])]),
        Ok(())
    );
    assert_eq!(
        dag_macro_budget(&[(2048, 32768, &[]), (0, 1, &[0, 0])]),
        Err(DagOrderError::Bounds)
    );
    let slots: Vec<_> = (0..33).map(|slot| [slot]).collect();
    let mut chain: Vec<(u32, u32, &[u32])> = vec![(0, 0, &[])];
    chain.extend(slots.iter().map(|child| (0, 0, child.as_slice())));
    assert_eq!(dag_macro_budget(&chain[..33]), Ok(()));
    assert_eq!(dag_macro_budget(&chain), Err(DagOrderError::Bounds));
}

#[test]
fn branch_targets_keep_slot_order_and_prefer_explicit_outputs() {
    use liucast_blood::{dag_branch_targets, DagOrderError};
    assert_eq!(
        dag_branch_targets(&[false; 5], &[3, 0, 3]),
        Ok(vec![1, 2, 4])
    );
    assert_eq!(
        dag_branch_targets(&[true, false, false, true, false], &[3, 0, 3]),
        Ok(vec![0, 3])
    );
    assert_eq!(
        dag_branch_targets(&[true], &[1]),
        Err(DagOrderError::Bounds)
    );
}

#[test]
fn bypass_scope_excludes_muted_soloed_out_and_unavailable_nodes() {
    use liucast_blood::{dag_bypass_scope, DagBypass};
    let live = DagBypass {
        requested: true,
        muted: false,
        outside_solo: false,
        live: true,
        can_forward: true,
    };
    let nodes = [
        live,
        DagBypass {
            muted: true,
            ..live
        },
        DagBypass {
            outside_solo: true,
            ..live
        },
        DagBypass {
            live: false,
            ..live
        },
        DagBypass {
            can_forward: false,
            ..live
        },
        DagBypass {
            requested: false,
            ..live
        },
    ];
    assert_eq!(
        dag_bypass_scope(&nodes),
        Ok(vec![true, false, false, false, false, false])
    );
}

#[test]
fn source_route_respects_pinned_source_and_ignores_other_branches() {
    use liucast_blood::{dag_primary_source_route, DagOrderError};
    let mut slots = [
        (None, true),
        (None, true),
        (Some(1), false),
        (Some(2), false),
    ];
    assert_eq!(dag_primary_source_route(3, &slots), Ok(vec![1, 2, 3]));
    slots[1].1 = false;
    assert_eq!(dag_primary_source_route(3, &slots), Ok(vec![]));
    slots[2].0 = Some(3);
    assert_eq!(
        dag_primary_source_route(3, &slots),
        Err(DagOrderError::Bounds)
    );
}

#[test]
fn edit_reachability_follows_only_directed_paths() {
    use liucast_blood::{dag_reaches, DagOrderError};
    let fork = [(0, 1), (1, 2), (1, 3)];
    assert_eq!(dag_reaches(4, 0, 3, &fork), Ok(true));
    assert_eq!(dag_reaches(4, 2, 3, &fork), Ok(false));
    assert_eq!(dag_reaches(4, 0, 0, &[(2, 4)]), Err(DagOrderError::Bounds));
}

#[test]
fn rewire_classifier_rejects_mixed_invalid_batches_before_classifying() {
    use liucast_blood::{dag_classify_rewires, DagOrderError, DagRewireMode::*};
    let ops = [0, 3, 3, 1];
    assert_eq!(dag_classify_rewires(&ops, &[(0, 1, 0, 0)]), Ok(Unchanged));
    assert_eq!(dag_classify_rewires(&ops, &[(0, 2, 0, 1)]), Ok(ReuseOrder));
    assert_eq!(dag_classify_rewires(&ops, &[(2, 1, 0, 0)]), Ok(Recompile));
    assert_eq!(
        dag_classify_rewires(&ops, &[(2, 1, 0, 0), (3, 2, 0, 1)]),
        Err(DagOrderError::Ports)
    );
    assert_eq!(
        dag_classify_rewires(&ops, &[(0, 2, 0, 1), (1, 2, 0, 1)]),
        Err(DagOrderError::Ports)
    );
}

#[test]
fn rgb_stages_selects_the_last_instances_in_wire_order() {
    use liucast_blood::{dag_rgb_stages, RgbStage::*, RgbStages};
    assert_eq!(
        dag_rgb_stages(&[Lut, Key, Other, Lut, Color]).unwrap(),
        RgbStages {
            lut: Some(3),
            key: Some(1),
            color: Some(4),
            lut_first: false
        }
    );
    assert_eq!(
        dag_rgb_stages(&[Other, Lut, Key]).unwrap(),
        RgbStages {
            lut: Some(1),
            key: Some(2),
            color: None,
            lut_first: true
        }
    );
}

#[test]
fn video_pacing_matches_the_previous_recording_scheduler() {
    use liucast_blood::{pace_video, VideoPacing};

    for fps in [1, 24, 30, 60, 120] {
        let period = 1_000_000_000 / u64::from(fps);
        let mut due = None;
        for pts in (0..2_000_000_000_u64).step_by(6_944_444) {
            let expected = match due {
                None => VideoPacing {
                    accept: true,
                    next_due_ns: pts + period,
                },
                Some(deadline) if pts + period / 8 < deadline => VideoPacing {
                    accept: false,
                    next_due_ns: deadline,
                },
                Some(deadline) => {
                    let mut next = deadline + period;
                    while next <= pts + period / 2 {
                        next += period;
                    }
                    VideoPacing {
                        accept: true,
                        next_due_ns: next,
                    }
                }
            };
            let actual = pace_video(fps, pts, due).expect("real Blood scheduler");
            assert_eq!(actual, expected, "fps={fps} pts={pts} due={due:?}");
            due = Some(actual.next_due_ns);
        }
    }
}

#[test]
fn video_pacing_handles_boundaries_and_long_pauses() {
    use liucast_blood::pace_video;

    let due = Some(34_333_333);
    assert!(!pace_video(30, 30_166_666, due).unwrap().accept);
    assert!(pace_video(30, 30_166_667, due).unwrap().accept);
    let late = pace_video(30, 1_000_000_000, Some(33_333_333)).unwrap();
    assert_eq!(late.next_due_ns, 1_033_333_323);
    let long = pace_video(1_000_000_000, 1_000_000_000_000, Some(1)).unwrap();
    assert!(long.accept);
    assert_eq!(long.next_due_ns, 1_000_000_000_001);
    let near_limit = pace_video(1_000_000_000, i64::MAX as u64 - 1, None).unwrap();
    assert_eq!(near_limit.next_due_ns, i64::MAX as u64);
}

#[test]
fn video_pacing_rejects_bad_metadata_and_overflow_without_fallback() {
    use liucast_blood::pace_video;

    assert_eq!(pace_video(0, 0, None), Err(ProbeError::BloodStatus(2)));
    assert_eq!(
        pace_video(1_000_000_001, 0, None),
        Err(ProbeError::BloodStatus(2))
    );
    assert_eq!(
        pace_video(30, u64::MAX, None),
        Err(ProbeError::BloodStatus(2))
    );
    assert_eq!(
        pace_video(30, 0, Some(u64::MAX)),
        Err(ProbeError::BloodStatus(2))
    );
    assert_eq!(
        pace_video(30, i64::MAX as u64, None),
        Err(ProbeError::BloodStatus(3))
    );
    assert_eq!(
        pace_video(30, i64::MAX as u64, Some(0)),
        Err(ProbeError::BloodStatus(3))
    );
    assert!(pace_video(30, 0, None).unwrap().accept);
}

#[test]
fn studio_snap_and_palette_catalog_cross_the_layout_abi() {
    assert_eq!(
        liucast_blood::studio_graph_snap(100, 4096, false).unwrap(),
        100
    );
    assert_eq!(
        liucast_blood::studio_graph_snap(100, 4096, true).unwrap(),
        96
    );
    assert_eq!(
        liucast_blood::studio_graph_snap(77, 4096, true).unwrap(),
        72
    );
    assert_eq!(
        liucast_blood::studio_palette_catalog(0).unwrap(),
        vec![0, 1, 2, 3, 4]
    );
    assert_eq!(
        liucast_blood::studio_palette_catalog(1).unwrap(),
        vec![0, 1, 2, 3]
    );
    assert_eq!(liucast_blood::studio_palette_catalog(2).unwrap().len(), 9);
    assert!(liucast_blood::studio_palette_catalog(4).is_err());
    let studio = liucast_blood::studio_lite_geometry(1440, 675, 150, [180, 220, 160]).unwrap();
    assert_eq!(studio.scale, 100);
    assert_eq!(studio.logical, [1440, 675]);
}

#[test]
fn diagnose_policy_and_preset_catalog_cross_the_layout_abi() {
    let live = liucast_blood::DiagnoseSnapshot {
        cycle: 1,
        mock: 0,
        prev_fingerprint: 0,
        portal: 1,
        portal_width: 0,
        portal_height: 0,
        portal_stride: 0,
        portal_format: 0,
        pipewire: 2,
        drm: 1,
        drm_width: 0,
        drm_height: 0,
        drm_stride: 0,
        alsa: 2,
        alsa_rate: 48_000,
        alsa_channels: 2,
        alsa_xruns: 0,
        gpus: 1,
        vaapi: 2,
        dxgi: 0,
        wgc: 0,
        wasapi: 0,
    };
    let first = liucast_blood::diagnose_cycle(live).unwrap();
    assert_eq!(first.overall, 2);
    assert!(!first.changed);
    let denied = liucast_blood::diagnose_cycle(liucast_blood::DiagnoseSnapshot {
        mock: 4,
        prev_fingerprint: first.fingerprint,
        ..live
    })
    .unwrap();
    assert_eq!(denied.overall, 4);
    assert_eq!(denied.portal, 4);
    assert!(denied.changed);
    assert_eq!(
        liucast_blood::graph_preset_catalog().unwrap(),
        vec![0, 1, 2]
    );
    assert!(liucast_blood::module_can_enable(2).unwrap());
    assert!(!liucast_blood::module_can_enable(1).unwrap());
    assert_eq!(liucast_blood::platform_capture_state(1).unwrap(), 2);
    assert_eq!(liucast_blood::platform_capture_state(3).unwrap(), 1);
}

#[test]
fn video_pacing_worker_threads_keep_independent_deadlines() {
    let workers: Vec<_> = [24, 30, 60]
        .into_iter()
        .map(|fps| {
            std::thread::spawn(move || {
                let period = 1_000_000_000 / u64::from(fps);
                let mut due = None;
                for frame in 0..100 {
                    let decision = liucast_blood::pace_video(fps, frame * period, due).unwrap();
                    assert!(decision.accept);
                    assert_eq!(decision.next_due_ns, (frame + 1) * period);
                    due = Some(decision.next_due_ns);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("pacing worker");
    }
}
