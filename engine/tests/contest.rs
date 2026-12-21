use spot_engine::{Config, Decision, Engine, Role};
fn spot(e: &mut Engine, time: i64, rx: &str, call: &str, khz: &str) -> Decision {
    let wire = format!(
        "DX de {rx}-#: {khz} {call} CW 18 dB 35 WPM CQ {:02}{:02}Z",
        time / 3600 % 24,
        time / 60 % 60
    );
    e.process("rbn", Role::Rbn, wire.as_bytes(), time as f64, false)
}
fn run(e: &mut Engine, time: i64, call: &str, n: usize, khz: &str) {
    for i in 0..n {
        spot(e, time, &format!("DL{i}A"), call, khz);
    }
}
#[test]
fn tk0c_vs_es9c() {
    for (freq, wrong) in [("7030", "7030.1"), ("3538", "3538.1")] {
        let mut e = Engine::new(Config::default()).unwrap();
        run(&mut e, 0, "ES9C", 58, freq);
        assert!(spot(&mut e, 7, "EA8/DF4UE", "TK0C", wrong).held);
        spot(&mut e, 28, "G4ZFE", "ES9C", freq);
        let d = spot(&mut e, 32, "GM0UDL", "TK0C", freq);
        assert_eq!(d.occupant, "ES9C");
        assert_eq!((d.support, d.required, d.occupant_support), (2, 5, 59));
        assert!(d.held && d.output.is_none());
    }
}
#[test]
fn s53r_cqs_during_absence_and_s53m_returns() {
    for contest_cw in [true, false] {
        let mut e = Engine::new(Config {
            contest_cw,
            ..Config::default()
        })
        .unwrap();
        run(&mut e, 0, "S53M", 14, "14012");
        assert!(spot(&mut e, 80, "RK3TD-2", "S53R", "14012.1").held);
        let d = spot(&mut e, 81, "CT1EYQ", "S53R", "14012");
        assert!(d.output.is_some());
        assert_eq!(d.call, "S53R");
        run(&mut e, 81, "S53R", 40, "14012");
        assert!(spot(&mut e, 186, "G4ZFE", "S53M", "14012").held);
        let d = spot(&mut e, 186, "W1NT", "S53M", "14012");
        assert!(d.output.is_some());
        assert_eq!(d.call, "S53M");
    }
}
#[test]
fn contest_thresholds_and_mirrors() {
    for (n, need) in [(2, 2), (4, 2), (5, 3), (15, 3), (16, 4), (30, 4), (31, 5)] {
        let mut e = Engine::new(Config::default()).unwrap();
        run(&mut e, 0, "S53M", n, "14013");
        for j in 0..need - 1 {
            let d = spot(&mut e, 0, &format!("K{j}A"), "F6DCQ", "14013");
            assert!(d.held);
            assert_eq!(d.required, need)
        }
        let d = e.process(
            "mirror",
            Role::Gc,
            b"DX de K0A-2: 14013 F6DCQ CW 10 dB Q:9 V 0000Z",
            0.,
            false,
        );
        assert!(d.held);
        assert!(spot(&mut e, 0, "W1NT", "F6DCQ", "14013").output.is_some());
    }
}
#[test]
fn stacked_transport_markers_and_vertical_tabs_do_not_invent_receivers() {
    let mut e = Engine::new(Config::default()).unwrap();
    for line in [
        b"DX de RX-#-#: 7000 TK0C CW 5 dB 0000Z".as_slice(),
        b"DX de RX-#: 7000 TK0C CW 5 dB 0000Z",
        b"DX de RX-#: 7002 S5JM CW\x0b5 dB 0000Z",
    ] {
        let d = e.process("rbn", Role::Rbn, line, 0., false);
        assert!(d.held);
        assert_eq!(d.support, 1)
    }
}
#[test]
fn hopping_then_settling_and_per_band_reset() {
    let mut e = Engine::new(Config::default()).unwrap();
    for (i, f) in ["7010", "7020", "7030", "7040"].iter().enumerate() {
        let d = spot(&mut e, i as i64 * 10, "K1A", "JA1ABC", f);
        assert!(d.held);
        if i == 3 {
            assert_eq!(d.reason, "cw-hopping")
        }
    }
    assert_eq!(
        spot(&mut e, 45, "K1A", "JA1ABC", "14030").reason,
        "cw-awaiting-confirmation"
    );
    assert!(spot(&mut e, 140, "K1A", "JA1ABC", "7040").output.is_some());
    e.reset("rbn", 141.);
    assert!(spot(&mut e, 142, "K2B", "JA1ABC", "14030").held);
}
#[test]
fn adjacent_occupants_are_not_pooled() {
    let mut e = Engine::new(Config::default()).unwrap();
    for i in 0..3 {
        spot(&mut e, 0, &format!("K{i}A"), "S53M", "7029.9");
        spot(&mut e, 0, &format!("G{i}B"), "S53M", "7030.1");
    }
    assert_eq!(spot(&mut e, 0, "W1NT", "F6DCQ", "7030").required, 2);
    assert!(spot(&mut e, 0, "W2NT", "F6DCQ", "7030").output.is_some());
}
#[test]
fn discovery_time_and_separation_boundaries() {
    let mut e = Engine::new(Config::default()).unwrap();
    assert!(spot(&mut e, 0, "RX1", "JA1ABC", "7030").held);
    assert!(spot(&mut e, 0, "RX2", "JA1ABC", "7030.301").held);
    assert!(spot(&mut e, 120, "RX3", "JA1ABC", "7030.15").held);
    assert!(spot(&mut e, 120, "RX4", "JA1ABC", "7030.45")
        .output
        .is_some());
}
#[test]
fn delayed_wire_activity_cannot_wake_a_runner() {
    let mut e = Engine::new(Config::default()).unwrap();
    run(&mut e, 0, "S53M", 16, "7030");
    e.process(
        "rbn",
        Role::Rbn,
        b"DX de W1NT-#: 7030 S53M CW 20 dB 0000Z",
        125.,
        false,
    );
    assert!(spot(&mut e, 125, "CT1EYQ", "S53R", "7030").held);
    assert!(spot(&mut e, 125, "G4ZFE", "S53R", "7030").output.is_some())
}
