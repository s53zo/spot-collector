//! All sockets used by these integration tests are ephemeral loopback sockets.
use serde_json::{json, Value};
use spot_collector::{config, serve};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::timeout,
};
const LIMIT: Duration = Duration::from_secs(5);
async fn listen() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}
async fn accept(l: &TcpListener) -> TcpStream {
    timeout(LIMIT, l.accept()).await.unwrap().unwrap().0
}
async fn expect(s: &mut TcpStream, data: &[u8]) {
    let mut result = vec![0; data.len()];
    timeout(LIMIT, s.read_exact(&mut result))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result, data)
}
async fn until(s: &mut TcpStream, tail: &[u8]) -> Vec<u8> {
    timeout(LIMIT, async {
        let mut b = vec![];
        while !b.ends_with(tail) {
            b.push(s.read_u8().await.unwrap());
            assert!(b.len() < 65536)
        }
        b
    })
    .await
    .unwrap()
}
struct Instance {
    addr: std::net::SocketAddr,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<config::Result<Value>>,
}
impl Instance {
    async fn start(mut value: Value) -> Self {
        let l = listen().await;
        let addr = l.local_addr().unwrap();
        let (stop, rx) = oneshot::channel();
        value["listen_port"] = json!(addr.port());
        value["callsign"] = json!("TEST-23");
        let cfg = config::decode(value, std::path::Path::new(".")).unwrap();
        let task = tokio::spawn(serve(cfg, l, async {
            let _ = rx.await;
        }));
        Self { addr, stop, task }
    }
    async fn client(&self) -> TcpStream {
        let mut s = TcpStream::connect(self.addr).await.unwrap();
        expect(&mut s, b"login: ").await;
        s
    }
    async fn stop(self) -> Value {
        self.stop.send(()).unwrap();
        timeout(LIMIT, self.task).await.unwrap().unwrap().unwrap()
    }
}
#[tokio::test]
async fn separate_logins_and_command_routing() {
    let p = listen().await;
    let g = listen().await;
    let relay=Instance::start(json!({"servers":[{"address":p.local_addr().unwrap().to_string()},{"address":g.local_addr().unwrap().to_string(),"role":"gocluster","ready_text":"login:","startup_commands":["set 1","set 2"]}]})).await;
    let mut primary = accept(&p).await;
    let mut gc = accept(&g).await;
    primary.write_all(b"call:\r\n").await.unwrap();
    expect(&mut primary, b"TEST-23\r\n").await;
    gc.write_all(b"lo\xff\xfb").await.unwrap();
    gc.write_all(b"\x01gin:").await.unwrap();
    expect(&mut gc, b"TEST\r\n").await;
    assert!(timeout(Duration::from_millis(100), gc.read_u8())
        .await
        .is_err());
    gc.write_all(b" \r\nHello after login: ready\r\n")
        .await
        .unwrap();
    expect(&mut gc, b"set 1\r\nset 2\r\n").await;
    let mut c = relay.client().await;
    c.write_all(b"DX 14020 K1A CQ\xff\xff\r\n").await.unwrap();
    expect(&mut primary, b"DX 14020 K1A CQ\xff\xff\r\n").await;
    gc.write_all(b"Hello after login: ready\r\n").await.unwrap();
    expect(&mut c, b"Hello after login: ready\r\n").await;
    assert!(timeout(Duration::from_millis(100), gc.read_u8())
        .await
        .is_err());
    let stats = relay.stop().await;
    assert_eq!(stats["lost_commands"], 0);
    assert_eq!(stats["shutdown_errors"], 0)
}
#[tokio::test]
async fn primary_history_stops_at_prompt_and_does_not_affect_rbn() {
    let p = listen().await;
    let r = listen().await;
    let relay=Instance::start(json!({"servers":[{"address":p.local_addr().unwrap().to_string()},{"address":r.local_addr().unwrap().to_string(),"role":"rbn"}]})).await;
    let mut primary = accept(&p).await;
    let mut rbn = accept(&r).await;
    let mut c = relay.client().await;
    c.write_all(b"SH/DX 10\r\n").await.unwrap();
    expect(&mut primary, b"SH/DX 10\r\n").await;
    let spot = b"DX de X-#: 7000 TK0C CW 5 dB undated\r\n";
    primary.write_all(spot).await.unwrap();
    expect(&mut c, spot).await;
    rbn.write_all(spot).await.unwrap();
    rbn.write_all(b"barrier\r\n").await.unwrap();
    expect(&mut c, b"barrier\r\n").await;
    primary.write_all(b"TEST de DX1> ").await.unwrap();
    expect(&mut c, b"TEST de DX1>\r\n").await;
    primary.write_all(spot).await.unwrap();
    primary.write_all(b"done\r\n").await.unwrap();
    expect(&mut c, b"done\r\n").await;
    let stats = relay.stop().await;
    assert_eq!(stats["engine"]["cw_contest_held"], 2)
}
#[tokio::test]
async fn broadcast_order_and_idle_shutdown() {
    let p = listen().await;
    let relay =
        Instance::start(json!({"servers":[{"address":p.local_addr().unwrap().to_string()}]})).await;
    let mut primary = accept(&p).await;
    let mut a = relay.client().await;
    let mut b = relay.client().await;
    let lines: Vec<u8> = (0..4000)
        .flat_map(|i| format!("message {i}\r\n").into_bytes())
        .collect();
    let (_, _, _) = tokio::join!(
        primary.write_all(&lines),
        expect(&mut a, &lines),
        expect(&mut b, &lines)
    );
    let report = relay.stop().await;
    assert_eq!(report["processed"], 4000);
    assert_eq!(report["disconnects"], 0);
    assert_eq!(report["shutdown_errors"], 0);
    assert_eq!(a.read(&mut [0]).await.unwrap(), 0);
    assert_eq!(b.read(&mut [0]).await.unwrap(), 0)
}
#[tokio::test]
async fn interrupt_only_retires_sender_and_preserves_complete_commands() {
    let p = listen().await;
    let relay =
        Instance::start(json!({"servers":[{"address":p.local_addr().unwrap().to_string()}]})).await;
    let mut primary = accept(&p).await;
    let mut a = relay.client().await;
    let mut b = relay.client().await;
    a.write_all(b"DX 7000 GOOD\r\npartial\xff\xf4DX 7000 BAD\r\n")
        .await
        .unwrap();
    expect(&mut primary, b"DX 7000 GOOD\r\n").await;
    assert_eq!(timeout(LIMIT, a.read(&mut [0])).await.unwrap().unwrap(), 0);
    b.write_all(b"DX 7000 NEXT\r\n").await.unwrap();
    expect(&mut primary, b"DX 7000 NEXT\r\n").await;
    relay.stop().await;
}
#[tokio::test]
async fn local_commands_and_activity_are_client_specific() {
    let p = listen().await;
    let relay=Instance::start(json!({"servers":[{"address":p.local_addr().unwrap().to_string()},{"address":"127.0.0.1:1","enabled":false}]})).await;
    let mut primary = accept(&p).await;
    let mut a = relay.client().await;
    let mut b = relay.client().await;
    let spot = b"DX  de RX: 14020 K1A comment\r\n";
    primary.write_all(spot).await.unwrap();
    expect(&mut a, spot).await;
    expect(&mut b, spot).await;
    a.write_all(b"status\rlist\ruptime\rlongstatus\r")
        .await
        .unwrap();
    let status = String::from_utf8(until(&mut a, b"processing is bypassed.\n").await).unwrap();
    for token in [
        "Spot Collector | Up",
        "Feeds TCP up: 1/1",
        "Clients 2",
        "Connected clients:",
        "Server Uptime:",
        "Selected: 1",
        "Receiver frequency alignment",
        "Disabled",
        "ago",
        "Queue high water",
    ] {
        assert!(status.contains(token), "{token}")
    }
    primary.write_all(b"end\r\n").await.unwrap();
    expect(&mut b, b"end\r\n").await;
    assert!(timeout(Duration::from_millis(100), primary.read_u8())
        .await
        .is_err());
    relay.stop().await;
}
#[tokio::test]
async fn reconnect_repeats_login_and_clears_fragment() {
    let p = listen().await;
    let relay =
        Instance::start(json!({"servers":[{"address":p.local_addr().unwrap().to_string()}]})).await;
    let mut first = accept(&p).await;
    first.write_all(b"login:\r\npartial").await.unwrap();
    expect(&mut first, b"TEST-23\r\n").await;
    drop(first);
    let mut c = relay.client().await;
    c.write_all(b"connect\r\n").await.unwrap();
    let mut next = accept(&p).await;
    next.write_all(b"login:\r\nok\r\n").await.unwrap();
    expect(&mut next, b"TEST-23\r\n").await;
    until(&mut c, b"ok\r\n").await;
    let report = relay.stop().await;
    assert!(report["engine"]["source_resets"].as_u64().unwrap() >= 3)
}
#[tokio::test]
async fn inactivity_timeout_and_disabled_source() {
    let relay = Instance::start(
        json!({"client_timeout":0.1,"servers":[{"address":"127.0.0.1:1","enabled":false}]}),
    )
    .await;
    let mut c = relay.client().await;
    assert_eq!(timeout(LIMIT, c.read(&mut [0])).await.unwrap().unwrap(), 0);
    let stats = relay.stop().await;
    assert_eq!(stats["processed"], 0)
}
