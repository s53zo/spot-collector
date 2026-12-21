use super::*;
fn strength(mut reports: Vec<(f64, S, bool)>, r: f64) -> (usize, usize) {
    reports.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut bases = HashMap::<&S, usize>::new();
    let mut active = 0;
    let mut left = 0;
    let mut best = (0, 0);
    for (hz, base, fresh) in &reports {
        *bases.entry(base).or_default() += 1;
        active += *fresh as usize;
        while hz - reports[left].0 > r {
            let (_, old, recent) = &reports[left];
            let n = bases.get_mut(old).unwrap();
            *n -= 1;
            if *n == 0 {
                bases.remove(old);
            }
            active -= *recent as usize;
            left += 1;
        }
        let count = bases.len();
        if count >= 2 {
            let need = if active == 0 {
                2
            } else {
                match count {
                    2..=4 => 2,
                    5..=15 => 3,
                    16..=30 => 4,
                    _ => 5,
                }
            };
            best = best.max((need, count))
        }
    }
    best
}
impl Engine {
    fn fresh(&self, o: &Spot, t: f64) -> bool {
        let window = self.cfg.cw_conflict_seconds;
        o.stamp.is_some_and(|s| {
            let age = t - s as f64;
            (0.0..window).contains(&(t - o.at))
                && (0.0..window + 60.).contains(&age)
                && age <= self.cfg.max_age_seconds
        })
    }
    pub(super) fn record_cw(&mut self, o: &Obs, prior: Option<&Obs>) {
        let Some(stamp) = o.stamp else { return };
        if !o.skimmer {
            return;
        }
        self.cw.put(o.key(), o.clone(), o.at, [self.bin(o)]);
        if self.cfg.contest_cw && self.fresh(o, o.at) {
            let mut key = (o.ep(), o.source.clone(), stamp, o.hz.to_bits(), None);
            if self.history.get(&key).is_some() {
                if !prior.is_some_and(|v| v.skimmer && (v.hz - o.hz).abs() > 300.) {
                    return;
                }
                key.4 = Some(o.at.to_bits())
            }
            self.history.put(
                key,
                Point {
                    at: o.at,
                    stamp,
                    hz: o.hz,
                },
                o.at,
                [o.ep()],
            );
        }
    }
    fn activity(&self, o: &Spot, before: f64) -> (bool, bool) {
        let stamp = o.stamp.unwrap();
        let mut points: Vec<_> = self
            .history
            .group(&o.ep())
            .map(|x| x.1)
            .filter(|p| p.at <= o.at && p.at < before && (0..900).contains(&(stamp - p.stamp)))
            .collect();
        points.sort_by(|a, b| (a.stamp, a.at).partial_cmp(&(b.stamp, b.at)).unwrap());
        let mut channels: Vec<f64> = vec![];
        let mut previous = None;
        let mut returned = false;
        let mut owner = false;
        for p in points {
            if !returned {
                let i = if let Some(i) = channels.iter().position(|f| (f - p.hz).abs() <= 300.) {
                    returned = previous != Some(i);
                    i
                } else {
                    channels.push(p.hz);
                    channels.len() - 1
                };
                previous = Some(i);
            }
            if (p.hz - o.hz).abs() > 125. {
                owner = false
            } else if p.stamp < stamp && (90.0..=300.).contains(&(o.at - p.at)) {
                owner = true
            }
        }
        (owner, channels.len() >= 4 && !returned)
    }
    pub(super) fn contest(
        &mut self,
        o: &Spot,
        d: &mut Decision,
        now: f64,
        before: f64,
    ) -> Option<Label> {
        let r = self.cfg.cw_conflict_hz;
        let contest = self.cfg.contest_cw;
        let fresh = self.fresh(o, now);
        let mut calls = IndexMap::<S, Vec<_>>::new();
        let mut votes = HashSet::new();
        let mut discovery = HashSet::new();
        for v in self.nearby(
            &self.cw,
            o,
            &o.mode,
            d.hz,
            if contest { r.max(300.) } else { r },
        ) {
            if v.at >= before || !self.fresh(&v, now) {
                continue;
            }
            let dist = (v.hz - d.hz).abs();
            let age = (now - v.at).max(now - v.stamp.unwrap() as f64 - 59.);
            if o.call == v.call && fresh {
                let sep = dist.max((v.hz - o.hz).abs());
                if sep <= r {
                    votes.insert(v.base.clone());
                }
                if contest && age < 120. && sep <= 300. {
                    discovery.insert(v.base.clone());
                }
            } else if v.call != o.call && dist <= r {
                calls
                    .entry(v.call.clone())
                    .or_default()
                    .push((v.hz, v.base.clone(), age < 60.))
            }
        }
        let mut best = (0, 0);
        for (call, v) in calls {
            let score = strength(v, r);
            if score > best {
                best = score;
                d.occupant = call
            }
        }
        let held = self
            .conflicts
            .group(&o.ep())
            .find(|x| (x.1.hz - d.hz).abs() <= r)
            .map(|x| x.1.occupant.clone());
        if best.0 == 0 {
            if let Some(call) = &held {
                best.0 = 2;
                d.occupant = call.clone()
            }
        }
        if votes.len() < best.0 {
            if held.is_none() {
                self.conflicts.put(
                    (o.ep(), d.hz.to_bits()),
                    Conflict {
                        source: o.source.clone(),
                        occupant: d.occupant.clone(),
                        hz: d.hz,
                    },
                    o.at,
                    [o.ep()],
                )
            }
            d.support = votes.len();
            d.required = best.0;
            d.occupant_support = best.1;
            self.inc("cw_conflicts_held");
            return Some("cw-conflict-unconfirmed");
        }
        d.occupant.clear();
        if contest {
            let (owner, hopping) = if fresh {
                self.activity(o, before)
            } else {
                (false, false)
            };
            if !owner && (hopping || discovery.len() < 2) {
                d.support = discovery.len();
                d.required = 2;
                self.inc("cw_contest_held");
                return Some(if hopping {
                    "cw-hopping"
                } else {
                    "cw-awaiting-confirmation"
                });
            }
        }
        None
    }
}
