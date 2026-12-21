pub mod config;
mod network;
mod status;
pub mod telnet;
mod trace;
use config::{Result, Settings, Source};
use serde_json::{json, Value};
use spot_engine::{Decision, Engine};
use std::{
    collections::{BTreeMap, VecDeque},
    hash::{DefaultHasher, Hasher},
    net::SocketAddr,
    sync::{Arc, LazyLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, Notify, Semaphore},
    task::JoinSet,
};
type Packet = (Arc<[u8]>, tokio::sync::OwnedSemaphorePermit);
type Tx = mpsc::Sender<Event>;
enum Kind {
    Manual { history: bool },
    Login,
    Setup,
}
struct Outbound {
    data: Vec<u8>,
    kind: Kind,
}
struct Client {
    cancel: Arc<Notify>,
    addr: SocketAddr,
    q: mpsc::Sender<Packet>,
    bytes: Arc<Semaphore>,
}
enum Event {
    Join(usize, Client),
    Leave(usize, bool),
    Command(usize, Vec<u8>),
    Up(usize, mpsc::Sender<Outbound>),
    Down(usize),
    Login(usize),
    Written(usize, bool),
    Line(usize, Vec<u8>, Instant, tokio::sync::OwnedSemaphorePermit),
    Tick,
    Status,
    Stop,
}
#[derive(Default)]
struct Link {
    pending: VecDeque<usize>,
    wake: Arc<Notify>,
    writer: Option<mpsc::Sender<Outbound>>,
    up: Option<Instant>,
    login: bool,
    last: Option<Instant>,
    parsed: usize,
    selected: usize,
    held: usize,
    repeats: usize,
    rejected: usize,
}
pub struct Histogram {
    bins: Vec<u64>,
    max: u64,
    n: u64,
    sum: u128,
}
impl Default for Histogram {
    fn default() -> Self {
        Self {
            bins: vec![0; 65536 + 65536],
            max: 0,
            n: 0,
            sum: 0,
        }
    }
}
impl Histogram {
    pub fn record(&mut self, dt: Duration) {
        let us = dt.as_micros() as u64;
        // Exact microseconds through 65 ms, then 1 ms buckets to 65 s.
        let bucket = if us < 65536 {
            us
        } else {
            65536 + ((us - 65536) / 1000).min(65535)
        };
        self.bins[bucket as usize] += 1;
        self.max = self.max.max(us);
        self.sum += dt.as_nanos();
        self.n += 1
    }
    pub fn report(&self) -> Value {
        let p = |pct: u64| {
            let mut n = 0;
            for (i, b) in self.bins.iter().enumerate() {
                n += b;
                if n * 100 >= pct * self.n {
                    return match i {
                        0..65536 => i as u64,
                        131071 => self.max,
                        _ => (65536 + (i as u64 - 65536) * 1000 + 999).min(self.max),
                    };
                }
            }
            0
        };
        json!({
            "samples": self.n,
            "mean_us": self.sum as f64/self.n.max(1) as f64/1000.,
            "p50_us": p(50),
            "p95_us": p(95),
            "p99_us": p(99),
            "max_us": self.max,
            "overflow": self.bins[131071]
        })
    }
}
#[derive(Default)]
struct Metrics {
    wire_hash: DefaultHasher,
    selected: u64,
    lines: u64,
    queue: usize,
    backlog: usize,
    drops: usize,
    errors: usize,
    commands_lost: usize,
    latency: Histogram,
    processing: Histogram,
}
struct Relay {
    cfg: Settings,
    engine: Engine,
    links: Vec<Link>,
    clients: BTreeMap<usize, Client>,
    start: Instant,
    history: usize,
    until: Instant,
    stats: Metrics,
}
fn epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
impl Relay {
    fn deliver(&mut self, id: Option<usize>, data: Vec<u8>, newline: bool) {
        let data: Arc<[u8]> = telnet::encode(data, newline).into();
        let m = &mut self.stats;
        self.clients.retain(|&key, c| {
            if id.is_some_and(|x| x != key) {
                return true;
            }
            if c.q.is_closed() {
                return false;
            }
            if let Ok(permit) = c.bytes.clone().try_acquire_many_owned(data.len() as u32) {
                if c.q.try_send((data.clone(), permit)).is_ok() {
                    m.queue = m.queue.max(c.q.max_capacity() - c.q.capacity());
                    return true;
                }
            }
            tracing::error!(peer=%c.addr,"client send queue full");
            c.cancel.notify_one();
            m.drops += 1;
            false
        })
    }
    fn record(&mut self, i: usize, line: &[u8], d: Decision, observed: bool, history: bool) {
        let l = &mut self.links[i];
        let is_spot = trace::is_spot(line);
        if observed && is_spot {
            l.last = Some(Instant::now())
        }
        if observed && d.reason != "pass" {
            l.parsed += 1
        }
        if d.held {
            l.held += 1
        }
        if d.repeat {
            l.repeats += 1
        }
        if matches!(d.reason, "rejected" | "local-call-stale") {
            l.rejected += 1
        }
        if self.cfg.debug_verbose && is_spot {
            tracing::info!(
                "{}",
                trace::describe(
                    &self.engine,
                    &self.cfg.servers[i],
                    line,
                    &d,
                    history,
                    self.cfg.spot_processing.enabled,
                    epoch()
                )
            )
        }
        if let Some(data) = d.output {
            if d.reason != "pass" {
                l.selected += 1
            }
            if data.starts_with(b"DX de ") {
                self.stats.wire_hash.write(&data);
                self.stats.wire_hash.write(b"\r\n");
            }
            self.stats.selected += 1;
            self.deliver(None, data, true)
        }
    }
    fn drain(&mut self, t: f64, force: bool) {
        for (o, d) in self.engine.drain(t, force) {
            if let Some(i) = self.cfg.servers.iter().position(|s| s.name == o.source) {
                self.record(i, &o.raw, d, false, false)
            }
        }
    }
    fn fail_pending(&mut self, i: usize) {
        while let Some(id) = self.links[i].pending.pop_front() {
            self.stats.commands_lost += 1;
            tracing::error!(source=%self.cfg.servers[i].name,"command delivery unconfirmed");
            self.deliver(
                Some(id),
                b"Command delivery unconfirmed (upstream disconnected)".to_vec(),
                true,
            );
        }
    }
    fn command(&mut self, id: usize, line: Vec<u8>) {
        if !self.clients.contains_key(&id) {
            return;
        }
        static HISTORY: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
            regex::bytes::Regex::new(r"(?-u)^sh(?:ow)?[ /]+dx(?:\s|$|/)").unwrap()
        });
        let cmd = line.trim_ascii().to_ascii_lowercase();
        let text = match cmd.as_slice() {
            b"status" | b"longstatus" => self.status(cmd == b"longstatus"),
            b"uptime" => format!(
                "Server Uptime: {:.2} seconds\n",
                self.start.elapsed().as_secs_f64()
            ),
            b"list" => format!(
                "Connected clients:\n{}\n",
                self.clients
                    .values()
                    .map(|c| format!("('{}', {})", c.addr.ip(), c.addr.port()))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            b"connect" => {
                for l in &self.links {
                    if l.writer.is_none() {
                        l.wake.notify_one()
                    }
                }
                return;
            }
            _ => {
                let mut failed = false;
                for (i, (s, l)) in self.cfg.servers.iter().zip(&mut self.links).enumerate() {
                    if s.direction == "in" || !s.enabled {
                        continue;
                    }
                    let Some(w) = &l.writer else {
                        failed = true;
                        self.stats.commands_lost += 1;
                        continue;
                    };
                    let packet = Outbound {
                        data: telnet::encode(line.clone(), true),
                        kind: Kind::Manual {
                            history: i == 0 && HISTORY.is_match(&cmd),
                        },
                    };
                    if w.try_send(packet).is_err() {
                        self.stats.commands_lost += 1;
                        failed = true;
                        tracing::error!(source=%s.name,"upstream command queue unavailable");
                    } else {
                        l.pending.push_back(id)
                    }
                }
                if failed {
                    self.deliver(
                        Some(id),
                        b"Command not sent to one or more unavailable upstreams".to_vec(),
                        true,
                    )
                }
                return;
            }
        };
        self.deliver(Some(id), text.into_bytes(), false)
    }
    fn run(mut self, mut rx: mpsc::Receiver<Event>) -> Value {
        while let Some(event) = rx.blocking_recv() {
            self.stats.backlog = self.stats.backlog.max(rx.len());
            match event {
                Event::Join(id, c) => {
                    self.clients.insert(id, c);
                    self.deliver(Some(id), self.cfg.login_prompt.as_bytes().to_vec(), false)
                }
                Event::Leave(id, failed) => {
                    self.clients.remove(&id);
                    self.stats.errors += failed as usize
                }
                Event::Up(i, w) => {
                    let l = &mut self.links[i];
                    l.writer = Some(w);
                    l.up = Some(Instant::now());
                    l.login = false;
                    self.engine.reset(&self.cfg.servers[i].name, epoch());
                    if i == 0 {
                        self.history = 0
                    }
                }
                Event::Written(i, history) => {
                    self.links[i].pending.pop_front();
                    if history {
                        self.history = 200;
                        self.until = Instant::now() + Duration::from_secs(5)
                    }
                }
                Event::Down(i) => {
                    self.fail_pending(i);
                    let l = &mut self.links[i];
                    l.writer = None;
                    l.up = None;
                    l.login = false;
                    self.engine.reset(&self.cfg.servers[i].name, epoch())
                }
                Event::Login(i) => self.links[i].login = true,
                Event::Line(i, b, arrival, _budget) => {
                    let start = Instant::now();
                    let now = epoch();
                    self.drain(now, false);
                    let history = i == 0 && self.history > 0 && start < self.until;
                    if history {
                        if b.get(..6)
                            .is_some_and(|v| v.eq_ignore_ascii_case(b"DX de "))
                        {
                            self.history -= 1
                        } else if b.trim_ascii_end().ends_with(b">") {
                            self.history = 0
                        }
                    }
                    let s = &self.cfg.servers[i];
                    let d = self
                        .engine
                        .process(&s.name, s.role.unwrap(), &b, now, history);
                    self.record(i, &b, d, true, history);
                    self.drain(now, false);
                    self.stats.processing.record(start.elapsed());
                    self.stats.latency.record(arrival.elapsed());
                    self.stats.lines += 1;
                }
                Event::Command(id, b) => self.command(id, b),
                Event::Stop => break,
                Event::Tick => self.drain(epoch(), false),
                Event::Status => {
                    let text = self.status(false);
                    self.deliver(None, text.into_bytes(), false)
                }
            }
        }
        for i in 0..self.links.len() {
            self.fail_pending(i)
        }
        self.drain(epoch(), true);
        let m = self.stats;
        json!({
            "wire_hash": m.wire_hash.finish(),
            "processed": m.lines,
            "selected": m.selected,
            "queue_high": m.queue,
            "backlog_high": m.backlog,
            "disconnects": m.drops,
            "io_errors": m.errors,
            "lost_commands": m.commands_lost,
            "processing": m.processing.report(),
            "arrival_to_fanout": m.latency.report(),
            "engine": self.engine.snapshot(epoch())
        })
    }
}
pub async fn serve(
    cfg: Settings,
    listener: TcpListener,
    stop: impl std::future::Future<Output = ()>,
) -> Result<Value> {
    let (tx, rx) = mpsc::channel(2048);
    let mut tasks = JoinSet::new();
    let mut clients = JoinSet::new();
    let (shutdown, watch) = tokio::sync::watch::channel(false);
    let limit = Arc::new(Semaphore::new(128));
    let mut id = 0;
    let ingress = Arc::new(Semaphore::new(8 * 1024 * 1024));
    let mut links = vec![];
    for (i, s) in cfg.servers.iter().enumerate() {
        let l = Link::default();
        if s.enabled {
            tasks.spawn(network::upstream(
                i,
                s.clone(),
                cfg.server_timeout,
                tx.clone(),
                l.wake.clone(),
                ingress.clone(),
            ));
        }
        links.push(l)
    }
    let secs = cfg.client_timeout;
    let relay = Relay {
        engine: Engine::new(cfg.spot_processing.clone())?,
        cfg,
        links,
        clients: BTreeMap::new(),
        start: Instant::now(),
        history: 0,
        until: Instant::now(),
        stats: Metrics::default(),
    };
    let mut worker = tokio::task::spawn_blocking(move || relay.run(rx));
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut status = tokio::time::interval(Duration::from_secs(300));
    status.tick().await;
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            result = &mut worker => return Err(format!("engine terminated: {result:?}").into()),
            _ = tick.tick() => {let _ = tx.try_send(Event::Tick);}
            _ = status.tick() => {let _ = tx.try_send(Event::Status);}
            Some(result) = clients.join_next() => {result?;}
            Some(result) = tasks.join_next() => {
                result?;
                return Err("upstream task stopped".into())
            }
            result = listener.accept() => {
                let (stream,_) = match result {
                    Ok(v) => v,
                    Err(error) => {
                        tracing::error!(%error,"accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue
                    }
                };
                if let Ok(permit) = limit.clone().try_acquire_owned() {
                    id+=1;
                    clients.spawn(network::client(stream,id,secs,tx.clone(),permit,watch.clone()));
                } else {
                    tracing::warn!("connection limit reached");
                }
            }
        }
    }
    drop(listener);
    tasks.shutdown().await;
    let _ = shutdown.send(true);
    let _ = tx.send(Event::Stop).await;
    drop(tx);
    let mut report = worker.await?;
    let mut errors = 0;
    let remaining = async {
        while let Some(result) = clients.join_next().await {
            if result.unwrap_or(true) {
                errors += 1
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(6), remaining)
        .await
        .is_err()
    {
        errors += clients.len();
        tracing::error!(count = clients.len(), "shutdown drain timed out");
        clients.shutdown().await
    }
    report["shutdown_errors"] = json!(errors);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session() -> (Relay, mpsc::Receiver<Packet>, mpsc::Receiver<Outbound>) {
        let cfg = config::decode(
            json!({"listen_port":8001,"callsign":"TEST","servers":[{"address":"localhost:1"}]}),
            std::path::Path::new("."),
        )
        .unwrap();
        let (up, commands) = mpsc::channel(1);
        let (q, rx) = mpsc::channel(2);
        let addr = "127.0.0.1:8000".parse().unwrap();
        let client = Client {
            addr,
            q,
            bytes: Arc::new(Semaphore::new(1024)),
            cancel: Arc::new(Notify::new()),
        };
        let relay = Relay {
            engine: Engine::new(cfg.spot_processing.clone()).unwrap(),
            cfg,
            links: vec![Link {
                writer: Some(up),
                ..Default::default()
            }],
            clients: BTreeMap::from([(1, client)]),
            start: Instant::now(),
            history: 0,
            until: Instant::now(),
            stats: Metrics::default(),
        };
        (relay, rx, commands)
    }
    #[test]
    fn evicted_client_cannot_inject_commands() {
        let (mut r, _rx, mut cmd) = session();
        for _ in 0..3 {
            r.deliver(None, b"message".to_vec(), true)
        }
        assert_eq!(r.stats.drops, 1);
        assert!(r.clients.is_empty());
        r.command(1, b"DX 14020 K1A".to_vec());
        assert!(cmd.try_recv().is_err())
    }
    #[test]
    fn queue_overflow_and_uncertain_commands_are_visible() {
        let (mut r, mut rx, mut cmd) = session();
        r.command(1, b"sh/dx".to_vec());
        assert_eq!(r.history, 0);
        r.command(1, b"DX 14020 K1A".to_vec());
        assert_eq!(r.stats.commands_lost, 1);
        assert!(rx.try_recv().unwrap().0.starts_with(b"Command not sent"));
        let c = cmd.try_recv().unwrap();
        assert!(matches!(c.kind, Kind::Manual { history: true }));
        assert_eq!(c.data, b"sh/dx\r\n");
        r.fail_pending(0);
        assert_eq!(r.stats.commands_lost, 2);
        assert!(rx
            .try_recv()
            .unwrap()
            .0
            .starts_with(b"Command delivery unconfirmed"));
        assert!(cmd.try_recv().is_err())
    }
}
