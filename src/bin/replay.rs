use spot_engine::*;
use std::io::{self, BufRead, Write};
fn main() -> io::Result<()> {
    let mut engine = Engine::new(Config::default()).unwrap();
    let mut input = io::stdin().lock();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut line = vec![];
    let mut now = 0.;
    let start = std::time::Instant::now();
    while input.read_until(b'\n', &mut line)? > 0 {
        let Some(i) = line.iter().position(|&b| b == 9) else {
            panic!("expected epoch TAB report")
        };
        now = std::str::from_utf8(&line[..i]).unwrap().parse().unwrap();
        let d = engine.process(
            "rbn",
            Role::Rbn,
            line[i + 1..].strip_suffix(b"\n").unwrap_or(&line[i + 1..]),
            now,
            false,
        );
        write!(out, "{}\t{}\t{}\t", d.reason, d.basis, d.held as u8)?;
        if let Some(v) = d.output {
            out.write_all(&v)?
        }
        out.write_all(b"\n")?;
        line.clear()
    }
    out.flush()?;
    eprintln!(
        "{:.3}s {:?}",
        start.elapsed().as_secs_f64(),
        engine.snapshot(now)
    );
    Ok(())
}
