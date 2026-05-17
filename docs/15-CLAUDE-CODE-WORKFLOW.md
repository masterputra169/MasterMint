# 15 — Claude Code Workflow

How to drive Claude Code through this project without burning tokens or losing context. Tailored to your existing Claude Code optimization habits.

## First-Time Setup

```bash
git clone <repo>
cd nft-mint-bot
cp .env.example .env       # fill in real values for dev (testnet keys only at this stage)
docker compose up -d redis postgres
mkdir -p docs && cp /path/to/planning/*.md docs/
```

Add to project root: **`CLAUDE.md`** (this is the file Claude Code auto-reads at session start). Keep it short — links, not content.

```markdown
# Project: NFT Mint Bot — Tier S

## Context Files (read on demand, not all at once)
- `docs/00-README.md` — Overview
- `docs/01-ARCHITECTURE.md` — System design
- `docs/02-PROJECT-STRUCTURE.md` — Folder layout
- `docs/14-ROADMAP.md` — Phase plan (READ FIRST after architecture)
- `docs/15-CLAUDE-CODE-WORKFLOW.md` — This guide
- Subsystem specs: `docs/03` through `docs/13`

## Current Phase
**[update this every session]** — Phase X: <description>

## Build Commands
- `cargo build --workspace` / `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cd frontend && pnpm dev`
- `docker compose up -d` (Redis + Postgres)

## Conventions
- Rust 2021, edition pinned in `rust-toolchain.toml`
- `tracing::instrument` on all async cross-boundary fns
- `thiserror` for typed errors, `anyhow` only at boundaries
- No `.unwrap()` in non-test code
- `secrecy::SecretBox` for any private key material

## What NOT to do
- No new dependencies without checking workspace deps first
- No `unsafe` blocks
- No telemetry calls in hot path inner loops
- Don't merge changes that fail clippy
```

## Per-Session Pattern

### Session Start (always)

1. Confirm phase: "We're in Phase X. Today: <subgoal>."
2. Tell Claude Code which spec file is authoritative for this work:
   > "Read `docs/07-TRANSACTION-PIPELINE.md` then implement the pre-signed tx cache portion."
3. Don't paste the whole spec — just ask Claude Code to read it.

### One Task at a Time

Each session = one focused subgoal. Examples:
- "Implement `crates/wallet/src/nonce.rs` per spec §Nonce Manager. Tests included."
- "Add `POST /api/v1/targets/:id/arm` per spec §10-API-LAYER. Wire to orchestrator handle."
- "Frontend: build the AddTargetDialog component. Reference `docs/11-FRONTEND.md` §Add Target Flow."

Avoid multi-subsystem prompts — they balloon context.

### After Each Change

```bash
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

If you have `lefthook` configured, this runs on commit anyway.

## Token-Saving Habits (you already use these but worth restating)

- **Subagents for research** — when you need to explore an unfamiliar API (e.g., bloXroute auth flow), spawn a subagent: "Look up bloXroute API docs and summarize the auth + submission protocol in 30 lines."
- **Tight context** — when a file gets big, ask Claude Code to refactor into smaller modules before extending.
- **Don't paste whole files** — point at line ranges or function names.
- **Use `git diff` not `git status` to share changes** — focused output.
- **Commit often** — Claude Code can re-read git history; you don't need to keep every change in context.

## Per-Crate Recipes

### When implementing `crates/rpc`

```
Read docs/06-RPC-INFRASTRUCTURE.md.
Implement the Provider traits in crates/rpc/src/lib.rs.
Start with HttpReadProvider for Alchemy (single provider).
Tests: against mockito.
Defer Erigon-specific optimizations to Phase 6.
```

### When implementing `crates/detection`

```
Read docs/04-MINT-DETECTION.md.
Implement classify_url + OpenSea via Reservoir.
Use reqwest (already in workspace deps). Etherscan v2 integration.
Skip headless_chrome until Phase 3.
Fixtures: docs has examples to reference; download 3 real OpenSea pages and save as test fixtures.
```

### When implementing `crates/tx-pipeline`

```
Read docs/07-TRANSACTION-PIPELINE.md fully — this is hot path code.
Implement build_calldata + build_tx_request first, with bench tests.
Then sign_tx with criterion benchmark — must be <500us.
Then fire() with public mempool only (defer Flashbots).
No tracing spans inside the inner loops.
```

### When implementing frontend

```
Read docs/11-FRONTEND.md.
Set up shadcn/ui CLI: npx shadcn@latest init
Install components on demand: npx shadcn@latest add button dialog tabs ...
Build one route at a time, starting from /targets/new.
Use the WS client from lib/ws-client.ts (build it once, reuse).
```

## Debugging Loops

When something doesn't work:

1. **Reproduce in a test first.** "Add a failing test for X."
2. **Read logs together.** Paste a short log slice (not the whole journal).
3. **Confirm assumption.** "Check if `block.base_fee_per_gas` is None during sync — that might be our nil case."
4. **Don't accept guesses.** If Claude Code suggests a fix, ask "Why do you think that? What evidence?"

## Code Review Pattern

After each phase:

```
Compare crates/wallet/src/* to docs/09-WALLET-MANAGEMENT.md.
List any spec items not yet implemented and any deviations.
For each deviation, recommend keep / fix / update the spec.
```

This keeps the spec living, not stale.

## Common Failure Modes (Claude Code-Specific)

| Symptom | Cause | Fix |
|---|---|---|
| Generates a `Provider` impl that calls itself | Lost track of trait vs impl | Specify exact file path + trait location |
| Adds dependencies not in workspace | Didn't read `Cargo.toml` | Mention "use workspace deps only" |
| Writes tests that hit real network | Missed test-only feature flag | Specify "use mockito; no real RPC" |
| Drops error context | Default `?` collapsing | Ask for `.context("op X failed")` chain |
| Hot path has `dbg!` or `tracing::debug!` | Forgot perf rule | Reread `docs/07` §Critical Speed Practices |

## When to Hand-Code (don't use Claude Code)

Some things you should personally write:
- **`.env` files** — secrets touch.
- **Wallet keystore generation** — security-critical UX.
- **Initial Flashbots auth signer setup** — easy to leak the key by accident.
- **Production gas caps** — your money, your risk tolerance.
- **Testnet → mainnet switch** — final review by you.

## Suggested Branching

- `main` — stable, deployable.
- `dev` — integration branch, all PRs merge here first.
- `feat/<phase-N>-<crate>` — per Claude Code session.

Each Claude Code session opens a feat branch, ends with a clean commit and a PR to `dev`.

## Recovery After a Mess

If a session goes sideways:
- `git stash` or `git reset --hard HEAD`.
- Drop the session, start fresh with a smaller subgoal.
- If the spec itself is wrong, **fix the spec first**, then re-run.

## Pacing Reminder

- This is 9–12 weeks of work. Don't try to one-shot subsystems.
- After each phase, take a day off the code. Use it to re-read the spec and catch what changed.
- Ship small, verify often, deploy late.

## Final Note

You've done the hard part already (HyperSwing AI, Polymarket bots, CRUDE Driller). This is bigger but not harder — it's mostly bookkeeping and discipline. The constitution is in these `docs/`. Stick to them, and Claude Code stays useful instead of inventive.
