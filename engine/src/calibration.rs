use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
#[derive(Clone)]
pub(super) struct Group {
    pub hz: f64,
    pub gc: bool,
    pub members: Vec<Obs>,
    stamp: i64,
}
impl Group {
    pub fn basis(&self, raw: Label) -> Label {
        if self.gc {
            "gocluster"
        } else {
            raw
        }
    }
    fn rank(&self) -> (usize, i64) {
        (self.members.len(), self.stamp)
    }
}
impl Engine {
    pub(super) fn groups(
        &self,
        pop: &[Obs],
        subject: Option<&Spot>,
        movement: Option<&Repeat>,
        now: f64,
    ) -> Vec<Group> {
        let c = &self.cfg;
        let mut latest = HashMap::<&str, &Obs>::new();
        for o in pop {
            let Some(stamp) = o.stamp else { continue };
            if o.mode == "UNKNOWN" {
                continue;
            }
            if let Some(s) = subject {
                if o.base == s.base
                    || s.stamp
                        .is_none_or(|t| (stamp - t).abs() as f64 > c.pair_window_seconds)
                    || (o.at - s.at).abs() > c.pair_window_seconds
                    || (o.hz - s.hz).abs() > c.calibration_match_tolerance_hz
                {
                    continue;
                }
            }
            let rank = |a: &Obs| (a.stamp, a.at, a.role == Role::Gc);
            let old = latest.entry(&o.base).or_insert(o);
            if rank(o) > rank(old) {
                *old = o
            }
        }
        if latest.len() < 2 {
            return vec![];
        }
        let mut vals: Vec<_> = latest
            .values()
            .map(|&o| {
                let adjustment = if movement.is_some() && o.role != Role::Cluster {
                    self.offset(&o.owner(), now, f64::INFINITY)
                        .unwrap_or_default()
                } else {
                    0.
                };
                (o.hz - adjustment, o)
            })
            .collect();
        vals.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.base.cmp(&b.1.base)));
        let mut stamps: Vec<_> = vals.iter().map(|v| v.1.stamp.unwrap()).collect();
        stamps.sort_unstable();
        stamps.dedup();
        let mut out: Vec<Group> = vec![];
        for stamp in stamps {
            let a: Vec<_> = vals
                .iter()
                .copied()
                .filter(|v| (v.1.stamp.unwrap() - stamp).abs() as f64 <= c.pair_window_seconds)
                .collect();
            let mut right = 0;
            let mut prior = 0;
            // Monotone queues preserve the leftmost GC on ties, including equal stamps.
            let mut times = std::collections::VecDeque::<usize>::new();
            let mut gc_indices = std::collections::VecDeque::<usize>::new();
            let rank = |i: usize| (a[i].1.stamp, a[i].1.at);
            let mut summaries = [Vec::new(), Vec::new()];
            for left in 0..a.len() {
                while right < a.len() && a[right].0 - a[left].0 <= c.corroboration_tolerance_hz {
                    while times
                        .back()
                        .is_some_and(|&j| a[j].1.stamp < a[right].1.stamp)
                    {
                        times.pop_back();
                    }
                    times.push_back(right);
                    if a[right].1.role == Role::Gc {
                        while gc_indices.back().is_some_and(|&j| rank(j) < rank(right)) {
                            gc_indices.pop_back();
                        }
                        gc_indices.push_back(right);
                    }
                    right += 1
                }
                if right == prior || right - left < 2 {
                    continue;
                }
                prior = right;
                let b = &a[left..right];
                let mid = b.len() / 2;
                while times.front().is_some_and(|&j| j < left) {
                    times.pop_front();
                }
                while gc_indices.front().is_some_and(|&j| j < left) {
                    gc_indices.pop_front();
                }
                let gc = gc_indices.front().map(|&j| a[j]);
                let hz = gc.map_or_else(
                    || {
                        if b.len() % 2 == 1 {
                            b[mid].0
                        } else {
                            (b[mid - 1].0 + b[mid].0) / 2.
                        }
                    },
                    |x| x.0,
                );
                let when = a[times[0]].1.stamp.unwrap();
                if movement.is_some_and(|p| {
                    (hz - p.hz).abs() <= c.move_tolerance_hz || Some(when) < p.stamp
                }) {
                    continue;
                }
                summaries[gc.is_some() as usize].push((left, right, hz, when));
            }
            let mut descriptors = vec![];
            for list in summaries.iter().filter(|v| !v.is_empty()) {
                descriptors.push(*list.iter().min_by(|a, b| a.2.total_cmp(&b.2)).unwrap());
                descriptors.push(
                    *list
                        .iter()
                        .rev()
                        .max_by(|a, b| a.2.total_cmp(&b.2))
                        .unwrap(),
                );
                descriptors.push(*list.iter().rev().max_by_key(|x| (x.1 - x.0, x.3)).unwrap());
            }
            descriptors.sort_by_key(|v| v.0);
            descriptors.dedup();
            for (l, r, hz, stamp) in descriptors {
                let b = &a[l..r];
                if out.iter().any(|g| {
                    g.members.len() == b.len()
                        && g.members.iter().zip(b).all(|(m, x)| Arc::ptr_eq(m, x.1))
                }) {
                    continue;
                }
                out.push(Group {
                    hz,
                    stamp,
                    gc: b.iter().any(|x| x.1.role == Role::Gc),
                    members: b.iter().map(|v| v.1.clone()).collect(),
                })
            }
        }
        out
    }
    pub(super) fn choose<'a>(&self, groups: &'a [Group]) -> Option<&'a Group> {
        let gc = groups.iter().any(|g| g.gc);
        let mut iter = groups.iter().filter(|g| g.gc == gc);
        let mut best = iter.next()?;
        let (mut lo, mut hi) = (best.hz, best.hz);
        for g in iter {
            lo = lo.min(g.hz);
            hi = hi.max(g.hz);
            if g.rank() > best.rank() {
                best = g
            }
        }
        (hi - lo <= self.cfg.corroboration_tolerance_hz).then_some(best)
    }
    pub(super) fn learn(&mut self, pop: &[Obs], o: &Obs, now: f64) -> Option<(f64, Label)> {
        let mut selected = None;
        let groups = self.groups(pop, None, None, now);
        let mut hash = DefaultHasher::new();
        for g in &groups {
            (g.hz.to_bits(), g.gc, g.members.len().min(4), g.stamp).hash(&mut hash);
            if g.members.len() <= 3 {
                let mut bases: Vec<_> = g.members.iter().map(|v| &v.base).collect();
                bases.sort();
                bases.hash(&mut hash)
            }
        }
        let sig = hash.finish();
        let mut cursor = self
            .retry
            .get(&o.id())
            .filter(|p| p.0 == sig)
            .and_then(|p| p.1.clone());
        let mut subjects = vec![o];
        if !groups.is_empty() {
            let mut waiting: Vec<_> = pop
                .iter()
                .filter(|v| {
                    !Arc::ptr_eq(o, v)
                        && v.role != Role::Cluster
                        && self.samples.get(&v.sample_key()).is_none()
                })
                .collect();
            waiting.sort_by(|a, b| (&a.source, &a.origin).cmp(&(&b.source, &b.origin)));
            let mut start = waiting.partition_point(|v| {
                cursor
                    .as_ref()
                    .is_some_and(|p| (&v.source, &v.origin) <= (&p.0, &p.1))
            });
            if start == waiting.len() {
                start = 0
            }
            for v in waiting
                .into_iter()
                .skip(start)
                .take(self.cfg.calibration_retry_batch)
            {
                cursor = Some((v.source.clone(), v.origin.clone()));
                subjects.push(v)
            }
        }
        self.retry.put(o.id(), (sig, cursor), now, []);
        for s in subjects {
            if s.role == Role::Cluster {
                continue;
            }
            let groups = self.groups(pop, Some(s), None, now);
            if let Some(g) = self.choose(&groups) {
                if Arc::ptr_eq(s, o) {
                    selected = Some((g.hz, g.basis("corroborated")))
                }
                let error = s.hz - g.hz;
                if error.abs() <= self.cfg.calibration_max_offset_hz {
                    if !self.holds.is_empty() {
                        self.changes.training(&s.owner());
                        if let Some((key, _)) = self.samples.displaced(&s.sample_key()) {
                            self.changes.training(&key.0)
                        }
                    }
                    self.samples.put(
                        s.sample_key(),
                        Sample {
                            at: s.at,
                            hz: s.hz,
                            error,
                            refs: {
                                let mut refs = vec![];
                                for m in &g.members {
                                    if refs.last() != Some(&m.source) {
                                        refs.push(m.source.clone())
                                    }
                                }
                                refs.sort_unstable();
                                refs.dedup();
                                refs.shrink_to_fit();
                                refs
                            },
                            authority: g.members.iter().fold(s.at, |t, v| t.max(v.at)),
                        },
                        s.at,
                        [s.owner()],
                    );
                    continue;
                }
            }
            let mut reason = "frequency";
            if groups.is_empty() {
                let others: Vec<_> = pop.iter().filter(|v| v.base != s.base).collect();
                reason = if others.is_empty() && pop.len() > 1 {
                    "self"
                } else if others.len() < 2 {
                    "missing-reference"
                } else {
                    let timely: Vec<_> = others
                        .iter()
                        .filter(|v| {
                            v.stamp.zip(s.stamp).is_some_and(|(a, b)| {
                                (a - b).abs() as f64 <= self.cfg.pair_window_seconds
                            })
                        })
                        .collect();
                    if timely.len() < 2 {
                        "time"
                    } else if timely
                        .iter()
                        .filter(|v| (v.hz - s.hz).abs() <= self.cfg.calibration_match_tolerance_hz)
                        .count()
                        < 2
                    {
                        "frequency"
                    } else {
                        "missing-reference"
                    }
                };
            } else if self.choose(&groups).is_none() {
                reason = "ambiguous-reference"
            }
            self.reject.put(s.owner(), reason, now, []);
            self.inc(match reason {
                "frequency" => "alignment_rejected_frequency",
                "time" => "alignment_rejected_time",
                "self" => "alignment_rejected_self",
                "ambiguous-reference" => "alignment_rejected_ambiguous_reference",
                _ => "alignment_rejected_missing_reference",
            })
        }
        selected
    }
    pub(super) fn offset(&self, k: &Owner, now: f64, before: f64) -> Option<f64> {
        let c = &self.cfg;
        let mut usable = self
            .samples
            .group(k)
            .map(|x| x.1)
            .filter(|s| now - s.at <= c.reference_ttl_seconds && s.authority < before);
        let first = usable.next()?;
        let (mut low, mut high, mut start, mut end) = (first, first, first.at, first.at);
        let mut errors = vec![first.error];
        for s in usable {
            if s.hz < low.hz {
                low = s
            }
            if s.hz > high.hz {
                high = s
            }
            start = start.min(s.at);
            end = end.max(s.at);
            errors.push(s.error)
        }
        let span = high.hz - low.hz;
        if errors.len() < c.calibration_min_calls
            || end - start < c.calibration_min_span_seconds
            || span < c.calibration_min_span_hz
        {
            return None;
        }
        errors.sort_unstable_by(f64::total_cmp);
        let center = (errors[(errors.len() - 1) / 2] + errors[errors.len() / 2]) / 2.;
        let u = c.calibration_uncertainty_hz;
        if (center - errors[0]).max(errors.last()? - center) > c.calibration_max_scatter_hz + u
            || ((high.error - low.error).abs() - 2. * u).max(0.) / span * 1e6
                > c.calibration_max_slope_ppm
        {
            return None;
        }
        Some(center)
    }
}

#[derive(Debug, serde::Serialize)]
pub struct Alignment {
    pub source: S,
    pub receiver: S,
    pub band: Label,
    pub state: Label,
    pub samples: usize,
    pub retained_samples: usize,
    pub required: usize,
    pub offset_hz: Option<f64>,
    pub last_match_age_seconds: Option<f64>,
    pub rejection_reason: Label,
}
impl Engine {
    pub fn alignment(&mut self, now: f64, sources: &[&str]) -> Vec<Alignment> {
        self.prune(now);
        let owners: std::collections::BTreeSet<_> = self
            .measurements
            .values()
            .map(|o| o.owner())
            .chain(self.samples.all_keys().map(|k| k.0.clone()))
            .filter(|k| sources.contains(&k.0.as_str()))
            .collect();
        let mut rows = vec![];
        for k in owners {
            rows.push(self.owner_alignment(k, now))
        }
        for &source in sources {
            if !rows.iter().any(|r| r.source == source) {
                rows.push(Alignment {
                    source: source.into(),
                    receiver: "--".into(),
                    band: "--",
                    state: "No data",
                    samples: 0,
                    retained_samples: 0,
                    required: self.cfg.calibration_min_calls,
                    offset_hz: None,
                    last_match_age_seconds: None,
                    rejection_reason: "no-observations",
                })
            }
        }
        rows
    }
}

impl Engine {
    pub fn receiver_alignment(&self, o: &Spot, now: f64) -> Alignment {
        self.owner_alignment(o.owner(), now)
    }
    fn owner_alignment(&self, k: Owner, now: f64) -> Alignment {
        let c = &self.cfg;
        let mut retained = 0;
        let mut samples = 0;
        let mut last = f64::NEG_INFINITY;
        let mut first = f64::INFINITY;
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for (_, s) in self.samples.group(&k) {
            retained += 1;
            last = last.max(s.at);
            if now - s.at <= c.reference_ttl_seconds {
                samples += 1;
                first = first.min(s.at);
                low = low.min(s.hz);
                high = high.max(s.hz)
            }
        }
        let offset = self.offset(&k, now, f64::INFINITY);
        let (state, reason) = if offset.is_some() {
            ("Ready", "")
        } else if retained > 0 && samples == 0 {
            ("Expired", "reference-expired")
        } else if samples < c.calibration_min_calls {
            (
                "Collecting",
                self.reject.get(&k).copied().unwrap_or("insufficient-calls"),
            )
        } else if last - first < c.calibration_min_span_seconds
            || high - low < c.calibration_min_span_hz
        {
            ("Checking", "insufficient-time/frequency-span")
        } else {
            ("Unsettled", "scatter-or-scale")
        };
        Alignment {
            source: k.0,
            receiver: k.1,
            band: BANDS[k.2 as usize].2,
            state,
            samples,
            retained_samples: retained,
            required: c.calibration_min_calls,
            offset_hz: offset.map(|v| -v),
            last_match_age_seconds: (retained > 0).then_some(now - last),
            rejection_reason: reason,
        }
    }
}
