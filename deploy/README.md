# Proposed Linux cutover and rollback

These are preparation notes. No installation or service change is performed by building or testing.

Build natively from the reviewed local commit on each target with stable Rust (tested with rustc 1.100.1, aarch64-apple-darwin), Cargo and a C linker. Use Apple command line tools on macOS, or the distribution build tools on Linux. On Linux check that rustc -vV prints x86_64-unknown-linux-gnu or aarch64-unknown-linux-gnu as appropriate. Record the compiler version, Git commit and binary checksum. A macOS executable cannot be used on Linux.

    cargo test --workspace --locked
    cargo build --release --workspace --locked
    target/release/spot-collector-bench 10000 --clients 3
    shasum -a 256 target/release/spot-collector  # macOS
    sha256sum target/release/spot-collector     # Linux

Run the benchmark from the repository root with its bundled gzip sample. Test the relay against loopback simulators first. The example uses only loopback upstreams but the listener binds all IPv4 interfaces. Restrict access to trusted clients using the host firewall before starting a service. Telnet has no authentication or encryption.

For a separately authorized maintenance window, inventory any additional instances including ZO, their ports, units and restart policies. Preserve the existing Python files, units, JSON and settings, save backups with restricted permissions and record the enabled state. The proposed unit assumes the default Python service name. Adapt it if necessary. Check /opt/spot-collector is traversable by the dynamic service user and its JSON and referenced settings are readable. For restricted files configure a dedicated read-only group via SupplementaryGroups. Never make secrets public. Use an unprivileged port.

Before stopping Python, run the offline configuration check below with equivalent service read permissions. Resolve any errors while the original service remains available. Stage the Rust executable and unit under distinct names. From the verified Linux build tree as an administrator:

    install -m 0755 target/release/spot-collector /opt/spot-collector/spot-collector-rust
    install -m 0644 deploy/spot-collector-rust.service /etc/systemd/system/
    systemctl daemon-reload
    systemd-analyze verify /etc/systemd/system/spot-collector-rust.service
    /opt/spot-collector/spot-collector-rust --config /opt/spot-collector/spot-collector.json --check-config
    systemctl stop spot-collector.service
    systemctl start spot-collector-rust.service
    systemctl status spot-collector-rust.service
    journalctl -u spot-collector-rust.service -n 100

Validate every login, ready sequence, command routing, logger receipt and status counters before enabling boot startup. Avoid duplicate sessions. If accepted, disable the old boot unit and enable the Rust unit. If anything fails, stop and disable Rust before restarting Python.

    systemctl disable --now spot-collector-rust.service
    systemctl start spot-collector.service
    systemctl status spot-collector.service

Restore Python's previous enablement and verify status and client delivery. Both implementations rebuild volatile evidence after restart. A rollback cannot recover traffic during downtime.
