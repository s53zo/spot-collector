use super::*;
use std::fmt::Write;
fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m {}s", s / 3600, s / 60 % 60, s % 60),
    }
}
fn count(n: usize) -> String {
    let raw = n.to_string();
    let mut out = String::new();
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c)
    }
    out
}
fn plain(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_graphic() || c == ' ' {
            out.push(c)
        } else {
            out.extend(c.escape_default())
        }
    }
    out
}
impl Relay {
    pub(super) fn status(&mut self, long: bool) -> String {
        let now = epoch();
        let counts = self.engine.snapshot(now);
        let n = |k: &str| counts.get(k).copied().unwrap_or_default();
        let c = |k: &str| count(n(k));
        let cfg = &self.cfg;
        let p = &cfg.spot_processing;
        let uptime = duration(self.start.elapsed());
        let port = cfg.listen_port;
        let clients = count(self.clients.len());
        let drops = count(self.stats.drops);
        if !long {
            let enabled = cfg.servers.iter().filter(|s| s.enabled).count();
            let down: Vec<_> = cfg
                .servers
                .iter()
                .zip(&self.links)
                .filter(|(s, l)| s.enabled && l.up.is_none())
                .map(|(s, _)| plain(&s.name))
                .collect();
            let up = enabled - down.len();
            let mut down = down.join(", ");
            if down.len() > 80 {
                down.truncate(77);
                down += "..."
            }
            if !down.is_empty() {
                down = " | Down: ".to_string() + &down
            }
            return format!("Spot Collector | Up {uptime} | Port {port} | Clients {clients} | Processing {}\nFeeds TCP up: {up}/{enabled}{down}\nSpots: parsed {} | selected {} | repeats {}\nChanges evaluated: freq {} | calls {} | holds now {} | queue drops {drops}\nTotals since startup; selected is not receipt. Type longstatus for details.\n",if p.enabled{"ON"}else{"OFF"},c("parsed_spots"),c("delivered_spots"),c("suppressed_repeats"),c("frequency_corrections"),c("callsign_corrections"),c("current_local_call_holds"));
        }
        let mut text = String::new();
        macro_rules! row{($($arg:tt)*)=>{writeln!(text,$($arg)*).unwrap()}}
        row!("Spot Collector Status\n=====================\nUptime: {uptime} | Listen: {port} | Primary: {}",plain(&cfg.servers[0].name));
        row!(
            "Clients: {clients} | Queue-full disconnects: {drops} | Processing: {}",
            if p.enabled {
                "enabled"
            } else {
                "disabled (bypass)"
            }
        );
        row!(
            "\nSpot flow (process lifetime)\n  Received lines: {} (all lines) | Parsed spots: {}",
            c("received_lines"),
            c("parsed_spots")
        );
        row!(
            "  Selected: {} | Repeats suppressed: {} | Rejected: {}",
            c("delivered_spots"),
            c("suppressed_repeats"),
            count(n("stale_spots") + n("out_of_order_spots") + n("undated_frequency_conflicts"))
        );
        row!(
            "  Rejected details: stale/future {}, out of order {}, undated move {}",
            c("stale_spots"),
            c("out_of_order_spots"),
            c("undated_frequency_conflicts")
        );
        row!("  Selected = admitted for client fanout; client receipt is not measured.");
        row!("\nSpot changes (evaluated before repeat suppression)\n  Frequency corrections: {} | Callsign corrections: {}",c("frequency_corrections"),c("callsign_corrections"));
        row!(
            "  Correction unavailable: {} | Selected frequency moves: {}",
            c("correction_unavailable"),
            c("frequency_change_updates")
        );
        row!("  Correction counts can include spots subsequently suppressed as repeats.");
        row!(
            "  CW reports held for a competing callsign: {}",
            c("cw_conflicts_held")
        );
        row!(
            "  Contest CW filter: {} | Reports held: {}",
            if p.contest_cw { "on" } else { "off" },
            c("cw_contest_held")
        );
        row!(
            "  Local call checks: held now {} | Held {} | Corrected {} | Released {}",
            c("current_local_call_holds"),
            c("local_call_held"),
            c("local_call_corrected"),
            c("local_call_released")
        );
        row!(
            "  Local hold deadlines: {} | Hold overflows: {} | Delay: {} s",
            c("local_call_expired"),
            c("local_call_overflow"),
            p.local_call_hold_seconds
        );
        row!(
            "  Movement proposals: pending now {} | Confirmed {} | Expired {} | Conflicts {}",
            c("current_pending_moves"),
            c("confirmed_moves"),
            c("expired_moves"),
            c("move_conflicts")
        );
        row!(
            "  Corroboration: 2 distinct receivers | Agreement: {} Hz | Window: {} s",
            p.corroboration_tolerance_hz,
            p.corroboration_seconds
        );
        row!(
            "  Repeat window: {} s | Move tolerance: {} Hz | Max updates: {}",
            p.repeat_seconds,
            p.move_tolerance_hz,
            p.max_changes
        );
        row!("\nReceiver frequency alignment");
        let sources: Vec<_> = cfg
            .servers
            .iter()
            .filter(|s| s.enabled && s.role != Some(spot_engine::Role::Cluster))
            .map(|s| s.name.as_str())
            .collect();
        let mut rows = self.engine.alignment(now, &sources);
        rows.sort_by(|a, b| {
            (a.state != "Ready", b.samples)
                .cmp(&(b.state != "Ready", a.samples))
                .then_with(|| {
                    a.last_match_age_seconds
                        .unwrap_or(f64::INFINITY)
                        .total_cmp(&b.last_match_age_seconds.unwrap_or(f64::INFINITY))
                })
        });
        if rows.is_empty() {
            row!("  No receiver alignment observations yet.")
        } else {
            row!("  Source  Receiver  Band  State  Usable  Retained  Adjustment  Last match")
        }
        for a in rows.iter().take(40) {
            row!(
                "  {}  {}  {}  {}  {}/{}  {}  {}  {}",
                plain(&a.source),
                a.receiver,
                a.band,
                a.state,
                a.samples,
                a.required,
                a.retained_samples,
                a.offset_hz
                    .map_or("n/a".into(), |v| format!("{:+.1} Hz", v + 0.)),
                a.last_match_age_seconds
                    .map_or("never".into(), |v| format!("{v:.1}s"))
            );
            if a.samples != a.retained_samples || !a.rejection_reason.is_empty() {
                row!(
                    "    Evidence: {} | Excluded samples: {}",
                    if a.rejection_reason.is_empty() {
                        "qualified"
                    } else {
                        a.rejection_reason
                    },
                    a.retained_samples - a.samples
                )
            }
        }
        if rows.len() > 40 {
            row!(
                "  Showing 40 of {} receiver/band rows; {} omitted.",
                rows.len(),
                rows.len() - 40
            )
        }
        row!("  Relative to qualified references; corroborated GoCluster data has priority.\n  Usable = fresh distinct calls / required; retained may include stale or excluded samples.\n  Adjustment is added to this receiver/representation only; n/a is not zero.");
        row!("  Alignment match rejections (evaluations): self/mirror {} | No reference {} | Ambiguous {}",c("alignment_rejected_self"),c("alignment_rejected_missing_reference"),c("alignment_rejected_ambiguous_reference"));
        row!(
            "  Match rejections: time {} | Frequency {}",
            c("alignment_rejected_time"),
            c("alignment_rejected_frequency")
        );
        row!("\nFeeds (process lifetime)\n  Source  Role  State  Parsed  Selected  Repeats  Rejected  Last spot");
        for (s, l) in cfg.servers.iter().zip(&self.links) {
            row!(
                "  {}  {}  {}  {}  {}  {}  {}  {}",
                plain(&s.name),
                json!(s.role).as_str().unwrap(),
                if !s.enabled {
                    "Disabled"
                } else if l.login {
                    "Login sent"
                } else if l.up.is_some() {
                    "TCP up"
                } else {
                    "Down"
                },
                count(l.parsed),
                count(l.selected),
                count(l.repeats),
                count(l.rejected),
                l.last
                    .map_or("-".into(), |t| format!("{} ago", duration(t.elapsed())))
            );
            row!(
                "    Address: {} | Direction: {} | Up: {}",
                plain(&s.address),
                s.direction,
                l.up.map_or("-".into(), |t| duration(t.elapsed()))
            )
        }
        row!("\nEvidence: references {} | Raw observations {} | Receiver reports {} | Alignment samples {}",c("reference_entries"),c("local_entries"),c("receiver_observations"),c("calibration_samples"));
        row!(
            "Retained repeat keys: {} | Capacity evictions: {} | Source resets: {}",
            c("repeat_entries"),
            c("state_evictions"),
            c("source_resets")
        );
        row!(
            "Queue high water: {} | Input backlog high: {} | Client errors: {} | Lost commands: {}",
            self.stats.queue,
            self.stats.backlog,
            self.stats.errors,
            self.stats.commands_lost
        );
        row!("\nSpot outcome and feed processing counts exclude history and processing bypass.\nLast spot reports source activity, including activity while processing is bypassed.");
        text
    }
}
