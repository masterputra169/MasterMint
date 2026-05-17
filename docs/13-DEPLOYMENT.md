# 13 — Deployment & Observability

How to run this on a real VPS without it falling over.

## VPS Sizing

### Bot Node (separate from Erigon)

Recommended:
- **Hetzner CCX23** (4 vCPU, 16 GB RAM, 160 GB NVMe) — €25/mo
- Or **OVH VPS Comfort** (4 vCPU, 8 GB RAM)

The bot itself is light: <500MB RAM in steady state. CPU spikes during gas wars and detection. NVMe matters for Postgres + Redis.

### Erigon + Lighthouse (separate machine)

- **Hetzner AX52** (Ryzen 7 7700, 64 GB RAM, 2x 1TB NVMe RAID0) — ~€60/mo
- Or **AX42** if budget tight (Ryzen 5)
- Pick a Frankfurt datacenter — closer to Flashbots & most builders

### Network Topology

```
[Bot Node VPS]  ──  private network / WireGuard  ──  [Erigon Node]
       │                                                    │
       └──── public internet ──── [Flashbots, Builders, External APIs]
```

Use Hetzner vSwitch or WireGuard tunnel between the two. Backend on bot node binds `127.0.0.1:8080` only.

## Operating System

- Ubuntu 24.04 LTS (or Debian 12).
- Disable root SSH; ssh keys only.
- `unattended-upgrades` for security patches; reboot weekly during low-activity window.

## Linux Tuning

`/etc/sysctl.d/99-mintbot.conf`:
```conf
# Network
net.core.somaxconn = 65535
net.ipv4.tcp_tw_reuse = 1
net.ipv4.tcp_fin_timeout = 15
net.ipv4.ip_local_port_range = 10000 65000
net.core.rmem_max = 134217728
net.core.wmem_max = 134217728
net.ipv4.tcp_rmem = 4096 87380 67108864
net.ipv4.tcp_wmem = 4096 65536 67108864

# File descriptors
fs.file-max = 1000000
```

`/etc/security/limits.d/mintbot.conf`:
```
mintbot soft nofile 65535
mintbot hard nofile 65535
mintbot soft nproc 32768
mintbot hard nproc 32768
```

CPU governor:
```bash
sudo cpupower frequency-set -g performance
```

## User & Filesystem Layout

```bash
# Dedicated user
sudo useradd -r -m -s /bin/bash mintbot

# Directory layout
sudo mkdir -p /opt/mintbot/{bin,config,data,logs}
sudo mkdir -p /var/lib/mintbot/{wallets,redis,postgres}
sudo chown -R mintbot:mintbot /opt/mintbot /var/lib/mintbot
sudo chmod 700 /var/lib/mintbot/wallets
```

`/opt/mintbot/`:
- `bin/bot-node` — release binary
- `config/.env` — environment file (mode 600)
- `data/` — runtime artifacts
- `logs/` — JSON logs (rotated by journald)

## Systemd Units

`/etc/systemd/system/bot-node.service`:
```ini
[Unit]
Description=NFT Mint Bot — Tier S
After=network.target redis.service postgresql.service
Requires=redis.service postgresql.service

[Service]
Type=simple
User=mintbot
Group=mintbot
EnvironmentFile=/opt/mintbot/config/.env
WorkingDirectory=/opt/mintbot
ExecStart=/opt/mintbot/bin/bot-node
Restart=on-failure
RestartSec=3
StartLimitBurst=10

# Hardening
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
ReadWritePaths=/opt/mintbot/data /var/lib/mintbot
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
RestrictNamespaces=true
RestrictRealtime=true
LockPersonality=true
SystemCallArchitectures=native

# Resources
LimitNOFILE=65535
TasksMax=4096

# Logging
StandardOutput=journal
StandardError=journal
SyslogIdentifier=bot-node

[Install]
WantedBy=multi-user.target
```

`/etc/systemd/system/mintbot-frontend.service`:
```ini
[Unit]
Description=Mintbot Frontend (Next.js)
After=network.target bot-node.service

[Service]
Type=simple
User=mintbot
Group=mintbot
EnvironmentFile=/opt/mintbot/config/.env.frontend
WorkingDirectory=/opt/mintbot/frontend
ExecStart=/usr/bin/node node_modules/next/dist/bin/next start -p 3000
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
```

Enable + start:
```bash
sudo systemctl daemon-reload
sudo systemctl enable --now bot-node mintbot-frontend
sudo systemctl status bot-node
journalctl -u bot-node -f
```

## Reverse Proxy (Caddy)

If exposing the dashboard remotely (only with WireGuard or Tailscale; never raw to internet), use Caddy for TLS:

`/etc/caddy/Caddyfile`:
```
mintbot.internal {
    encode zstd gzip
    handle_path /api/* {
        reverse_proxy 127.0.0.1:8080
    }
    handle_path /ws {
        reverse_proxy 127.0.0.1:8080
    }
    handle {
        reverse_proxy 127.0.0.1:3000
    }
}
```

Use Tailscale magic DNS for `mintbot.internal`. Don't expose dashboard publicly.

## Observability Stack

### Local Pipeline

```
bot-node  ──OTel──►  otelcol  ──►  Tempo (traces)
                              ──►  Prometheus (metrics scrape)
                              ──►  Loki (logs)
                                         │
                                         ▼
                                     Grafana
```

### `docker-compose.observability.yml`

```yaml
version: "3.8"
services:
  otel-collector:
    image: otel/opentelemetry-collector-contrib:latest
    command: [--config=/etc/otelcol/config.yaml]
    volumes:
      - ./otelcol.yaml:/etc/otelcol/config.yaml:ro
    ports:
      - "127.0.0.1:4317:4317"   # OTLP gRPC
      - "127.0.0.1:4318:4318"   # OTLP HTTP

  prometheus:
    image: prom/prometheus:latest
    volumes:
      - ./prometheus.yml:/etc/prometheus/prometheus.yml:ro
      - prom-data:/prometheus
    ports:
      - "127.0.0.1:9090:9090"

  loki:
    image: grafana/loki:latest
    ports:
      - "127.0.0.1:3100:3100"
    volumes:
      - loki-data:/loki

  tempo:
    image: grafana/tempo:latest
    command: [-config.file=/etc/tempo.yaml]
    volumes:
      - ./tempo.yaml:/etc/tempo.yaml:ro
      - tempo-data:/var/tempo

  grafana:
    image: grafana/grafana:latest
    ports:
      - "127.0.0.1:3001:3000"
    volumes:
      - grafana-data:/var/lib/grafana
      - ./grafana-datasources.yaml:/etc/grafana/provisioning/datasources/ds.yaml:ro
    environment:
      - GF_AUTH_ANONYMOUS_ENABLED=false
      - GF_SECURITY_ADMIN_PASSWORD=${GRAFANA_PW}

volumes:
  prom-data:
  loki-data:
  tempo-data:
  grafana-data:
```

### Key Dashboards

Build / import these in Grafana:

1. **Hot Path Latency** — p50/p95/p99 of `tx.submit` span per channel.
2. **Block Pulse** — incoming blocks, gas used ratio, base fee trend.
3. **Mempool Pressure** — pending tx count, priority fee distribution per contract.
4. **Target Funnel** — count by status (DRAFT / ARMED / SUBMITTING / CONFIRMED / FAILED).
5. **Wallet Health** — balance, nonce, inflight count per wallet.
6. **RPC Health** — error rate, latency, WS uptime per provider.
7. **Cost Analysis** — gas paid (wei + USD), success rate, $ per successful mint.

### Key Alerts

Wire to Telegram/Discord webhook (operator-facing only):

| Alert | Condition |
|---|---|
| `RPC_DOWN` | All providers in a role failing for >30s |
| `WALLET_LOW_BALANCE` | Balance < 2× expected mint cost |
| `STUCK_NONCE` | Inflight tx age > 6 blocks |
| `HOT_PATH_REGRESSION` | p99 `tx.submit` > 50ms for 5min |
| `TARGET_FAILED_BURST` | ≥3 targets failed in last hour |
| `ERIGON_LAG` | Local block lag > 2 blocks vs hosted |
| `DISK_FULL` | <10% free on data partition |

### Tracing — Spans of Interest

```
tx.fire                        (root span per attempt)
├── tx.gas.recompute
├── tx.patch_and_sign
└── tx.broadcast
    ├── channel.public.alchemy
    ├── channel.public.erigon
    ├── channel.flashbots
    └── channel.bloxroute

detection.analyze              (per URL)
├── detection.classify
├── detection.contract_resolve
├── detection.abi_resolve
├── detection.mint_function_score
└── detection.price_resolve
```

Each span carries `target_id`, `wallet_id`, `chain_id`, `block_number` as attributes.

## Logging

JSON logs via `tracing-subscriber`. One line per event. Forward to Loki via Promtail or vector.

```rust
tracing_subscriber::fmt()
    .json()
    .with_env_filter(EnvFilter::from_default_env())
    .with_current_span(true)
    .with_span_list(false)
    .init();
```

Sample lines:
```json
{"ts":"2026-...","level":"INFO","target":"tx_pipeline","target_id":"...","msg":"tx.submit","channel":"flashbots","duration_us":3400}
{"ts":"2026-...","level":"WARN","target":"rpc","provider":"alchemy","msg":"circuit breaker opened","errors":21}
```

## Backups

### Postgres
- WAL archiving to S3-compatible store (Backblaze B2, Wasabi). Use `pgbackrest` or `wal-g`.
- Daily logical dumps via cron, encrypted with GPG, retained 30 days.

### Redis
- AOF enabled. RDB snapshot daily.
- Sync /var/lib/mintbot/redis/dump.rdb to backup location.

### Wallet keystore
- Manual: encrypted offline backup (USB drives, two locations).
- Never sync wallets to cloud, even encrypted, without operator-controlled key.

### `.env`
- Encrypted backup with `age` or `sops`.
- Document recovery procedure.

## Restore Procedure (write it down before you need it)

1. Provision new VPS, install OS + Rust toolchain + Node + Caddy.
2. Restore Postgres from latest WAL + base backup.
3. Restore Redis AOF.
4. Restore wallet keystores from offline backup.
5. Decrypt `.env`, verify secrets present.
6. Build bot-node from git tag.
7. Start services. Verify health endpoint.
8. Resync wallet nonces from on-chain.

## Security Checklist

- [ ] `ufw` configured: only SSH + Tailscale ports open.
- [ ] SSH password auth disabled; keys only.
- [ ] Fail2ban for SSH.
- [ ] `mintbot` user has no sudo.
- [ ] Wallet keystore directory mode 700, owned by `mintbot`.
- [ ] `.env` mode 600, owned by `mintbot`.
- [ ] Auth tokens regenerated from `/dev/urandom` (32 bytes hex).
- [ ] Flashbots auth signer key separate from any wallet key.
- [ ] Backups encrypted with operator-only keys.
- [ ] Tailscale ACLs restrict dashboard access to operator devices.
- [ ] Grafana admin password not default.
- [ ] Periodic `apt upgrade` and reboot scheduled.

## Pre-Launch Smoke Test

Before going live with funded wallets:

1. Deploy to VPS.
2. Connect to Sepolia or Holesky testnet (set `chain_id` accordingly).
3. Fund testnet wallet from faucet.
4. Add a test target (deploy your own ERC721 first; use it as the target contract).
5. Arm + manually trigger.
6. Verify confirmation in <2 blocks.
7. Verify all dashboards populate.
8. Verify alerts fire when you simulate failures (kill RPC container, drain wallet, etc.).
9. Run for 24h continuously without restart.
10. Then switch to mainnet config.

## Resource Budget

| Resource | Budget | Notes |
|---|---|---|
| Bot node CPU | <50% avg, <80% peak | Spikes during mints OK |
| Bot node RAM | <2GB | Most is Redis cache |
| Bot node disk | <20GB | Postgres + logs |
| Erigon RAM | 32GB | Strict — undersized = sync issues |
| Erigon disk | 2TB | Pruned full node |
| Network | <100 Mbps avg | Spikes during sync |

If you blow these budgets, profile first; don't just upgrade hardware.
