use super::*;
fn edit_one(a: &str, b: &str) -> bool {
    if a.len() > b.len() {
        return edit_one(b, a);
    }
    if a.len() == b.len() {
        return a.bytes().zip(b.bytes()).filter(|(x, y)| x != y).count() == 1;
    }
    if b.len() - a.len() != 1 {
        return false;
    }
    let i = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    a[i..] == b[i + 1..]
}
fn known<V>(store: &Store<Id, V, Episode>, ep: &Episode) -> Vec<Id> {
    store
        .keys(ep)
        .into_iter()
        .filter(|k| k.1 != "UNKNOWN")
        .collect()
}
impl Engine {
    fn stale(&self, o: &Spot, t: f64) -> bool {
        o.stamp.is_some_and(|s| {
            t - s as f64 > self.cfg.max_age_seconds
                || s as f64 - t > self.cfg.future_tolerance_seconds
        })
    }
    pub fn process(
        &mut self,
        source: &str,
        role: Role,
        line: &[u8],
        now: f64,
        history: bool,
    ) -> Decision {
        self.inc("received_lines");
        let pass = || Decision {
            reason: "pass",
            basis: "-",
            output: Some(line.to_vec()),
            ..Default::default()
        };
        let reject = |detail| Decision {
            detail,
            reason: "rejected",
            basis: "-",
            ..Default::default()
        };
        if history || !self.cfg.enabled {
            return pass();
        }
        self.prune(now);
        let Some(spot) = wire::evidence(line, source, role, now) else {
            return pass();
        };
        let o = Arc::new(spot);
        self.inc("parsed_spots");
        if self.stale(&o, now) {
            self.inc("stale_spots");
            return reject("stale");
        }
        let mut allow = true;
        if role == Role::Local
            && self
                .holds
                .get(&o.hold_key())
                .is_some_and(|h| h.reset || now >= h.deadline)
        {
            if self.completed.len() < self.cfg.max_entries {
                let h = self.holds.shift_remove(&o.hold_key()).unwrap();
                let e = self.release(h, now);
                self.completed.push(e)
            } else {
                self.inc("local_call_overflow");
                allow = false
            }
        }
        let id = o.id();
        let ep = o.ep();
        let mut latest = self.latest.get(&id).cloned();
        let modes = known(&self.latest, &ep);
        let other = if o.mode == "UNKNOWN" && modes.len() == 1 {
            self.latest.get(&modes[0])
        } else if o.mode != "UNKNOWN" && (modes.is_empty() || modes == [id.clone()]) {
            self.latest.get(&(o.band, "UNKNOWN".into(), o.call.clone()))
        } else {
            None
        };
        if other.and_then(|v| v.stamp) > latest.as_ref().and_then(|v| v.stamp) {
            latest = other.cloned()
        }
        if let Some(p) = &latest {
            if o.stamp.is_none() && (o.hz - p.hz).abs() >= 0.005 {
                self.inc("undated_frequency_conflicts");
                return reject("undated-frequency-conflict");
            }
            if o.stamp.is_some() && o.stamp < p.stamp {
                self.inc("out_of_order_spots");
                return reject("out-of-order");
            }
        }
        if o.stamp.is_some() {
            self.latest.put(id.clone(), o.clone(), now, [ep])
        }
        self.record_cw(&o, latest.as_ref());
        let index = Index::Id(id);
        self.measurements
            .put(o.key(), o.clone(), now, [index.clone(), self.bin(&o)]);
        self.votes.put(o.key(), o.clone(), now, [index.clone()]);
        if role == Role::Local {
            self.origins
                .put(o.origin.clone(), o.base.clone(), now, [o.base.clone()])
        }
        match role {
            Role::Local | Role::Rbn => self.locals.put(o.key(), o.clone(), now, []),
            Role::Gc => self.refs.put(o.key(), o.clone(), now, []),
            _ => (),
        }
        let pop: Vec<_> = self
            .measurements
            .group(&index)
            .map(|x| x.1.clone())
            .collect();
        let current = self.learn(&pop, &o, now);
        self.select(&o, now, allow, false, f64::INFINITY, (line, current))
    }
    fn local(
        &self,
        o: &Spot,
        hz: f64,
        now: f64,
        before: f64,
    ) -> (Label, S, usize, Option<calibration::Group>) {
        if o.mode != "CW" || o.call.len() <= 3 || o.call.contains('/') || o.stamp.is_none() {
            return ("local-call-ineligible", S::default(), 0, None);
        }
        let mut calls = IndexMap::<S, Vec<Obs>>::new();
        let r = self.cfg.local_call_tolerance_hz;
        for mode in ["CW", "UNKNOWN"] {
            for v in self.nearby(&self.measurements, o, mode, hz, r) {
                if v.role == Role::Local
                    || v.base == o.base
                    || self.origins.group(&v.base).next().is_some()
                    || v.at >= before
                    || !(0.0..=self.cfg.pair_window_seconds).contains(&(now - v.at))
                    || v.stamp.is_none_or(|t| {
                        (t - o.stamp.unwrap()).abs() as f64 > self.cfg.pair_window_seconds
                    })
                {
                    continue;
                }
                if v.call == o.call {
                    return ("local-call-original-supported", o.call.clone(), 1, None);
                }
                if v.mode == "CW"
                    && v.call.len() > 3
                    && !v.call.contains('/')
                    && (v.role != Role::Gc || v.call.len() < 10)
                    && edit_one(&o.call, &v.call)
                {
                    calls.entry(v.call.clone()).or_default().push(v)
                }
            }
        }
        let mut confirmed = vec![];
        let mut support = 0;
        for (call, refs) in &calls {
            support = support.max(refs.iter().map(|v| &v.base).collect::<HashSet<_>>().len());
            if let Some(g) = self
                .choose(&self.groups(refs, None, None, now))
                .filter(|g| (g.hz - hz).abs() <= r)
            {
                confirmed.push((call.clone(), g.clone()))
            }
        }
        if confirmed.len() == 1 {
            let (call, g) = confirmed.pop().unwrap();
            return ("local-call-corrected", call, g.members.len(), Some(g));
        }
        let reason = if confirmed.len() > 1 {
            "pending-local-call-conflict"
        } else if calls.is_empty() {
            "local-call-no-candidate"
        } else {
            "pending-local-call"
        };
        (
            reason,
            if calls.len() == 1 {
                calls[0][0].call.clone()
            } else {
                S::default()
            },
            support,
            None,
        )
    }
    fn release(&mut self, h: Hold, now: f64) -> Event {
        let o = h.obs;
        let due = now >= h.deadline;
        let before = if due { h.deadline } else { f64::INFINITY };
        self.inc("local_call_released");
        if self.stale(&o, now) {
            self.inc("stale_spots");
            if due {
                self.inc("local_call_expired")
            }
            let d = Decision {
                call: o.call.clone(),
                hz: o.hz,
                reason: "local-call-stale",
                required: 2,
                basis: "input",
                ..Default::default()
            };
            return (o, d);
        }
        let hz = o.hz - self.offset(&o.owner(), now, before).unwrap_or_default();
        let (reason, _, _, g) = self.local(&o, hz, now, before);
        let original = h.reset || due && g.is_none();
        if due && original && !h.reset {
            self.inc("local_call_expired")
        }
        let pop: Vec<_> = self
            .measurements
            .group(&Index::Id(o.id()))
            .filter(|x| x.1.at < before)
            .map(|x| x.1.clone())
            .collect();
        let current = self
            .choose(&self.groups(&pop, Some(&o), None, now))
            .map(|g| (g.hz, g.basis("corroborated")));
        let mut d = self.select(&o, now, false, original, before, (&o.raw, current));
        if d.call == o.call && !d.held {
            d.reason = if h.reset {
                "local-call-reset"
            } else if due {
                "local-call-timeout"
            } else {
                reason
            }
        }
        (o, d)
    }
    pub fn drain(&mut self, now: f64, force: bool) -> Vec<Event> {
        self.prune(now);
        let mut out = std::mem::take(&mut self.completed);
        if self.holds.is_empty() {
            return out;
        }
        let keys: Vec<_> = self
            .holds
            .iter()
            .filter_map(|(k, h)| {
                let o = &h.obs;
                let hz = o.hz
                    - self
                        .offset(&o.owner(), now, f64::INFINITY)
                        .unwrap_or_default();
                (force
                    || h.reset
                    || now >= h.deadline
                    || !self
                        .local(o, hz, now, f64::INFINITY)
                        .0
                        .starts_with("pending-local-call"))
                .then(|| k.clone())
            })
            .collect();
        for k in keys {
            let h = self.holds.shift_remove(&k).unwrap();
            out.push(self.release(h, now))
        }
        out
    }
    fn select(
        &mut self,
        o: &Obs,
        now: f64,
        allow: bool,
        original: bool,
        before: f64,
        (line, current): (&[u8], Option<(f64, Label)>),
    ) -> Decision {
        let mut d = Decision {
            basis: "input",
            call: o.call.clone(),
            hz: o.hz,
            required: 2,
            call_reason: if original {
                "local-call-reset"
            } else {
                "local-call-no-candidate"
            },
            ..Default::default()
        };
        if o.role != Role::Cluster && !original {
            if let Some((hz, basis)) =
                current.filter(|(hz, _)| (hz - o.hz).abs() <= self.cfg.match_tolerance_hz)
            {
                d.hz = hz;
                d.basis = basis
            } else if let Some(offset) = self.offset(&o.owner(), now, before) {
                d.hz -= offset;
                d.basis = "alignment"
            } else {
                self.inc("correction_unavailable")
            }
            if o.role == Role::Local {
                let (reason, call, n, group) = self.local(o, d.hz, now, before);
                d.call_reason = reason;
                d.call_support = n;
                d.candidate = call.clone();
                let key = o.hold_key();
                if let Some(g) = group {
                    d.call = call;
                    d.hz = g.hz;
                    d.basis = g.basis("corroborated");
                    self.inc("callsign_corrections");
                    self.inc("local_call_corrected")
                } else if allow && reason.starts_with("pending-local-call") {
                    if let Some(h) = self.holds.get_mut(&key) {
                        h.obs = o.with_wire(line);
                        return d.stop(reason, true);
                    }
                    if self.holds.len() < self.cfg.max_entries {
                        self.holds.insert(
                            key,
                            Hold {
                                obs: o.with_wire(line),
                                deadline: now + self.cfg.local_call_hold_seconds,
                                reset: false,
                            },
                        );
                        self.inc("local_call_held");
                        return d.stop(reason, true);
                    }
                    self.inc("local_call_overflow")
                }
                if allow && self.holds.shift_remove(&key).is_some() {
                    self.inc("local_call_released")
                }
            }
            if d.hz != o.hz {
                self.inc("frequency_corrections")
            }
        }
        d.proposal = d.hz;
        let ep = (o.band, d.call.clone());
        let mut id = (o.band, o.mode.clone(), d.call.clone());
        if self.repeats.get(&id).is_none() {
            let modes = known(&self.repeats, &ep);
            if o.mode == "UNKNOWN" && modes.len() == 1 {
                id = modes[0].clone()
            } else if o.mode != "UNKNOWN" && modes.is_empty() {
                if let Some(p) = self
                    .repeats
                    .remove(&(o.band, "UNKNOWN".into(), d.call.clone()))
                {
                    let at = p.at;
                    self.repeats.put(id.clone(), p, at, [ep.clone()])
                }
            }
        }
        if let Some(p) = self.repeats.get(&id) {
            d.anchor = Some(p.hz);
            let moved = (d.hz - p.hz).abs() > self.cfg.move_tolerance_hz;
            let budget = p.changes >= self.cfg.max_changes;
            if !moved || budget || p.stamp.is_none() || o.stamp < p.stamp {
                d.repeat = true;
                self.inc("suppressed_repeats");
                return d.stop(
                    if moved && budget {
                        "move-budget-exhausted"
                    } else {
                        "repeat"
                    },
                    false,
                );
            }
            let key = (o.band, o.mode.clone(), d.call.clone());
            let votes: Vec<_> = self
                .votes
                .group(&Index::Id(key.clone()))
                .filter(|x| x.0 > p.generation)
                .map(|x| x.1.clone())
                .collect();
            let groups = self.groups(&votes, None, Some(p), now);
            let g = self.choose(&groups);
            if groups.is_empty() {
                let k = (
                    key.clone(),
                    (d.hz / self.cfg.corroboration_tolerance_hz).round_ties_even() as i64,
                );
                if self.pending.get(&k).is_none() {
                    self.pending.put(k, o.clone(), o.at, [key]);
                    self.inc("pending_moves")
                }
                d.support = usize::from(o.mode != "UNKNOWN" && o.stamp.is_some());
                d.repeat = true;
                self.inc("suppressed_repeats");
                return d.stop("pending-corroboration", false);
            }
            d.reference = g.map_or("", |x| x.basis("raw"));
            d.support = g.map_or(0, |x| x.members.len());
            let Some(g) = g.filter(|x| (x.hz - d.hz).abs() <= self.cfg.corroboration_tolerance_hz)
            else {
                self.inc("move_conflicts");
                d.repeat = true;
                self.inc("suppressed_repeats");
                return d.stop("corroboration-conflict", false);
            };
            d.hz = g.hz;
            d.basis = g.basis("raw");
            d.reason = "frequency-move"
        }
        if o.skimmer && d.call == o.call {
            if let Some(reason) = self.contest(o, &mut d, now, before) {
                return d.stop(reason, true);
            }
        }
        if o.mode == "CW" {
            for k in self.conflicts.keys(&ep) {
                self.conflicts.remove(&k);
            }
        }
        if let Some(p) = self.repeats.get_mut(&id) {
            p.hz = d.hz;
            p.stamp = o.stamp;
            p.changes += 1;
            p.generation = self.votes.serial;
            self.inc("frequency_change_updates");
            self.inc("confirmed_moves");
            for k in self.pending.keys(&o.id()) {
                self.pending.remove(&k);
            }
        } else {
            self.repeats.put(
                id,
                Repeat {
                    at: now,
                    stamp: o.stamp,
                    hz: d.hz,
                    changes: 0,
                    generation: 0,
                },
                now,
                [ep],
            );
            d.reason = "new-or-window-expired"
        }
        self.inc("delivered_spots");
        d.output = Some(o.render_wire(line, d.hz, &d.call));
        d
    }
}
