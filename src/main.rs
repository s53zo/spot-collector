use spot_collector::{config, serve};
#[tokio::main(worker_threads = 2)]
async fn main() -> config::Result<()> {
    let (c, check) = config::load()?;
    if check {
        println!("Configuration valid ({} sources)", c.servers.len());
        return Ok(());
    }
    tracing_subscriber::fmt()
        .with_max_level(if c.debug {
            tracing::Level::DEBUG
        } else {
            tracing::Level::INFO
        })
        .init();
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", c.listen_port)).await?;
    tracing::info!(addr=%listener.local_addr()?,"listening");
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let summary = serve(c, listener, async {
        tokio::select! {_=tokio::signal::ctrl_c()=>(),_=term.recv()=>()}
    })
    .await?;
    tracing::info!(%summary,"shutdown");
    Ok(())
}
