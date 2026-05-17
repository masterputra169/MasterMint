# Project: MasterMint NFT Mint Bot

## Context Files

Read on demand, not all at once:

- `docs/00-README.md` — Overview
- `docs/01-ARCHITECTURE.md` — System design
- `docs/02-PROJECT-STRUCTURE.md` — Folder layout
- `docs/14-ROADMAP.md` — Phase plan
- `docs/15-CLAUDE-CODE-WORKFLOW.md` — Claude Code workflow
- Subsystem specs: `docs/03` through `docs/13`

## Current Phase

Phase 0: Setup foundation.

## Build Commands

- `cargo build --workspace`
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cd frontend && pnpm dev`
- `docker compose up -d`

## Conventions

- Rust 2021 edition.
- `tracing::instrument` on async cross-boundary functions in later phases.
- `thiserror` for typed errors, `anyhow` only at binary/API boundaries.
- No `.unwrap()` in non-test Rust code.
- No `unsafe` blocks.
- No private keys, mnemonics, or API tokens in source files.

## Current Environment Note

Rust toolchain is not installed in this environment yet. Rust verification commands are blocked until `cargo`, `rustc`, and `rustup` are available.
