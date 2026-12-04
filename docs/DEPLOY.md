On the web: https://weechatradio.com/docs/deploy.html

# Deploy on DigitalOcean

## What you need

- A DigitalOcean account
- Domain `weechatradio.com` (already owned)
- A 2 GB Ubuntu LTS droplet
- A GitHub repo with Actions secrets: `DROPLET_HOST`, `DROPLET_USER`, `DROPLET_SSH_KEY`

## DNS

Create A records, all pointing at the droplet IP:

- `weechatradio.com`
- `www.weechatradio.com`
- `hub.weechatradio.com`
- `api.weechatradio.com`

And one NS record, so the hub answers for the station names (`m7xyz.lan.weechatradio.com`) that let a station's web page open with no certificate warning:

- `lan.weechatradio.com` NS `hub.weechatradio.com`

The deploy publishes the hub's DNS on the droplet's public address, port 53 (UDP and TCP). If a DigitalOcean cloud firewall sits in front of the droplet, allow port 53 there too.

## Steps

1. Create a 2 GB Ubuntu droplet in a region close to you. Allow ports 22, 80, 443.

2. Copy `deploy/` to the droplet (or clone this repo).

3. Copy `deploy/.env.example` to `/opt/wcr/.env` and set `WCR_DOMAIN=weechatradio.com`. The hub also reads `RESEND_API_KEY` and `RESEND_WEBHOOK_SECRET` from that file. The deploy workflow writes those two from GitHub Actions secrets when they are set. `WCR_MAIL_DAILY_CAP` (optional, default 1000) caps how much mail the hub sends in a day; keep it below the Resend plan's daily quota. Each station is also limited (20 mails an hour and 100 a day per author, 60 an hour and 300 a day per posting station, 120 an hour per IP; copy-to code emails 3 an hour per station and 10 an hour per IP).

4. Point cloud-init at `deploy/cloud-init.yaml` on first boot, **or** run:

   ```
   cd /opt/wcr
   docker compose -f deploy/docker-compose.yml up -d
   ```

5. Caddy issues certificates for the three names. Wait a minute.

6. GitHub Actions workflow `.github/workflows/deploy.yml` rebuilds images (`wcr` and `wcr-path`) and `docker compose pull && up -d` on each push to `main`.

The path helper (`services/path`, image `ghcr.io/thaum-labs/wcr-path`) answers `POST /api/path` behind Caddy on the main site. It is a separate binary from the hub.

## App version vs website

The website, hub image, and path image update on every push to `main`. That does not bump the app version and does not make `wcr update` download anything.

Bump `Cargo.toml`, OpenAPI `info.version`, the numbered changelog, and a `v*` tag **only** when `wcr` / `wcr-gui` behaviour (or the bits inside the binary) change. `wcr update` follows those tags.

## Backups

Production uses **SQLite** inside the `hub` container (`/data/hub.db` and telemetry DB). Optional nightly copy:

```
docker compose -f deploy/docker-compose.yml exec -T hub \
  sh -c 'tar -czf - /data/*.db' > /var/backups/wcr-sqlite-$(date +%F).tar.gz
```

Copy the archive off the droplet (DO Spaces, `scp`, etc.). To restore, stop the stack, replace `/data/*.db` in the `wcr-data` volume, and `docker compose up -d`.

## How you know it worked

- `https://weechatradio.com` shows the homepage, and `/map.html` the map
- `https://hub.weechatradio.com/healthz` prints `ok`
- `https://hub.weechatradio.com/version` shows the commit you just pushed
- `wcr node` on a laptop connects to `wss://hub.weechatradio.com/ws`
