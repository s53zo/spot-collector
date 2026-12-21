use super::*;
use std::io;
use telnet::{encode, Decoder};
use tokio::{
    io::{AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};
fn tune(stream: &TcpStream) {
    let ka = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(30))
        .with_retries(4);
    if let Err(e) = socket2::SockRef::from(stream).set_tcp_keepalive(&ka) {
        tracing::debug!(%e,"keepalive unavailable")
    }
    let _ = stream.set_nodelay(true);
}
async fn write(w: &mut (impl AsyncWrite + Unpin), b: &[u8]) -> io::Result<()> {
    timeout(Duration::from_secs(5), w.write_all(b)).await?
}
async fn send(tx: &Tx, e: Event) -> io::Result<()> {
    tx.send(e)
        .await
        .map_err(|_| io::ErrorKind::BrokenPipe.into())
}
async fn connection(
    i: usize,
    c: &Source,
    secs: f64,
    tx: &Tx,
    logged: &mut bool,
    ingress: &Arc<Semaphore>,
) -> io::Result<()> {
    let stream = timeout(Duration::from_secs(30), TcpStream::connect(&c.address)).await??;
    tune(&stream);
    let (mut r, mut w) = stream.into_split();
    let (up, mut commands) = mpsc::channel::<Outbound>(256);
    send(tx, Event::Up(i, up.clone())).await?;
    // The writer is scoped to this socket epoch. A disconnect cancels pending
    // writes. Manual commands are never replayed on the next login.
    let writer = async {
        while let Some(cmd) = commands.recv().await {
            write(&mut w, &cmd.data).await?;
            if cmd.manual {
                send(tx, Event::Written(i, cmd.history)).await?
            } else if cmd.data == login_data(c) {
                send(tx, Event::Login(i)).await?
            }
        }
        Ok(())
    };
    let reader = async {
        let mut decoder = Decoder::default();
        let mut buf = [0; 8192];
        let mut setup = false;
        loop {
            let n = if secs == 0. {
                r.read(&mut buf).await?
            } else {
                timeout(Duration::from_secs_f64(secs), r.read(&mut buf)).await??
            };
            if n == 0 {
                return Ok(());
            }
            let mut lines = decoder.feed(&buf[..n], false)?;
            if !*logged {
                lines.extend(decoder.take_login())
            }
            for line in lines {
                if !*logged && telnet::login(&line) {
                    up.send(Outbound {
                        data: login_data(c),
                        manual: false,
                        history: false,
                    })
                    .await
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
                    *logged = true;
                } else if *logged
                    && !setup
                    && !telnet::login(&line)
                    && !c.ready_text.is_empty()
                    && line
                        .windows(c.ready_text.len())
                        .any(|x| x == c.ready_text.as_bytes())
                {
                    for cmd in c.startup_commands.iter().flatten() {
                        up.send(Outbound {
                            data: encode(cmd.as_bytes().to_vec(), true),
                            manual: false,
                            history: false,
                        })
                        .await
                        .map_err(|_| io::ErrorKind::BrokenPipe)?;
                    }
                    setup = true
                }
                if c.direction != "out" {
                    let arrival = Instant::now();
                    let permit = ingress
                        .clone()
                        .acquire_many_owned(line.len() as u32)
                        .await
                        .unwrap();
                    send(tx, Event::Line(i, line, arrival, permit)).await?
                }
            }
        }
    };
    tokio::select! {biased; r=writer=>r,r=reader=>r}
}
fn login_data(c: &Source) -> Vec<u8> {
    encode(c.callsign.as_ref().unwrap().as_bytes().to_vec(), true)
}
pub(super) async fn upstream(
    i: usize,
    c: Source,
    secs: f64,
    tx: Tx,
    wake: Arc<tokio::sync::Notify>,
    ingress: Arc<Semaphore>,
) {
    let mut delay = 1;
    loop {
        let mut logged = false;
        if let Err(e) = connection(i, &c, secs, &tx, &mut logged, &ingress).await {
            tracing::error!(source=%c.name,%e,"upstream disconnected")
        }
        if send(&tx, Event::Down(i)).await.is_err() {
            break;
        }
        if logged {
            delay = 1
        }
        let jitter = Duration::from_nanos(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos() as u64,
        );
        tokio::select! {_=sleep(Duration::from_secs(delay)+jitter)=>(),_=wake.notified()=>()}
        delay = (delay * 2).min(300);
    }
}
pub(super) async fn client(
    stream: TcpStream,
    id: usize,
    secs: f64,
    tx: Tx,
    _permit: tokio::sync::OwnedSemaphorePermit,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> bool {
    tune(&stream);
    let Ok(addr) = stream.peer_addr() else {
        return true;
    };
    let (mut r, mut w) = stream.into_split();
    let (q, mut rx) = mpsc::channel::<Packet>(2048);
    let bytes = Arc::new(tokio::sync::Semaphore::new(4 * 1024 * 1024));
    let cancel = Arc::new(Notify::new());
    if send(
        &tx,
        Event::Join(
            id,
            Client {
                addr,
                q,
                bytes,
                cancel: cancel.clone(),
            },
        ),
    )
    .await
    .is_err()
    {
        return true;
    }
    let receive = async {
        let mut buf = [0; 4096];
        let mut decoder = Decoder::default();
        loop {
            let n = if secs == 0. {
                r.read(&mut buf).await?
            } else {
                timeout(Duration::from_secs_f64(secs), r.read(&mut buf)).await??
            };
            if n == 0 {
                break;
            }
            for line in decoder.feed(&buf[..n], true)? {
                send(&tx, Event::Command(id, line)).await?
            }
            if decoder.interrupted {
                break;
            }
        }
        Ok::<(), io::Error>(())
    };
    let writer = async {
        let mut batch = Vec::with_capacity(65536);
        while let Some((data, _permit)) = rx.recv().await {
            batch.clear();
            batch.extend_from_slice(&data);
            while batch.len() < 65536 {
                if let Ok((more, _)) = rx.try_recv() {
                    batch.extend_from_slice(&more)
                } else {
                    break;
                }
            }
            write(&mut w, &batch).await?;
        }
        w.shutdown().await
    };
    tokio::pin!(writer);
    let result = tokio::select! {
    _=cancel.notified()=>return false,
    result=&mut writer=>result,
    result=receive=>result,
    _=stop.changed()=>tokio::select!{_=cancel.notified()=>return false,r=writer=>r}
    };
    if let Err(ref e) = result {
        tracing::debug!(%addr,%e,"client closed")
    }
    let _ = send(&tx, Event::Leave(id, result.is_err())).await;
    result.is_err()
}
