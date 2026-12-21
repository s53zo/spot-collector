//! Score timestamped archive rows without real-time sleeps or live sockets.
use clap::Parser;
use spot_collector::Histogram;
use spot_engine::*;
use std::{
    io::{self, BufRead, Write},
    time::Instant,
};
#[derive(Parser)]
struct Args {
    /// Emit a diagnostic on stderr for every decision at each requested UTC epoch.
    #[arg(long = "inspect")]
    inspect: Vec<u64>,
    /// Stop at the first discrepancy with this Python output.
    #[arg(long)]
    compare: Option<std::path::PathBuf>,
    /// Skip writing the trace to stdout (useful during comparison).
    #[arg(long)]
    quiet: bool,
}
fn main() -> io::Result<()> {
    let args = Args::parse();
    let mut oracle = args
        .compare
        .map(std::fs::File::open)
        .transpose()?
        .map(io::BufReader::new);
    let mut engine = Engine::new(Config::default()).unwrap();
    let mut input = io::stdin().lock();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut line = vec![];
    let mut expected = vec![];
    let mut trace = vec![];
    let mut now = 0;
    let start = Instant::now();
    let mut times = Histogram::default();
    let mut n = 0;
    while input.read_until(b'\n', &mut line)? > 0 {
        n += 1;
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("row {n}: expected chronological epoch TAB report"),
            )
        };
        let i = line.iter().position(|&b| b == 9).ok_or_else(invalid)?;
        let timestamp = std::str::from_utf8(&line[..i])
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|t| *t >= now && *t < 253402300800)
            .ok_or_else(invalid)?;
        now = timestamp;
        let wire = line[i + 1..].strip_suffix(b"\n").unwrap_or(&line[i + 1..]);
        let begin = Instant::now();
        let d = engine.process("rbn", Role::Rbn, wire, now as f64, false);
        times.record(begin.elapsed());
        if args.inspect.contains(&now) {
            eprintln!("row={n} time={now} call={} frequency={} reason={} occupant={} strength={} votes={}/{} selected={} input={}",d.call,d.hz,d.reason,d.occupant,d.occupant_support,d.support,d.required,d.output.is_some(),String::from_utf8_lossy(wire))
        }
        if !args.quiet || oracle.is_some() {
            trace.clear();
            write!(trace, "{}\t{}\t{}\t", d.reason, d.basis, d.held as u8)?;
            if let Some(v) = d.output {
                trace.extend_from_slice(&v)
            }
            trace.push(b'\n');
            if let Some(reference) = &mut oracle {
                expected.clear();
                reference.read_until(b'\n', &mut expected)?;
                if expected != trace {
                    return Err(io::Error::other(format!(
                        "row {n} epoch {now}, input {wire:?}, Python {expected:?}, Rust {trace:?}"
                    )));
                }
            }
            if !args.quiet {
                out.write_all(&trace)?
            }
        }
        line.clear()
    }
    if n == 0 {
        return Err(io::Error::other("empty replay"));
    }
    if let Some(reference) = &mut oracle {
        if !reference.fill_buf()?.is_empty() {
            return Err(io::Error::other("reference has additional rows"));
        }
    }
    out.flush()?;
    let seconds = start.elapsed().as_secs_f64();
    eprintln!(
        "{}",
        serde_json::json!({"seconds":seconds,"rows":n,"rate":n as f64/seconds,"matched":oracle.is_some(),"processing":times.report(),"engine":engine.snapshot(now as f64)})
    );
    Ok(())
}
