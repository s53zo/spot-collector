use serde_json::json;
use spot_collector::{
    config::decode,
    telnet::{encode, login, Decoder},
    Histogram,
};
use spot_engine::Role;
use std::{path::Path, process::Command, time::Duration};
#[test]
fn cli_offline_checks_profiles_and_legacy_flags() {
    for file in [
        "spot-collector.json",
        "spot-collector.test.json",
        "deploy/example.json",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_spot-collector"))
            .args(["--config", file, "--check-config"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{file} {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = Command::new(env!("CARGO_BIN_EXE_spot-collector"))
        .args([
            "--server1",
            "cluster.invalid:1234",
            "--server2",
            "rbn.invalid:2345",
            "--server2-direction",
            "in",
            "--listen-port",
            "8001",
            "--callsign",
            "S53M-23",
            "--note1",
            "example",
            "--client-timeout",
            "-1",
            "--rbn-dedupe",
            "--rbn-respot",
            "90",
            "--rbn-inrush",
            "15",
            "--debug-verbose",
            "--spot-processing",
            r#"{"contest_cw":false}"#,
            "--check-config",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn config_defaults_receive_only_and_alias() {
    let mut cfg = json!({"listen_port":8001,"client_timeout":-1,"server_timeout":0.5,"callsign":"S53M-23","server1":"example.invalid:8000","server2":"TELNET.reversebeacon.net.:7000","server4":"[::1]:8003","rbn_respot":90});
    let c = decode(cfg.clone(), Path::new(".")).unwrap();
    assert_eq!(c.servers[0].callsign.as_deref(), Some("S53M-23"));
    assert_eq!(c.servers[1].callsign.as_deref(), Some("S53M"));
    assert_eq!(c.servers[1].role, Some(Role::Rbn));
    assert_eq!(c.servers[2].name, "Server4");
    assert_eq!(c.server_timeout, 0.5);
    assert_eq!(c.client_timeout, 0.);
    assert_eq!(c.spot_processing.repeat_seconds, 90.);
    assert!(c.spot_processing.contest_cw);
    cfg["spot_processing"] = json!({"repeat_seconds":200});
    assert_eq!(
        decode(cfg.clone(), Path::new("."))
            .unwrap()
            .spot_processing
            .repeat_seconds,
        200.
    );
    cfg["server1_direction"] = json!(42);
    assert!(decode(cfg, Path::new(".")).is_err());
}
#[test]
fn reject_invalid_directions_roles_and_setup() {
    for extra in [
        json!({"direction":""}),
        json!({"direction":42}),
        json!({"role":"gocluster","direction":"out"}),
        json!({"role":"rbn"}),
        json!({"role":null}),
        json!({"enabled":0}),
        json!({"startup_commands":null}),
        json!({"settings_file":"GO.settings","startup_commands":null}),
        json!({"settings_file":"GO.settings","startup_commands":[]}),
        json!({"startup_commands":["cmd"]}),
        json!({"startup_commands":["cmd\nnext"],"ready_text":"ready"}),
        json!({"callsign":"BAD CALL"}),
        json!({"address":"localhost:0"}),
    ] {
        let mut entry = json!({"address":"localhost:8000"});
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let v = json!({"listen_port":8000,"callsign":"TEST","servers":[entry]});
        assert!(decode(v, Path::new(".")).is_err(), "{extra}")
    }
    for v in [
        json!({"listen_port":8000,"callsign":"","servers":[{"address":"localhost:8000","callsign":"A"}]}),
        json!({"listen_port":8000,"callsign":"TEST","servers":[{"address":"a:1","name":"One"},{"address":"b:2","name":"one"}]}),
        json!({"listen_port":8000,"callsign":"TEST","servers":[]}),
    ] {
        assert!(decode(v, Path::new(".")).is_err())
    }
}
#[test]
fn settings_paths_limits_and_ascii() {
    let base = std::env::temp_dir().join(format!("collector-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let file = base.join("cmd");
    let v = json!({"listen_port":8000,"callsign":"TEST","servers":[{"address":"a:1","settings_file":"cmd","ready_text":"ready"}]});
    std::fs::write(&file, b"# ignored\r\n  set count 1 \rshow status\n").unwrap();
    assert_eq!(
        decode(v.clone(), &base).unwrap().servers[0]
            .startup_commands
            .as_deref()
            .unwrap(),
        ["set count 1", "show status"]
    );
    for bytes in [
        vec![255],
        vec![0],
        vec![9],
        vec![b'#'; 16385],
        vec![b'x'; 513],
        b"x\n".repeat(17),
    ] {
        std::fs::write(&file, bytes).unwrap();
        assert!(decode(v.clone(), &base).is_err())
    }
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(base).unwrap()
}
#[test]
fn all_chunk_splits_preserve_iac_and_separators() {
    let wire = b"one\r\ntwo\r\0thr\xff\xfb\x01ee\nf\xff\xfa\x01zzz\xff\xff\xff\xf0our\xff\xff\r\n";
    for i in 0..=wire.len() {
        let mut d = Decoder::default();
        let mut lines = d.feed(&wire[..i], false).unwrap();
        lines.extend(d.feed(&wire[i..], false).unwrap());
        assert_eq!(lines, [b"one".as_slice(), b"two", b"three", b"four\xff"])
    }
    assert_eq!(encode(b"line\xff".to_vec(), true), b"line\xff\xff\r\n");
}
#[test]
fn interrupt_keeps_complete_commands_only() {
    for stop in [b"\x03".as_slice(), b"\xff\xf4"] {
        let mut d = Decoder::default();
        let b = [b"list\r\npartial", stop, b"DX 14020 NO1\r\n"].concat();
        let mut lines = vec![];
        for x in b.chunks(1) {
            lines.extend(d.feed(x, true).unwrap());
            if d.interrupted {
                break;
            }
        }
        assert_eq!(lines, [b"list"]);
        assert!(d.interrupted)
    }
}
#[test]
fn login_and_command_prompt_boundaries() {
    for b in [
        "Enter your callsign: ",
        "login:",
        "SIGN:",
        "please type call : ",
    ] {
        assert!(login(b.as_bytes()))
    }
    assert!(!login(b"DX de X: 7000 K1A call:"));
    let mut d = Decoder::default();
    d.feed(b"lo", false).unwrap();
    assert_eq!(d.take_login(), None);
    d.feed(b"gin:", false).unwrap();
    assert_eq!(d.take_login().unwrap(), b"login:");
    assert_eq!(
        d.feed(
            b"  \r\nS53M de S50DXS 20-Dec-2026 10:35:12 UTC> DX de A: 7000 K1A comment > text\r\n",
            false
        )
        .unwrap(),
        [
            b"S53M de S50DXS 20-Dec-2026 10:35:12 UTC>".as_slice(),
            b"DX de A: 7000 K1A comment > text"
        ]
    );
}
#[test]
fn bounded_framing_fails_closed() {
    for (client, n) in [(true, 4096), (false, 65536)] {
        let mut d = Decoder::default();
        assert!(d.feed(&vec![65; n], client).is_ok());
        assert!(d.feed(b"x", client).is_err());
    }
    let mut d = Decoder::default();
    d.feed(&[255, 250], false).unwrap();
    assert!(d.feed(&vec![0; 65536], false).is_err());
}
#[test]
fn histogram_tail_does_not_hide_overload() {
    let mut h = Histogram::default();
    for _ in 0..100 {
        h.record(Duration::from_millis(500))
    }
    assert_eq!(h.report()["p99_us"], 500000)
}
