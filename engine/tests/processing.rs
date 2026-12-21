use spot_engine::{parse, Config, Engine, Role};
fn engine() -> Engine {
    Engine::new(Config {
        contest_cw: false,
        ..Config::default()
    })
    .unwrap()
}
#[test]
fn rejects_bad_config() {
    for text in [
        r#"{"unknown":0}"#,
        r#"{"contest_cw":"no"}"#,
        r#"{"max_entries":1.5}"#,
        r#"{"max_changes":-1}"#,
        r#"{"enabled":0}"#,
    ] {
        assert!(serde_json::from_str::<Config>(text).is_err())
    }
    for text in [
        r#"{"max_entries":0}"#,
        r#"{"cw_max_entries":0}"#,
        r#"{"calibration_min_calls":2}"#,
        r#"{"pair_window_seconds":-1}"#,
    ] {
        assert!(Engine::new(serde_json::from_str(text).unwrap()).is_err())
    }
    assert!(Engine::new(Config {
        reference_ttl_seconds: f64::NAN,
        ..Config::default()
    })
    .is_err());
}
#[test]
fn pass_through_and_history_never_become_evidence() {
    let mut e = engine();
    for b in [
        b"welcome\xff".as_slice(),
        b"DX de X: 14020 NOLETTER CW",
        b"DX de X: 0 K1A CW",
        b"DX de RX: 14020.0123456 K1A CW",
        b"DX de X: 30000 K1A CW",
        b"DX de X: 14020 999 CW",
    ] {
        assert_eq!(
            e.process("p", Role::Cluster, b, 0., false)
                .output
                .as_deref(),
            Some(b)
        )
    }
    let wire = b"DX de RX: 14020 K1A CW 9 dB 1200Z";
    assert_eq!(
        e.process("p", Role::Cluster, wire, 0., true)
            .output
            .unwrap(),
        wire
    );
    assert_eq!(e.snapshot(0.)["receiver_observations"], 0);
    assert!(e
        .process("p", Role::Cluster, wire, 0., false)
        .output
        .is_none());
}
#[test]
fn rollover_locators_and_opaque_suffix() {
    let b = b"DX de RX-7-@: 14020.123 ABC2    CW -15 dB Q:9 ABC2 \xff 2359Z JN76AB12";
    let o = parse(b, "p", Role::Cluster, 2.).unwrap();
    assert_eq!(o.stamp, Some(-60));
    assert_eq!(o.origin, "RX-7");
    assert_eq!(o.base, "RX");
    assert_eq!(o.report, Some(-15));
    assert_eq!(
        o.render(14020100., "ABC12"),
        b"DX de RX-7-@: 14020.10 ABC12   CW -15 dB Q:9 ABC2 \xff 2359Z JN76AB12"
    );
    assert_eq!(
        parse(b"DX de X: 7000 K1A RTT +8 dB 0000Z", "p", Role::Rbn, 86399.)
            .unwrap()
            .stamp,
        Some(86400)
    );
}
#[test]
fn distant_out_of_order_and_undated_moves_do_not_rewind() {
    let mut e = engine();
    for (t, row, detail) in [
        (300., "14020 K1A CW 0005Z", ""),
        (301., "14021 K1A CW 0004Z", "out-of-order"),
        (302., "14021 K1A CQ", "undated-frequency-conflict"),
        (303., "14021 K1A CW 0000Z", "stale"),
        (304., "14021 K1A CW 0008Z", "stale"),
    ] {
        let line = format!("DX de RX: {row}");
        let d = e.process("p", Role::Cluster, line.as_bytes(), t, false);
        assert_eq!(d.detail, detail);
        assert_eq!(d.output.is_some(), detail.is_empty())
    }
}
#[test]
fn corroboration_has_a_budget_and_fixed_anchor_lifetime() {
    let mut e = engine();
    for (t, rx, f, reason) in [
        (0, "A", 14020, "new-or-window-expired"),
        (1, "B", 14021, "pending-corroboration"),
        (11, "C", 14021, "pending-corroboration"),
        (12, "A", 14021, "frequency-move"),
        (13, "B", 14022, "pending-corroboration"),
        (14, "C", 14022, "frequency-move"),
        (15, "A", 14023, "move-budget-exhausted"),
        (180, "B", 14023, "new-or-window-expired"),
    ] {
        let b = format!("DX de {rx}: {f} K1A CW 10 dB 0000Z");
        let d = e.process("a", Role::Rbn, b.as_bytes(), t as f64, false);
        assert_eq!(d.reason, reason, "time {t}");
    }
}
#[test]
fn expiry_is_applied_during_idle_drain_even_if_clock_then_rolls_back() {
    let mut e = engine();
    let b = b"DX de A: 14020 K1A CW 0000Z";
    assert!(e.process("a", Role::Cluster, b, 0., false).output.is_some());
    e.drain(181., false);
    assert!(e
        .process("a", Role::Cluster, b, 60., false)
        .output
        .is_some())
}
#[test]
fn local_timeout_is_fixed_and_late_evidence_cannot_correct() {
    let mut e = engine();
    e.process(
        "r",
        Role::Rbn,
        b"DX de EXT1: 14020 JA1ABD CW 0000Z",
        0.,
        false,
    );
    let line = b"DX de LOCAL: 14020 JA1ABC CW 0000Z";
    assert!(e.process("l", Role::Local, line, 0., false).held);
    let last = b"DX de LOCAL: 14020 JA1ABC CW new payload \xff 0000Z";
    assert!(e.process("l", Role::Local, last, 2., false).held);
    assert!(e.drain(2.99, false).is_empty());
    e.process(
        "gc",
        Role::Gc,
        b"DX de EXT2: 14020 JA1ABD CW 0000Z",
        3.,
        false,
    );
    let mut events = e.drain(3., false);
    assert_eq!(events.len(), 1);
    let (o, d) = events.pop().unwrap();
    assert_eq!(o.raw, last);
    assert_eq!(d.output.unwrap(), last);
    assert_eq!(d.reason, "local-call-timeout");
    assert!(e.drain(4., true).is_empty());
}
#[test]
fn corrections_need_independent_support_and_original_veto() {
    for original in [true, false] {
        let mut e = engine();
        e.process(
            "r",
            Role::Rbn,
            b"DX de EXT1: 14020 JA1ABD CW 0000Z",
            0.,
            false,
        );
        e.process(
            "gc",
            Role::Gc,
            b"DX de EXT1-7: 14020 JA1ABD CW 0000Z",
            0.,
            false,
        );
        let input = b"DX de LOCAL: 14020 JA1ABC CW Q:9 0000Z";
        assert!(e.process("l", Role::Local, input, 0., false).held);
        let next = if original {
            b"DX de EXT2: 14020 JA1ABC CW 0000Z"
        } else {
            b"DX de EXT2: 14020 JA1ABD CW 0000Z"
        };
        e.process("r", Role::Rbn, next, 1., false);
        let (_, d) = e.drain(1., false).pop().unwrap();
        assert_eq!(d.call, if original { "JA1ABC" } else { "JA1ABD" });
        assert!(d.repeat);
        assert!(d.output.is_none())
    }
}
#[test]
fn alignment_requires_distinct_calls_and_resets_with_reference() {
    let mut e = engine();
    for i in 0..5 {
        for (s, role, rx, delta) in [
            ("local", Role::Local, "RX-1", 0.12),
            ("gc", Role::Gc, "B", 0.),
            ("reference", Role::Cluster, "C", 0.),
        ] {
            let line = format!(
                "DX de {rx}: {:.2} JA{i}ABC CW 0000Z",
                14010. + i as f64 * 10. + delta
            );
            e.process(s, role, line.as_bytes(), i as f64 * 10., false);
        }
    }
    let a = e.alignment(41., &["local"]);
    assert_eq!(a[0].state, "Ready");
    assert_eq!(a[0].offset_hz, Some(-120.));
    let d = e.process(
        "local",
        Role::Local,
        b"DX de RX-1: 14070.12 W1XYZ CW 0000Z",
        42.,
        false,
    );
    assert_eq!(d.basis, "alignment");
    assert_eq!(d.output.unwrap(), b"DX de RX-1: 14070.00 W1XYZ CW 0000Z");
    e.reset("gc", 43.);
    assert_eq!(e.alignment(43., &["local"])[0].samples, 0)
}
#[test]
fn unrelated_traffic_cannot_unblock_a_pending_local_hold() {
    let mut e = engine();
    e.process(
        "r",
        Role::Rbn,
        b"DX de RX: 14020 JA1ABD CW 0000Z",
        0.,
        false,
    );
    assert!(
        e.process(
            "l",
            Role::Local,
            b"DX de LOCAL: 14020 JA1ABC CW 0000Z",
            0.,
            false
        )
        .held
    );
    for i in 0..200 {
        let b = format!("DX de A: 7020 F{i}XX CW 0000Z");
        e.process("r", Role::Rbn, b.as_bytes(), 1., false);
        assert!(e.drain(1., false).is_empty());
    }
    e.reset("l", 2.);
    let events = e.drain(2., false);
    assert_eq!(events[0].1.reason, "local-call-reset")
}
#[test]
fn caps_are_enforced_even_for_large_comments() {
    let mut e = Engine::new(Config {
        max_entries: 5,
        cw_max_entries: 8,
        ..Config::default()
    })
    .unwrap();
    let comment = "A".repeat(65000);
    for i in 0..64 {
        let line = format!("DX de RX-#: 7000 W{i}AA CW {comment} 0000Z");
        e.process("r", Role::Rbn, line.as_bytes(), 1., false);
    }
    let m = e.snapshot(1.);
    assert_eq!(m["receiver_observations"], 5);
    assert!(m["state_evictions"] > 0);
    let m = e.snapshot(2000.);
    assert_eq!(m["receiver_observations"], 0);
    assert_eq!(m["latest_entries"], 0)
}
