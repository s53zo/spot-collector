//! Coalesce invalidations between drains. Unrelated traffic should not trigger
//! a receiver lookup and a frequency search for every pending local decoder.
use super::*;
#[derive(Default)]
pub(super) struct Changes {
    all: bool,
    bands: HashMap<u8, (f64, f64)>,
    owners: HashSet<Owner>,
    deadline: Option<f64>,
    fresh_until: Option<f64>,
}
impl Changes {
    pub fn invalidate(&mut self) {
        self.all = true
    }
    pub fn training(&mut self, k: &Owner) {
        // Direct library callers can defer draining indefinitely.
        if self.owners.len() >= 256 {
            self.invalidate()
        }
        if !self.all {
            self.owners.insert(k.clone());
        }
    }
    pub fn touch(&mut self, o: &Spot) {
        if o.mode != "CW" && o.mode != "UNKNOWN" {
            return;
        }
        let interval = self.bands.entry(o.band).or_insert((o.hz, o.hz));
        interval.0 = interval.0.min(o.hz);
        interval.1 = interval.1.max(o.hz);
    }
}
impl Engine {
    pub(super) fn ready_holds(&mut self, now: f64, force: bool) -> Vec<Key> {
        let c = &mut self.changes;
        let all = c.all || force || c.fresh_until.is_some_and(|t| now > t);
        if !all && c.owners.is_empty() && c.bands.is_empty() && c.deadline.is_some_and(|t| now < t)
        {
            return vec![];
        }
        let radius = self.cfg.local_call_tolerance_hz + self.cfg.calibration_max_offset_hz;
        let mut next = f64::INFINITY;
        let mut fresh = if all {
            f64::INFINITY
        } else {
            c.fresh_until.unwrap_or(f64::INFINITY)
        };
        let mut release = vec![];
        for (key, h) in &self.holds {
            let o = &h.obs;
            if force || h.reset || now >= h.deadline {
                release.push(key.clone());
                continue;
            }
            next = next.min(h.deadline);
            if !all
                && !self.changes.owners.contains(&o.owner())
                && !self
                    .changes
                    .bands
                    .get(&o.band)
                    .is_some_and(|&(lo, hi)| o.hz >= lo - radius && o.hz <= hi + radius)
            {
                continue;
            }
            // The local alignment can expire even if no input store is pruned.
            for (_, s) in self.samples.group(&o.owner()) {
                let expiry = s.at + self.cfg.reference_ttl_seconds;
                if expiry >= now {
                    fresh = fresh.min(expiry)
                }
            }
            let hz = o.hz
                - self
                    .offset(&o.owner(), now, f64::INFINITY)
                    .unwrap_or_default();
            if !self
                .local(o, hz, now, f64::INFINITY)
                .0
                .starts_with("pending-local-call")
            {
                release.push(key.clone())
            }
        }
        self.changes.bands.clear();
        self.changes.owners.clear();
        self.changes.deadline = Some(next);
        self.changes.fresh_until = Some(fresh);
        self.changes.all = false;
        release
    }
}
