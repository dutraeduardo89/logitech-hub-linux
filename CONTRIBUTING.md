# Contributing to Logitech Hub Linux

Thank you for helping build an open-source, offline-first peripheral manager for Linux.

## Branching & Commits

- Branch from `develop` (never commit directly to `main`).
- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`, `chore:`, `refactor:`, `test:`.

## Validation Checklist

Before opening a pull request, run:

```bash
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

## Adding Hardware Support

See [docs/ADDING_DEVICES.md](docs/ADDING_DEVICES.md) for how to register a new USB ID, implement `HeadsetDevice` / `MouseDevice` / `RgbDevice`, and add unit tests with mock backends.
