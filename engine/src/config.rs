#[derive(serde::Deserialize, serde::Serialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub repeat_seconds: f64,
    pub match_tolerance_hz: f64,
    pub move_tolerance_hz: f64,
    pub max_changes: usize,
    pub max_age_seconds: f64,
    pub future_tolerance_seconds: f64,
    pub reference_ttl_seconds: f64,
    pub pair_window_seconds: f64,
    pub calibration_window_seconds: f64,
    pub calibration_min_calls: usize,
    pub calibration_min_span_hz: f64,
    pub calibration_min_span_seconds: f64,
    pub calibration_max_offset_hz: f64,
    pub calibration_max_scatter_hz: f64,
    pub calibration_max_slope_ppm: f64,
    pub calibration_uncertainty_hz: f64,
    pub corroboration_seconds: f64,
    pub corroboration_tolerance_hz: f64,
    pub calibration_match_tolerance_hz: f64,
    pub calibration_retry_batch: usize,
    pub cw_conflict_seconds: f64,
    pub cw_conflict_hz: f64,
    pub local_call_hold_seconds: f64,
    pub local_call_tolerance_hz: f64,
    pub cw_max_entries: usize,
    pub contest_cw: bool,
    pub max_entries: usize,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            repeat_seconds: 180 as _,
            match_tolerance_hz: 500 as _,
            move_tolerance_hz: 500 as _,
            max_changes: 2 as _,
            max_age_seconds: 300 as _,
            future_tolerance_seconds: 120 as _,
            reference_ttl_seconds: 120 as _,
            pair_window_seconds: 30 as _,
            calibration_window_seconds: 1800 as _,
            calibration_min_calls: 5 as _,
            calibration_min_span_hz: 10000 as _,
            calibration_min_span_seconds: 30 as _,
            calibration_max_offset_hz: 1000 as _,
            calibration_max_scatter_hz: 30 as _,
            calibration_max_slope_ppm: 5 as _,
            calibration_uncertainty_hz: 50 as _,
            corroboration_seconds: 10 as _,
            corroboration_tolerance_hz: 100 as _,
            calibration_match_tolerance_hz: 1000 as _,
            calibration_retry_batch: 16 as _,
            cw_conflict_seconds: 180 as _,
            cw_conflict_hz: 100 as _,
            local_call_hold_seconds: 3 as _,
            local_call_tolerance_hz: 200 as _,
            cw_max_entries: 32768 as _,
            contest_cw: true,
            max_entries: 4096 as _,
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<(), String> {
        let value = serde_json::to_value(self).unwrap();
        for (k, v) in value.as_object().unwrap() {
            if v.is_boolean() {
                continue;
            }
            if !v.as_f64().is_some_and(|x| {
                x > 0.
                    || x == 0. && matches!(k.as_str(), "max_changes" | "future_tolerance_seconds")
            }) {
                return Err(format!("invalid spot_processing.{k}"));
            }
        }
        if self.calibration_min_calls < 3 {
            return Err("calibration_min_calls must be at least three".into());
        }
        Ok(())
    }
}
