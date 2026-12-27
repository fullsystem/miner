# Miner

Docker-first solo Bitcoin miner ("lottery mining"): a single container,
configured entirely through environment variables, with a dashboard that shows
real data only. Built to run on a homelab, VPS, or PaaS alongside other
projects.

Repository: `fullsystem/miner`.

## Stack

Rust (`Cargo.toml`, sources in `src/`). Ships as a container
(`Dockerfile`, `docker-compose.yml`); `assets/` holds the dashboard's static
files.

## Commands

```bash
cargo build
cargo test
cargo run
```

`target/` is build output, not source.

## Notes

- Configuration is environment variables only — no config files. Keep it that
  way; it is a stated design property.
- The dashboard shows real data only: do not add placeholder, estimated, or
  simulated values to it.

See `README.md` for the usage and deployment instructions.
