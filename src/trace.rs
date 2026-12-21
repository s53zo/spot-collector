use super::*;
use std::fmt::Write;
pub(super) fn is_spot(b: &[u8]) -> bool {
    static PATTERN: LazyLock<regex::bytes::Regex> =
        LazyLock::new(|| regex::bytes::Regex::new(r"(?i-u)^DX\s+de\s").unwrap());
    PATTERN.is_match(b)
}
fn escaped(b: &[u8]) -> String {
    let mut value = String::new();
    for x in b {
        if (32..=126).contains(x) {
            value.push(*x as char)
        } else {
            write!(value, "\\x{x:02x}").unwrap()
        }
    }
    value
}
pub(super) fn describe(
    e: &Engine,
    s: &Source,
    line: &[u8],
    d: &Decision,
    history: bool,
    enabled: bool,
    t: f64,
) -> String {
    let (action, reason) = if history {
        ("BYPASS", "history")
    } else if !enabled {
        ("BYPASS", "processing-off")
    } else if d.reason == "pass" {
        ("BYPASS", "unrecognized-format")
    } else if d.held {
        ("HOLD", d.reason)
    } else if d.output.is_some() {
        ("SELECT", d.reason)
    } else {
        (
            "DROP",
            if d.detail.is_empty() {
                d.reason
            } else {
                d.detail
            },
        )
    };
    let role = s.role.unwrap();
    let mut text = format!(
        "{:<76} | src={} role={} {action} reason={reason}",
        escaped(line),
        escaped(s.name.as_bytes()),
        json!(role).as_str().unwrap()
    );
    macro_rules! field{($($arg:tt)*)=>{write!(text,$($arg)*).unwrap()}}
    if let Some(o) = spot_engine::parse(line, &s.name, role, t) {
        field!(
            " rx={} band={} mode={}",
            o.origin,
            spot_engine::BANDS[o.band as usize].2,
            o.mode
        );
        if d.basis != "-" {
            field!(" freq={:.3}", o.hz / 1000.);
            if o.hz != d.hz {
                field!("->{:.3}", d.hz / 1000.)
            }
            field!(" kHz freq-basis={}", d.basis);
            if o.call != d.call {
                field!(" call={}->{}", o.call, d.call)
            }
            if let Some(anchor) = d.anchor {
                field!(" anchor={:.3}kHz", anchor / 1000.)
            }
            if d.proposal > 0. {
                field!(" candidate={:.3}kHz", d.proposal / 1000.)
            }
            field!(" support={}/{}", d.support, d.required);
            if !d.occupant.is_empty() {
                field!(
                    " occupant={} occupant-support={}",
                    d.occupant,
                    d.occupant_support
                )
            }
            if !d.reference.is_empty() {
                field!(" reference={}", d.reference)
            }
            if !d.candidate.is_empty() {
                field!(" call-candidate={}", d.candidate)
            }
            if role == spot_engine::Role::Local {
                field!(
                    " call-support={}/2 call-reason={}",
                    d.call_support,
                    d.call_reason
                )
            }
            if d.output.is_none() && !d.held && (d.hz != o.hz || d.call != o.call) {
                field!(" changes=evaluated-only")
            }
        }
        if role != spot_engine::Role::Cluster {
            let a = e.receiver_alignment(&o, t);
            field!(
                " align={} samples={}/{} retained={}",
                a.state,
                a.samples,
                a.required,
                a.retained_samples
            );
            if !a.rejection_reason.is_empty() {
                field!(" align-reason={}", a.rejection_reason)
            }
            if let Some(v) = a.offset_hz {
                field!(" adjust={v:+.1}Hz")
            }
        }
    }
    text
}
