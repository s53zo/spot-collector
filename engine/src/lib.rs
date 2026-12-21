//! A single-owner, clock-injected spot filter. Times are UTC seconds.
mod calibration;
mod config;
mod contest;
mod hold;
mod process;
mod store;
mod wire;
pub use calibration::Alignment;
use compact_str::CompactString as S;
pub use config::Config;
use indexmap::IndexMap;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use store::Store;
pub use wire::{parse, Spot, BANDS};
type Label = &'static str;
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Local,
    Rbn,
    #[serde(rename = "gocluster")]
    Gc,
    Cluster,
}
type Obs = Arc<Spot>;
type Id = (u8, S, S);
type Key = (S, S, Id);
type Owner = (S, S, u8);
type Episode = (u8, S);
type HistoryKey = (Episode, S, i64, u64, Option<u64>);
#[derive(Clone, Hash, PartialEq, Eq)]
enum Index {
    Id(Id),
    Bin(u8, S, i64),
}
type Reports = Store<Key, Obs, Index>;
impl Spot {
    fn id(&self) -> Id {
        (self.band, self.mode.clone(), self.call.clone())
    }
    fn key(&self) -> Key {
        (self.source.clone(), self.origin.clone(), self.id())
    }
    fn owner(&self) -> Owner {
        (self.source.clone(), self.origin.clone(), self.band)
    }
    fn hold_key(&self) -> Key {
        (self.source.clone(), self.base.clone(), self.id())
    }
    fn ep(&self) -> Episode {
        (self.band, self.call.clone())
    }
    fn sample_key(&self) -> (Owner, S) {
        (self.owner(), self.call.clone())
    }
}
#[derive(Clone)]
struct Repeat {
    at: f64,
    stamp: Option<i64>,
    hz: f64,
    changes: usize,
    generation: u64,
}
struct Hold {
    obs: Obs,
    deadline: f64,
    reset: bool,
}
struct Sample {
    at: f64,
    hz: f64,
    error: f64,
    refs: Vec<S>,
    authority: f64,
}
struct Point {
    at: f64,
    stamp: i64,
    hz: f64,
}
struct Conflict {
    source: S,
    hz: f64,
    occupant: S,
}
#[derive(Debug, Default, Clone)]
pub struct Decision {
    pub reason: Label,
    pub detail: Label,
    pub basis: Label,
    pub held: bool,
    pub output: Option<Vec<u8>>,
    pub call: S,
    pub hz: f64,
    pub support: usize,
    pub required: usize,
    pub occupant: S,
    pub occupant_support: usize,
    pub repeat: bool,
    pub anchor: Option<f64>,
    pub proposal: f64,
    pub reference: Label,
    pub call_reason: Label,
    pub candidate: S,
    pub call_support: usize,
}
impl Decision {
    fn stop(mut self, reason: Label, held: bool) -> Self {
        self.reason = reason;
        self.held = held;
        self
    }
}
pub type Event = (Arc<Spot>, Decision);
pub struct Engine {
    cfg: Config,
    pub counts: HashMap<Label, usize>,
    last: f64,
    measurements: Reports,
    cw: Reports,
    votes: Reports,
    locals: Reports,
    refs: Reports,
    samples: Store<(Owner, S), Sample, Owner>,
    reject: Store<Owner, Label>,
    retry: Store<Id, (u64, Option<(S, S)>)>,
    history: Store<HistoryKey, Point, Episode>,
    conflicts: Store<(Episode, u64), Conflict, Episode>,
    origins: Store<S, S, S>,
    latest: Store<Id, Obs, Episode>,
    repeats: Store<Id, Repeat, Episode>,
    pending: Store<(Id, i64), Obs, Id>,
    holds: IndexMap<Key, Hold>,
    changes: hold::Changes,
    completed: Vec<Event>,
}
impl Engine {
    pub fn new(c: Config) -> Result<Self, String> {
        c.validate()?;
        let n = c.max_entries;
        let m = c.cw_max_entries;
        let pair = c.pair_window_seconds;
        let ttl = c.reference_ttl_seconds;
        let cw = c.cw_conflict_seconds;
        let vote = c.corroboration_seconds;
        Ok(Self {
            counts: HashMap::new(),
            last: f64::NEG_INFINITY,
            measurements: Store::new(n, pair, false),
            cw: Store::new(m, cw, true),
            votes: Store::new(n, vote, true),
            locals: Store::new(n, pair, false),
            refs: Store::new(n, ttl, false),
            samples: Store::new(n, c.calibration_window_seconds, false),
            reject: Store::new(n, ttl, false),
            retry: Store::new(n, pair, false),
            history: Store::new(m, 900., true),
            conflicts: Store::new(n, cw, true),
            origins: Store::new(n, c.calibration_window_seconds, false),
            latest: Store::new(
                n,
                c.max_age_seconds + c.future_tolerance_seconds + 60.,
                false,
            ),
            repeats: Store::new(n, c.repeat_seconds, true),
            pending: Store::new(n, vote, true),
            holds: IndexMap::new(),
            changes: hold::Changes::default(),
            completed: vec![],
            cfg: c,
        })
    }
    fn inc(&mut self, k: Label) {
        *self.counts.entry(k).or_default() += 1
    }
    pub fn prune(&mut self, t: f64) {
        let back = t < self.last;
        self.last = t;
        let dependencies = (
            self.measurements.len(),
            self.origins.len(),
            self.samples.len(),
        );
        let pending = self.pending.len();
        macro_rules! prune {
            ($($store:ident),*) => {
                $(
                    self.$store.prune(t,back);
                    if self.$store.evictions != 0 {
                        *self.counts.entry("state_evictions").or_default()
                            += std::mem::take(&mut self.$store.evictions);
                    }
                )*
            }
        }
        prune!(
            measurements,
            cw,
            votes,
            locals,
            refs,
            samples,
            reject,
            retry,
            history,
            conflicts,
            origins,
            latest,
            repeats,
            pending
        );
        *self.counts.entry("expired_moves").or_default() += pending - self.pending.len();
        if !self.holds.is_empty()
            && (back
                || dependencies
                    != (
                        self.measurements.len(),
                        self.origins.len(),
                        self.samples.len(),
                    ))
        {
            self.changes.invalidate();
        }
        if back {
            self.samples.discard(|_, v| v.authority > t);
            for h in self.holds.values_mut() {
                h.deadline = t;
                h.reset = true
            }
        }
    }
    pub fn reset(&mut self, source: &str, t: f64) {
        self.changes.invalidate();
        for s in [
            &mut self.measurements,
            &mut self.cw,
            &mut self.votes,
            &mut self.locals,
            &mut self.refs,
        ] {
            s.discard(|k, _| k.0 == source)
        }
        self.pending.discard(|_, v| v.source == source);
        self.reject.discard(|k, _| k.0 == source);
        self.conflicts.discard(|_, v| v.source == source);
        self.history.discard(|k, _| k.1 == source);
        self.samples
            .discard(|k, v| k.0 .0 == source || v.refs.iter().any(|r| r == source));
        self.retry.discard(|_, _| true);
        for h in self.holds.values_mut().filter(|h| h.obs.source == source) {
            h.reset = true;
            h.deadline = h.deadline.min(t)
        }
        self.inc("source_resets")
    }
    pub fn snapshot(&mut self, t: f64) -> HashMap<Label, usize> {
        self.prune(t);
        let mut s = self.counts.clone();
        s.extend([
            ("reference_entries", self.refs.len()),
            ("local_entries", self.locals.len()),
            ("calibration_samples", self.samples.len()),
            ("repeat_entries", self.repeats.len()),
            ("local_receivers", self.origins.len()),
            ("latest_entries", self.latest.len()),
            ("current_pending_moves", self.pending.len()),
            ("receiver_observations", self.measurements.len()),
            ("current_local_call_holds", self.holds.len()),
        ]);
        s
    }
    fn bin(&self, o: &Spot) -> Index {
        Index::Bin(
            o.band,
            o.mode.clone(),
            (o.hz / self.cfg.match_tolerance_hz).floor() as i64,
        )
    }
    fn nearby(&self, s: &Reports, o: &Spot, mode: &str, hz: f64, r: f64) -> Vec<Obs> {
        let w = self.cfg.match_tolerance_hz;
        let low = ((hz - r) / w).floor() as i64;
        let high = ((hz + r) / w).floor() as i64;
        let mut hits = vec![];
        if high.saturating_sub(low) > 64 {
            for (id, v) in s.ordered() {
                if v.band == o.band && v.mode == mode {
                    hits.push((id, v.clone()))
                }
            }
        } else {
            for i in low..=high {
                hits.extend(
                    s.group(&Index::Bin(o.band, mode.into(), i))
                        .map(|(id, v)| (id, v.clone())),
                )
            }
            hits.sort_unstable_by_key(|x| x.0)
        }
        hits.into_iter()
            .map(|x| x.1)
            .filter(|v| (v.hz - hz).abs() <= r)
            .collect()
    }
}

#[cfg(test)]
mod differential;

#[cfg(test)]
mod stress {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "dense population stress, use cargo test -p spot-engine --release stress:: -- --ignored --nocapture"]
    fn sliding_windows_and_source_dependencies() {
        let mut engine = Engine::new(Config::default()).unwrap();
        let start = Instant::now();
        for i in 0..4096 {
            let b = format!(
                "DX de RX{i}-#: {:.6} S53M CW 10 dB 0000Z",
                14020. + i as f64 * 0.00005
            );
            engine.process("rbn", Role::Rbn, b.as_bytes(), 1., false);
        }
        let fill = start.elapsed();
        assert_eq!(engine.measurements.len(), 4096);
        assert!(engine.samples.len() > 1000);
        assert!(engine.samples.values().all(|v| v.refs.len() == 1));
        assert!(engine.cw.values().all(|v| v.raw.is_empty()));
        let start = Instant::now();
        for i in 0..100 {
            let b = format!("DX de RX{i}-#: 14020 S53M CW 10 dB 0000Z");
            engine.process("rbn", Role::Rbn, b.as_bytes(), 1., false);
        }
        eprintln!(
            "4096 receivers, fill {fill:?}, 100 dense updates {:?}",
            start.elapsed()
        );
        engine.reset("rbn", 2.);
        assert_eq!(engine.samples.len(), 0);
        assert_eq!(engine.cw.len(), 0);
    }

    #[test]
    #[ignore = "mixed local workload, use cargo test -p spot-engine --release stress:: -- --ignored --nocapture"]
    fn unrelated_traffic_with_512_pending_locals() {
        let mut e = Engine::new(Config::default()).unwrap();
        for i in 0..512 {
            let freq = 28010 + i * 2;
            let ext = format!("DX de EXT-#: {freq} K{i:03}AA CW 10 dB 0000Z");
            let local = format!("DX de RX-#: {freq} L{i:03}AA CW 10 dB 0000Z");
            e.process("r", Role::Rbn, ext.as_bytes(), 0., false);
            e.process("l", Role::Local, local.as_bytes(), 0., false);
        }
        assert_eq!(e.holds.len(), 512);
        assert!(e.drain(0., false).is_empty());
        let start = Instant::now();
        for i in 0..10000 {
            let t = 1. + i as f64 / 10000.;
            assert!(e.drain(t, false).is_empty());
            e.process(
                "r",
                Role::Rbn,
                b"DX de OTHER-#: 21022 W1XYZ CW 10 dB 0000Z",
                t,
                false,
            );
            assert!(e.drain(t, false).is_empty());
        }
        eprintln!(
            "10000 reports with 512 unrelated pending local calls {:?}",
            start.elapsed()
        );
        assert_eq!(e.drain(3., false).len(), 512);
    }
}
