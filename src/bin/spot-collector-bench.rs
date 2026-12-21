//! Isolated loopback benchmark. The parent generates and validates traffic.
//! The child measures only the relay process.
use clap::Parser;
use serde_json::{json, Value};
use spot_collector::{
    config::{self, Result},
    Histogram,
};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[derive(Parser)]
struct Args {
    /// Aggregate input rate, zero for saturation
    #[arg(default_value_t = 1000)]
    rate: usize,
    #[arg(long, default_value_t = 10)]
    duration: usize,
    #[arg(long, default_value_t = 1)]
    clients: usize,
    #[arg(long, default_value_t = 1)]
    feeds: usize,
    #[arg(long)]
    peak: bool,
    /// Use timestamped TSV spacing at this multiplier for the duration.
    #[arg(long, conflicts_with = "peak")]
    pace: Option<f64>,
    /// Match stress_replay.py wire bytes exactly (no client timing tags).
    #[arg(long)]
    exact_wire: bool,
    /// Also exercise primary cluster and GoCluster routes.
    #[arg(long)]
    mixed: bool,
    #[arg(long)]
    slow: bool,
    #[arg(long)]
    bypass: bool,
    #[arg(long, default_value = "cqww-20261129-103544.txt.gz")]
    dataset: String,
    #[arg(long, hide = true)]
    child: Option<String>,
}
fn usage() -> (f64, f64) {
    // SAFETY: getrusage fills the provided, correctly sized C structure on success.
    let r = unsafe {
        let mut r = std::mem::MaybeUninit::uninit();
        assert_eq!(libc::getrusage(libc::RUSAGE_SELF, r.as_mut_ptr()), 0);
        r.assume_init()
    };
    let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    (
        secs(r.ru_utime) + secs(r.ru_stime),
        r.ru_maxrss as f64
            / if cfg!(target_os = "macos") {
                1048576.
            } else {
                1024.
            },
    )
}
fn child(settings: String) -> Result<()> {
    let cfg = config::decode(serde_json::from_str(&settings)?, std::path::Path::new("."))?;
    for source in &cfg.servers {
        if !source
            .address
            .parse::<std::net::SocketAddr>()?
            .ip()
            .is_loopback()
        {
            return Err("benchmark accepts loopback sources only".into());
        }
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            println!("{}", listener.local_addr()?);
            let (stop, wait) = tokio::sync::oneshot::channel();
            thread::spawn(move || {
                let _ = io::stdin().read(&mut [0]);
                let _ = stop.send(());
            });
            let mut summary = spot_collector::serve(cfg, listener, async {
                let _ = wait.await;
            })
            .await?;
            let (cpu, mem) = usage();
            summary["cpu_s"] = json!(cpu);
            summary["peak_mib"] = json!(mem);
            // Parent cancellation closes the reporting pipe during shutdown.
            if let Err(e) = writeln!(io::stdout().lock(), "{summary}") {
                if e.kind() != io::ErrorKind::BrokenPipe {
                    return Err(e.into());
                }
            }
            Ok(())
        })
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64
}
fn receive(s: TcpStream, feeds: usize) -> Result<(usize, u64, Value, Instant)> {
    use std::hash::{DefaultHasher, Hasher};
    let mut hash = DefaultHasher::new();
    let mut reader = BufReader::new(s);
    let mut b = vec![];
    let mut n = 0;
    let mut done = 0;
    let mut hist = Histogram::default();
    while reader.read_until(10, &mut b)? > 0 {
        if b == b"END\r\n" {
            done += 1;
            if done == feeds {
                return Ok((n, hash.finish(), hist.report(), Instant::now()));
            }
        }
        if b.starts_with(b"DX de ") {
            hash.write(&b);
            n += 1;
            if let Some(i) = b.iter().rposition(|&x| x == b'~') {
                let start = std::str::from_utf8(&b[i + 1..])?
                    .split_ascii_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u64>()?;
                hist.record(Duration::from_micros(now().saturating_sub(start)))
            }
        }
        b.clear();
    }
    Err("logger disconnected before end marker".into())
}
fn main() -> Result<()> {
    let a = Args::parse();
    if let Some(c) = a.child {
        return child(c);
    }
    if a.clients == 0 || a.clients + usize::from(a.slow) > 128 || a.feeds == 0 || a.duration == 0 {
        return Err("invalid workload size".into());
    }
    let file = std::fs::File::open(&a.dataset)?;
    let input: Box<dyn Read> = if a.dataset.ends_with(".gz") {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    if a.pace.is_some_and(|p| !(0.001..=100000.).contains(&p))
        || a.rate.checked_mul(a.duration).is_none()
    {
        return Err("invalid rate or pace".into());
    }
    let mut data = vec![];
    let mut schedule = vec![];
    let mut base = None;
    for line in BufReader::new(input)
        .lines()
        .take(if a.peak { 566 } else { usize::MAX })
    {
        let mut line = line?;
        if let Some((epoch, wire)) = line.split_once('\t') {
            let t = epoch.parse::<u64>()?;
            if let Some(pace) = a.pace {
                let elapsed = t
                    .checked_sub(*base.get_or_insert(t))
                    .ok_or("unordered dataset")? as f64
                    / pace;
                if elapsed >= a.duration as f64 {
                    break;
                }
                let due = Duration::from_secs_f64(elapsed);
                if schedule.last().is_some_and(|d| *d > due) {
                    return Err("unordered dataset".into());
                }
                schedule.push(due)
            }
            line = wire
                .rsplit_once(' ')
                .ok_or("missing archive stamp")?
                .0
                .to_owned();
        } else if a.pace.is_some() {
            return Err("--pace requires epoch TAB report".into());
        }
        if !line.starts_with("DX de ") || line.len() > 65490 || line.contains('\r') {
            return Err("expected timestamp-free DX wire lines or replay TSV".into());
        }
        data.push(line)
    }
    let schedule = Arc::new(schedule);
    if data.is_empty() {
        return Err("empty dataset".into());
    }
    let data = Arc::new(data);
    let mut servers = vec![];
    let mut listeners = vec![];
    for i in 0..a.feeds {
        let l = TcpListener::bind("127.0.0.1:0")?;
        servers.push(json!({"address":l.local_addr()?.to_string(),"direction":"in","role":if a.mixed{["cluster","rbn","gocluster"][i%3]}else{"rbn"}}));
        listeners.push(l)
    }
    let cfg = json!({"servers":servers,"callsign":"TEST","listen_port":0,"spot_processing":{"enabled":!a.bypass}});
    let mut relay = Command::new(std::env::current_exe()?)
        .arg("--child")
        .arg(cfg.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = BufReader::new(relay.stdout.take().unwrap());
    let mut addr = String::new();
    output.read_line(&mut addr)?;
    let mut sockets = vec![];
    for l in listeners {
        let s = l.accept()?.0;
        s.set_nodelay(true)?;
        s.set_write_timeout(Some(Duration::from_secs(60)))?;
        sockets.push(s)
    }
    let mut readers = vec![];
    let mut idle = None;
    for i in 0..a.clients + usize::from(a.slow) {
        let mut s = TcpStream::connect(addr.trim())?;
        s.set_read_timeout(Some(Duration::from_secs((a.duration + 120) as u64)))?;
        let mut prompt = [0; 7];
        s.read_exact(&mut prompt)?;
        assert_eq!(&prompt, b"login: ");
        if i == a.clients {
            socket2::SockRef::from(&s).set_recv_buffer_size(4096)?;
            idle = Some(s)
        } else {
            readers.push(thread::spawn(move || receive(s, a.feeds)))
        }
    }
    let start = Instant::now() + Duration::from_millis(100);
    let mut writers = vec![];
    for (i, s) in sockets.iter().enumerate() {
        let mut s = s.try_clone()?;
        let data = data.clone();
        let schedule = schedule.clone();
        writers.push(thread::spawn(move || -> Result<(usize, Instant)> {
            let mut batch = vec![];
            let mut n = 0usize;
            let step = if a.pace.is_some() {
                1
            } else if a.rate == 0 {
                100
            } else {
                (a.rate / a.feeds / 1000).clamp(1, 100)
            };
            thread::sleep(start.saturating_duration_since(Instant::now()));
            loop {
                if a.pace.is_some() {
                    let Some(due) = schedule.get(n * a.feeds + i) else {
                        break;
                    };
                    thread::sleep(due.saturating_sub(start.elapsed()))
                } else if a.rate == 0 {
                    if start.elapsed().as_secs_f64() >= a.duration as f64 {
                        break;
                    }
                } else {
                    if n * a.feeds + i >= a.rate * a.duration {
                        break;
                    }
                    let due = Duration::from_secs_f64((n * a.feeds + i) as f64 / a.rate as f64);
                    thread::sleep(due.saturating_sub(start.elapsed()))
                }
                let us = now();
                let m = us / 60_000_000;
                let tag = if a.exact_wire {
                    String::new()
                } else {
                    format!(" ~{us}")
                };
                let stamp = format!("{tag} {:02}{:02}Z\r\n", m / 60 % 24, m % 60);
                batch.clear();
                for _ in 0..step {
                    let idx = n * a.feeds + i;
                    if a.pace.is_none() && a.rate != 0 && idx >= a.rate * a.duration {
                        break;
                    }
                    batch.extend(data[idx % data.len()].as_bytes());
                    batch.extend(stamp.as_bytes());
                    n += 1
                }
                s.write_all(&batch)?;
            }
            if a.pace.is_some() || a.rate > 0 {
                thread::sleep(
                    Duration::from_secs(a.duration as u64).saturating_sub(start.elapsed()),
                )
            }
            s.write_all(b"END\r\n")?;
            Ok((n, Instant::now()))
        }))
    }
    let (mut total, mut sent) = (0, start);
    for w in writers {
        let (n, t) = w.join().unwrap()?;
        total += n;
        sent = sent.max(t)
    }
    let mut finished = sent;
    let mut receipts = vec![];
    for r in readers {
        let (n, h, lat, t) = r.join().unwrap()?;
        finished = finished.max(t);
        receipts.push(json!({"received":n,"hash":h,"latency":lat}))
    }
    drop(relay.stdin.take());
    let mut buf = String::new();
    output.read_line(&mut buf)?;
    assert!(relay.wait()?.success());
    drop(idle);
    let mut report: Value = serde_json::from_str(&buf)?;
    let seconds = (finished - start).as_secs_f64();
    report["seconds"] = json!(seconds);
    report["generated"] = json!(total);
    report["target"] = if a.pace.is_some() {
        json!(total as f64 / a.duration as f64)
    } else {
        json!(a.rate)
    };
    report["pace"] = json!(a.pace);
    report["feeds"] = json!(a.feeds);
    report["markers"] = json!(a.feeds);
    report["input_reports"] = json!(report["processed"]
        .as_u64()
        .unwrap()
        .saturating_sub(a.feeds as u64));
    let selected = report["selected"]
        .as_u64()
        .unwrap()
        .saturating_sub(a.feeds as u64);
    report["output_reports"] = json!(selected);
    report["selected_rate"] = json!(selected as f64 / seconds);
    for v in &mut receipts {
        v["rate"] = json!(v["received"].as_u64().unwrap() as f64 / seconds)
    }
    report["sender_rate"] = json!(total as f64 / (sent - start).as_secs_f64());
    report["rate"] = json!(total as f64 / seconds);
    report["recovery_ms"] = json!((finished - sent).as_secs_f64() * 1000.);
    report["cores"] = json!(report["cpu_s"].as_f64().unwrap() / seconds);
    let ok = report["processed"] == total + a.feeds
        && receipts.iter().all(|v| {
            v["received"].as_u64().unwrap() + a.feeds as u64 == report["selected"].as_u64().unwrap()
                && v["hash"] == report["wire_hash"]
        })
        && report["disconnects"] == usize::from(a.slow)
        && report["io_errors"] == 0
        && report["shutdown_errors"] == 0;
    let rate_ok = seconds <= a.duration as f64 * 1.01;
    let latency_ok = report["arrival_to_fanout"]["p99_us"].as_u64().unwrap() < 20000
        && receipts
            .iter()
            .all(|v| v["latency"]["p99_us"].as_u64().unwrap() < 20000);
    report["met_duration"] = json!(rate_ok);
    report["latency_ok"] = json!(latency_ok);
    report["client_timing"] = json!(!a.exact_wire);
    report["pass"] = json!(ok && rate_ok && latency_ok);

    report["clients"] = json!(receipts);
    report["complete"] = json!(ok);
    println!("{report}");
    if !ok {
        return Err("incomplete delivery".into());
    }
    if a.rate > 0 && (!rate_ok || !latency_ok) {
        return Err("rate or latency target missed".into());
    }
    Ok(())
}
