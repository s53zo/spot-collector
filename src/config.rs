use clap::{Arg, ArgAction, Command};
use serde::Deserialize;
use serde_json::{json, Value};
use spot_engine::{Config, Role};
use std::{collections::HashSet, io::Read, path::Path};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
#[derive(Deserialize, Debug, Clone)]
pub struct Source {
    #[serde(default)]
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub direction: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub role: Option<Role>,
    pub callsign: Option<String>,
    pub settings_file: Option<String>,
    pub startup_commands: Option<Vec<String>>,
    #[serde(default)]
    pub ready_text: String,
}
fn yes() -> bool {
    true
}
fn prompt() -> String {
    "login: ".into()
}
#[derive(Deserialize, Debug, Clone)]
pub struct Settings {
    pub listen_port: u16,
    pub callsign: String,
    #[serde(default = "prompt")]
    pub login_prompt: String,
    #[serde(default)]
    pub client_timeout: f64,
    #[serde(default)]
    pub server_timeout: f64,
    #[serde(default)]
    pub debug: bool,
    #[serde(default)]
    pub debug_verbose: bool,
    #[serde(default)]
    pub spot_processing: Config,
    pub servers: Vec<Source>,
}
const FLAGS: &[&str] = &["debug", "debug-verbose", "rbn-dedupe", "rbn-trace"];
const FIELDS: &[&str] = &[
    "config",
    "listen-port",
    "callsign",
    "login-prompt",
    "client-timeout",
    "server-timeout",
    "spot-processing",
    "server1",
    "server2",
    "server3",
    "server4",
    "server1-direction",
    "server2-direction",
    "server3-direction",
    "server4-direction",
    "note1",
    "note2",
    "note3",
    "note4",
    "rbn-dwell",
    "rbn-limbo",
    "rbn-respot",
    "rbn-minqual",
    "rbn-maxqual",
    "rbn-search-khz",
    "rbn-max-deviants",
    "rbn-inrush",
];
pub fn load() -> Result<(Settings, bool)> {
    let mut app = Command::new("spot-collector").version(env!("CARGO_PKG_VERSION"));
    for &key in FLAGS {
        app = app.arg(Arg::new(key).long(key).action(ArgAction::SetTrue))
    }
    for &key in FIELDS {
        app = app.arg(Arg::new(key).long(key).allow_negative_numbers(true))
    }
    let args = app
        .arg(
            Arg::new("check-config")
                .long("check-config")
                .action(ArgAction::SetTrue)
                .help("Validate settings offline and exit"),
        )
        .get_matches();
    let check = args.get_flag("check-config");
    if let Some(path) = args.get_one::<String>("config") {
        let p = Path::new(path).canonicalize()?;
        return Ok((
            decode(
                serde_json::from_slice(&std::fs::read(&p)?)?,
                p.parent().unwrap(),
            )?,
            check,
        ));
    }
    let mut v = json!({});
    for &key in FLAGS {
        v[key.replace('-', "_")] = json!(args.get_flag(key))
    }
    for &key in FIELDS {
        if let Some(s) = args.get_one::<String>(key) {
            v[key.replace('-', "_")] =
                if key.ends_with("timeout") || key == "listen-port" || key.starts_with("rbn-") {
                    json!(s.parse::<i64>()?)
                } else if key == "spot-processing" {
                    serde_json::from_str(s)?
                } else {
                    json!(s)
                }
        }
    }
    Ok((decode(v, Path::new("."))?, check))
}
pub fn decode(mut v: Value, base: &Path) -> Result<Settings> {
    for k in v.as_object().ok_or("expected JSON object")?.keys() {
        if k != "servers"
            && !FIELDS
                .iter()
                .chain(FLAGS)
                .any(|s| s.replace('-', "_") == *k)
        {
            return Err(format!("unknown key {k}").into());
        }
    }
    for i in 1..=4 {
        let d = &v[format!("server{i}_direction")];
        if !d.is_null()
            && !d
                .as_str()
                .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "in" | "out" | "both"))
        {
            return Err("invalid server direction".into());
        }
    }
    if v.get("servers").is_none() {
        let mut rows = vec![];
        for i in 1..=4 {
            let k = format!("server{i}");
            if v[&k].is_null() {
                if i <= 2 {
                    return Err(format!("missing {k}").into());
                }
                continue;
            }
            rows.push(json!({
                "address": v[&k],
                "name": format!("Server{i}"),
                "direction": v[format!("{k}_direction")].as_str().unwrap_or(if i==1{"both"}else{"in"}),
                "note": v[format!("note{i}")].as_str().unwrap_or("")
            }))
        }
        v["servers"] = json!(rows);
    }
    if let Some(seconds) = v.get("rbn_respot").cloned() {
        if v.get("spot_processing").is_none() {
            v["spot_processing"] = json!({})
        }
        v["spot_processing"]
            .as_object_mut()
            .ok_or("invalid spot_processing")?
            .entry("repeat_seconds")
            .or_insert(seconds);
    }
    if let Some(rows) = v["servers"].as_array_mut() {
        for row in rows {
            for k in ["role", "startup_commands"] {
                if row.get(k).is_some_and(Value::is_null) {
                    return Err(format!("invalid {k}").into());
                }
            }
            if row.get("direction").is_some_and(Value::is_null) {
                row.as_object_mut().unwrap().remove("direction");
            }
            if row["direction"] == "" {
                return Err("empty server direction".into());
            }
        }
    }
    let mut cfg: Settings = serde_json::from_value(v)?;
    cfg.spot_processing.validate()?;
    if cfg.callsign.is_empty()
        || cfg.callsign.len() > 64
        || !cfg.callsign.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err("invalid global callsign".into());
    }
    for t in [&mut cfg.client_timeout, &mut cfg.server_timeout] {
        *t = t.max(0.);
        std::time::Duration::try_from_secs_f64(*t)?;
    }
    if cfg.servers.is_empty() {
        return Err("empty server list".into());
    }
    let mut names = HashSet::new();
    for (i, s) in cfg.servers.iter_mut().enumerate() {
        if s.name.is_empty() {
            s.name = format!("Server{}", i + 1)
        }
        if !names.insert(s.name.to_lowercase()) {
            return Err("duplicate server name".into());
        }
        let (host, p) = s.address.rsplit_once(':').ok_or("missing port")?;
        if host.trim_matches(['[', ']']).is_empty() || p.parse::<u16>()? == 0 {
            return Err("invalid upstream".into());
        }
        let role = s
            .role
            .get_or_insert(if i == 0 { Role::Cluster } else { Role::Local });
        if *role == Role::Local
            && host
                .trim_end_matches('.')
                .eq_ignore_ascii_case("telnet.reversebeacon.net")
        {
            *role = Role::Rbn
        }
        if s.direction.is_empty() {
            s.direction = if i == 0 { "both" } else { "in" }.into()
        }
        s.direction.make_ascii_lowercase();
        if !matches!(s.direction.as_str(), "in" | "out" | "both")
            || matches!(role, Role::Gc | Role::Rbn) && s.direction != "in"
        {
            return Err("invalid upstream direction".into());
        }
        let call = s.callsign.get_or_insert_with(|| {
            if i > 0 {
                if let Some((base, n)) = cfg.callsign.rsplit_once('-') {
                    if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
                        return base.into();
                    }
                }
            }
            cfg.callsign.clone()
        });
        if call.is_empty() || call.len() > 64 || !call.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("invalid callsign".into());
        }
        if let Some(path) = &s.settings_file {
            if s.startup_commands.is_some() {
                return Err("cannot combine settings_file and startup_commands".into());
            }
            let mut buf = vec![];
            std::fs::File::open(base.join(path))?
                .take(16385)
                .read_to_end(&mut buf)?;
            if buf.len() > 16384 || !buf.iter().all(|b| matches!(b, 10 | 13 | 32..=126)) {
                return Err("invalid settings file".into());
            }
            s.startup_commands = Some(
                std::str::from_utf8(&buf)?
                    .split(['\r', '\n'])
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .map(String::from)
                    .collect(),
            );
        }
        let cmds = s.startup_commands.get_or_insert_default();
        if cmds.len() > 16
            || cmds
                .iter()
                .any(|c| c.chars().count() > 512 || c.contains(['\r', '\n']))
            || s.ready_text.chars().count() > 256
            || !cmds.is_empty() && s.ready_text.is_empty()
        {
            return Err("invalid setup commands or ready_text".into());
        }
    }
    Ok(cfg)
}
