use super::*;
use regex::bytes::Regex;
use std::{ops::Range, sync::LazyLock};
pub const BANDS: [(u32, u32, &str); 11] = [
    (1800, 2000, "160M"),
    (3500, 4000, "80M"),
    (5330, 5410, "60M"),
    (7000, 7300, "40M"),
    (10100, 10150, "30M"),
    (14000, 14350, "20M"),
    (18068, 18168, "17M"),
    (21000, 21450, "15M"),
    (24890, 24990, "12M"),
    (28000, 29700, "10M"),
    (50000, 54000, "6M"),
];
static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i-u)^DX\s+de\s+([A-Z0-9/#@-]+):\s*(\d+(?:\.\d{1,6})?)\s+([A-Z0-9/-]+) +([^\n]*)\n?$",
    )
    .unwrap()
});
static STAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u)(?:^|\s)([0-2][0-9])([0-5][0-9])Z(?:\s+[A-Ra-r]{2}[0-9]{2}(?:[A-Xa-x]{2}(?:[0-9]{2})?)?)?\s*$").unwrap()
});
static REPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u)^\S+\s+([+-]?\d+)\s*dB(?:\s|$)").unwrap());
static CONF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" ([?SPVCB]) [0-2][0-9][0-5][0-9]Z$").unwrap());
#[derive(Debug, Clone)]
pub struct Spot {
    pub raw: Vec<u8>,
    pub origin: S,
    pub base: S,
    pub call: S,
    pub hz: f64,
    pub band: u8,
    pub mode: S,
    pub stamp: Option<i64>,
    pub report: Option<i32>,
    pub confidence: Option<u8>,
    pub skimmer: bool,
    pub at: f64,
    pub role: Role,
    pub source: S,
    freq: Range<usize>,
    name: Range<usize>,
}
pub(super) fn evidence(line: &[u8], source: &str, role: Role, at: f64) -> Option<Spot> {
    let h = HEADER.captures(line)?;
    let khz = std::str::from_utf8(&h[2]).ok()?.parse::<f64>().ok()?;
    let band = BANDS
        .iter()
        .position(|&(a, b, _)| khz >= a as f64 && khz <= b as f64)? as u8;
    let upper = |s: &[u8]| S::from(String::from_utf8_lossy(s).to_ascii_uppercase());
    let call = upper(&h[3]);
    if !call.bytes().any(|b| b.is_ascii_digit()) || !call.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let orig = upper(&h[1]);
    let origin = S::from(
        orig.strip_suffix("-#")
            .or_else(|| orig.strip_suffix("-@"))
            .unwrap_or(&orig),
    );
    let normalized = origin
        .strip_suffix("-#")
        .or_else(|| origin.strip_suffix("-@"))
        .unwrap_or(&origin);
    let base = normalized
        .rsplit_once('-')
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or_else(|| S::from(normalized), |(s, _)| S::from(s));
    let tail = &h[4];
    let token = upper(
        tail.split(|b| b.is_ascii_whitespace() || *b == 11)
            .find(|p| !p.is_empty())
            .unwrap_or_default(),
    );
    let mode = S::from(match token.as_str() {
        "RTT" => "RTTY",
        "CW" | "RTTY" | "FT8" | "FT4" | "FT2" | "PSK" | "USB" | "LSB" | "SSB" => &token,
        _ => "UNKNOWN",
    });
    let report = if mode == "UNKNOWN" {
        None
    } else {
        REPORT
            .captures(
                &tail[tail
                    .iter()
                    .position(|b| !b.is_ascii_whitespace() && *b != 11)
                    .unwrap_or(tail.len())..],
            )
            .and_then(|c| std::str::from_utf8(&c[1]).ok()?.parse().ok())
            .filter(|v| (-200..=200).contains(v))
    };
    let stamp = STAMP.captures(tail).and_then(|c| {
        let num = |s: &[u8]| ((s[0] - 48) * 10 + s[1] - 48) as i64;
        let hour = num(&c[1]);
        if hour >= 24 {
            return None;
        }
        let t = (at as i64).div_euclid(86400) * 86400 + hour * 3600 + num(&c[2]) * 60;
        Some(if t as f64 - at >= 43200. {
            t - 86400
        } else if at - t as f64 > 43200. {
            t + 86400
        } else {
            t
        })
    });
    let confidence = if role == Role::Gc && line.len() >= 65 && h.get(4)?.start() == 39 {
        CONF.captures(line).map(|c| c[1][0])
    } else {
        None
    };
    let skimmer = mode == "CW"
        && (matches!(role, Role::Local | Role::Rbn) || orig.ends_with("-#") || report.is_some());
    Some(Spot {
        raw: vec![],
        origin,
        base,
        call,
        hz: khz * 1000.,
        band,
        mode,
        stamp,
        report,
        confidence,
        skimmer,
        at,
        role,
        source: source.into(),
        freq: h.get(2)?.range(),
        name: h.get(3)?.range(),
    })
}
pub fn parse(line: &[u8], source: &str, role: Role, at: f64) -> Option<Spot> {
    let mut o = evidence(line, source, role, at)?;
    o.raw = line.to_vec();
    Some(o)
}
impl Spot {
    pub(super) fn with_wire(&self, wire: &[u8]) -> Obs {
        let mut o = self.clone();
        o.raw = wire.to_vec();
        Arc::new(o)
    }

    pub fn render(&self, hz: f64, call: &str) -> Vec<u8> {
        self.render_wire(&self.raw, hz, call)
    }
    pub(super) fn render_wire(&self, wire: &[u8], hz: f64, call: &str) -> Vec<u8> {
        let mut out = wire.to_vec();
        if call != self.call {
            let mut end = self.name.end;
            while out.get(end) == Some(&b' ') {
                end += 1
            }
            let width = end - self.name.start;
            if call.len() < width {
                out.splice(self.name.start..end, format!("{call:width$}").bytes());
            } else {
                out.splice(self.name.clone(), call.bytes());
            }
        }
        if (hz - self.hz).abs() >= 0.005 {
            out.splice(self.freq.clone(), format!("{:.2}", hz / 1000.).bytes());
        }
        out
    }
}
