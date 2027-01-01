# Deploying `molo-chat-server` on Debian 12 (1 vCPU / 1 GB RAM VPS)

Single-binary Rust TLS 1.3 + WebSocket + SQLite WAL server (`mimalloc`, 4-file architecture) targeting **8,000–10,000 concurrent sessions** within a `<= 700 MiB` RSS + kernel `sk_buff` envelope.

## 1. Build Prerequisites (Debian 12)

```bash
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config ca-certificates curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"

cargo build --release --manifest-path services/Cargo.toml --bin molo-chat-server
sudo install -m 0755 services/target/release/molo-chat-server /usr/local/bin/molo-chat-server
```

## 2. Service User, Directories & Token Keyring

```bash
sudo useradd --system --home /var/lib/molo --shell /usr/sbin/nologin molo
sudo install -d -o molo -g molo -m 0700 /var/lib/molo
sudo install -d -o root -g molo -m 0750 /etc/molo /etc/molo/tls

# Generate primary key (kid=1, 32 random bytes as 64 hex chars); supports up to 4 keys for zero-downtime rotation
printf '1:%s\n' "$(openssl rand -hex 32)" | sudo tee /etc/molo/token-keys.txt >/dev/null
sudo chown root:molo /etc/molo/token-keys.txt
sudo chmod 0640 /etc/molo/token-keys.txt
```

## 3. ACME ECDSA P-256 Certificate + Zero-Downtime Rotation

Use `certbot` or `acme.sh` with `--key-type ecdsa --elliptic-curve secp256r1` (or `Ed25519`), copying `fullchain.pem` / `privkey.pem` to `/etc/molo/tls/` (`0640 root:molo`).

`molo-chat-server` automatically polls certificate `mtime` every 10 minutes AND supports instant reload via `SIGHUP`:

```bash
# ACME deploy hook (0 dropped WebSocket connections!)
sudo systemctl reload molo-chat-server
```

## 4. Kernel Sysctl & Systemd Unit

```bash
sudo cp services/deploy/99-molo-net.conf /etc/sysctl.d/99-molo-net.conf
sudo sysctl --system

sudo cp services/deploy/molo-chat-server.service /etc/systemd/system/molo-chat-server.service
sudo systemctl daemon-reload
sudo systemctl enable --now molo-chat-server
```

## 5. Local Health, Prometheus Metrics & UDS Admin CLI (`ctl`)

- **Health probe (localhost only):** `curl -fsS http://127.0.0.1:9100/healthz` (`200 OK`, or `503` in `degraded_enospc` / draining).
- **Prometheus metrics:** `curl -fsS http://127.0.0.1:9100/metrics` (`molo_active_conns`, `molo_online_total`, `molo_in_game_total`, `molo_cert_expiry_ts`, `molo_degraded_enospc`, `molo_broadcast_lock_wait_us_*`).
- **Admin CLI over Unix Domain Socket (`/run/molo/admin.sock`, `0700`/`0600`):**

```bash
sudo -u molo /usr/local/bin/molo-chat-server ctl status
sudo -u molo /usr/local/bin/molo-chat-server ctl motd "Добро пожаловать в Мохаве!"
sudo -u molo /usr/local/bin/molo-chat-server ctl slowmode 0 5
sudo -u molo /usr/local/bin/molo-chat-server ctl mute <peer_id> 15     # 0 = unmute
sudo -u molo /usr/local/bin/molo-chat-server ctl revoke <peer_id> 720
sudo -u molo /usr/local/bin/molo-chat-server ctl ban 203.0.113.0/24 24
sudo -u molo /usr/local/bin/molo-chat-server ctl unban 203.0.113.0/24
```

- **ENOSPC Recovery:** If the disk fills up, `molo-chat-server` enters read-only `degraded_enospc` (`SendMsg -> Ack(4)`, `/healthz -> 503`, watchdog stays alive to prevent crash-loops). After freeing disk space, run `sudo systemctl restart molo-chat-server`.
