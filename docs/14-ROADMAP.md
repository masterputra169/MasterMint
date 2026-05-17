# 14 — Roadmap

Phased implementation order. Don't skip phases — each is a checkpoint where you stop, validate, and recover from mistakes cheaply.

## Phase 0 — Setup (1–2 days)

**Goal:** Repo exists, builds, runs `cargo test` clean.

- [ ] Clone empty repo, copy these planning files to `docs/`.
- [ ] Set up Cargo workspace per `02-PROJECT-STRUCTURE.md`.
- [ ] Set up Next.js scaffold + Tailwind v4 + shadcn/ui.
- [ ] `docker-compose.yml` for Redis + Postgres dev environment.
- [ ] `.env.example` filled in.
- [ ] CI: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `pnpm typecheck`, `pnpm build`.
- [ ] Pre-commit hooks via `lefthook` or similar.

**Definition of done:** `cargo build --workspace` succeeds, `pnpm dev` shows a placeholder dashboard, CI green.

## Phase 1 — Core Skeleton (3–5 days)

**Goal:** A bot that connects to Ethereum and reports current block.

Files: `02`, `03`, `06`, `09`, `12`.

- [ ] `crates/core` — basic types (`MintTarget`, `MintConfig`, errors).
- [ ] `crates/rpc` — `RpcManager` with HTTP + WS, single Alchemy provider (no failover yet).
- [ ] `crates/store` — Redis + Postgres connection, migrations, basic `WalletRepo` + `TargetRepo`.
- [ ] `crates/wallet` — keystore loading, single-wallet decryption, nonce tracker (basic).
- [ ] `crates/bot-node` — wires it together, prints "block N" every block.
- [ ] Trivial REST: `GET /api/v1/health`, `GET /api/v1/system/info`.

**Definition of done:** Bot logs new blocks from mainnet to console for 1 hour straight without crashing. Frontend shows current block via REST poll.

## Phase 2 — Detection Pipeline (4–7 days)

**Goal:** Paste OpenSea drop URL → get a complete `MintConfig` proposal.

Files: `04`, `10` (detection endpoints).

- [ ] `crates/detection` — URL classify, OpenSea via Reservoir, Etherscan v2 ABI fetch.
- [ ] Mint function heuristic with scoring.
- [ ] Confidence scoring + warnings.
- [ ] `POST /api/v1/detection/analyze` endpoint.
- [ ] Frontend: paste URL form + report display (read-only).
- [ ] Caching in Redis.

**Definition of done:** Top 5 OpenSea drops from the past month return `Confidence::High` reports. Three custom-site mints produce usable reports (manual review acceptable).

## Phase 3 — Custom Site Detection (3–5 days)

**Goal:** Custom project websites work reasonably well.

Files: `04` (custom site section).

- [ ] Static HTML scan with regex + heuristics.
- [ ] Headless Chrome fallback (`headless_chrome`) for SPAs.
- [ ] Multi-candidate ranking.
- [ ] Operator review UI (pick from candidates, edit fields).
- [ ] Bytecode-based ABI heuristic for unverified contracts.

**Definition of done:** Tested on 10+ custom mint sites, ≥70% produce usable config without manual ABI input.

## Phase 4 — Mempool & Triggers (3–5 days)

**Goal:** Bot detects sale-active state changes, pending tx patterns, contract deployments.

Files: `08`.

- [ ] `crates/mempool` — block + pending subscriptions.
- [ ] Storage slot watcher with Multicall3 batching.
- [ ] Pending tx pattern matcher.
- [ ] Contract deployment detection.
- [ ] `InflightRegistry` (placeholder; populated in Phase 6).
- [ ] WS event broadcast wired to API layer.

**Definition of done:** Test target on Holesky transitions ARMED → TRIGGERED automatically when sale flag flips. Frontend shows trigger event in real time.

## Phase 5 — Gas Oracle (2–4 days)

**Goal:** Live gas params recomputed every block, exposed to frontend.

Files: `05`.

- [ ] `crates/gas-oracle` — fee history rolling window.
- [ ] EIP-1559 base fee prediction.
- [ ] All four modes (Conservative / Auto / Aggressive / Custom).
- [ ] Competitor tracker stub (full impl in Phase 6).
- [ ] `GET /api/v1/gas/current`, `GET /api/v1/gas/preview`.
- [ ] Frontend gas panel with live updates via WS.

**Definition of done:** Gas panel updates within 200ms of new block. Mode switching produces visibly different numbers.

## Phase 6 — Transaction Pipeline (4–7 days, hardest phase)

**Goal:** Full submit-to-mainnet capability via public mempool. No Flashbots yet.

Files: `07`.

- [ ] `crates/tx-pipeline` — calldata encoding, signing, raw tx submission.
- [ ] Pre-signed tx cache in Redis.
- [ ] Multi-wallet stagger bidding.
- [ ] Inflight registry populated; tx confirmation detection.
- [ ] RBF logic.
- [ ] Hot path benchmarks (criterion).
- [ ] Cancellation logic.

**Definition of done:** End-to-end test on Holesky: arm test target, manual trigger, tx submitted, confirmed, status updated. Hot path benchmark p99 <2ms.

## Phase 7 — Private Order Flow (3–5 days)

**Goal:** Flashbots and bloXroute submission alongside public mempool.

Files: `06` (Flashbots section), `07`.

- [ ] Flashbots auth signer setup.
- [ ] `eth_sendBundle` implementation.
- [ ] Multi-builder cross-submission.
- [ ] bloXroute integration (if you have an account).
- [ ] MEV-Share opt-in (optional).
- [ ] Cancel bundle logic.

**Definition of done:** Tested via Flashbots simulation API. Bundle submission p99 <5ms. Multi-builder fan-out verified.

## Phase 8 — Orchestrator State Machine (2–4 days)

**Goal:** Targets transition cleanly through all states with proper event emission.

Files: `03` (orchestrator section), `12` (event sourcing).

- [ ] Full state machine with append-only events.
- [ ] Idempotent transitions (Lua scripts in Redis).
- [ ] Recovery on restart: rehydrate from Redis, then Postgres.
- [ ] Cooldown handling (post-success cleanup).

**Definition of done:** Bot restart mid-mint resumes correctly without double-submission.

## Phase 9 — Frontend Polish (3–5 days)

**Goal:** Operator-grade dashboard.

Files: `11`.

- [ ] Live target detail view with channel breakdown.
- [ ] Wallet management UI (import, generate, balance refresh).
- [ ] Live mempool feed with contract filter.
- [ ] Gas oracle live view with sparkline.
- [ ] Settings page (RPC config, etc.).
- [ ] Sonner toasts for all errors.
- [ ] Connection lost banner + auto-reconnect.

**Definition of done:** Operator can complete full paste→arm→fire flow without using terminal.

## Phase 10 — Observability (2–3 days)

**Goal:** Production-grade visibility.

Files: `13`.

- [ ] OpenTelemetry instrumentation across all crates.
- [ ] OTel collector + Prometheus + Loki + Tempo setup.
- [ ] Grafana dashboards (latency, mempool, targets, wallets, RPC, cost).
- [ ] Alert routing.
- [ ] Structured JSON logs everywhere.

**Definition of done:** All key dashboards populated. Alerts fire on simulated failures.

## Phase 11 — Hardening (3–5 days)

**Goal:** Won't fall over in production.

- [ ] RPC failover battle-tested (chaos test: kill providers randomly).
- [ ] Circuit breakers tuned.
- [ ] Wallet recovery procedures documented + drilled.
- [ ] Stuck nonce auto-recovery validated.
- [ ] Memory leak check (24h soak test).
- [ ] All `.unwrap()` reviewed; replaced with proper error handling in non-bench code.
- [ ] All `TODO`s tracked or resolved.

**Definition of done:** 72h continuous run on mainnet (with un-armed targets, just observing) without crash, leak, or alert noise.

## Phase 12 — Deployment & Launch (1–2 days)

**Goal:** Running on real VPS with real money.

Files: `13`.

- [ ] Erigon node syncing on dedicated host.
- [ ] Bot VPS provisioned and configured.
- [ ] Systemd units installed.
- [ ] Backups configured + tested (restore drill).
- [ ] Tailscale + Caddy for dashboard access.
- [ ] First small-stakes mint attempt.

**Definition of done:** Successful live mint, not for profit, just to validate.

## Roadmap Beyond v1

These intentionally not in v1:

- **L2 expansion** (Base, Optimism, Arbitrum) — fork RPC layer, parameterize chain_id everywhere. Plan: another 5–7 days.
- **Captcha-gated sites** — likely won't ship; ToS risk.
- **Auto-resell after mint** — separate bot.
- **Hardware wallet support** — latency too high; if implemented, only for ARM-time pre-signing, not hot path.
- **Multi-operator collaboration** — would need real auth, audit, tenancy. Major surgery.
- **Cloud SaaS deployment** — fundamentally changes threat model. Not planned.

## Time Estimate (Solo Dev)

Realistic: 9–12 weeks of focused work for v1 (Phases 0–12). 
Optimistic: 6–8 weeks if you've done similar before (you have, with HyperSwing AI etc.).

## Working with Claude Code

Each phase maps to one or more `docs/` files. Hand them in order:

```
Phase 0   → 02-PROJECT-STRUCTURE.md
Phase 1   → 03-CORE-ENGINE.md, 06-RPC-INFRASTRUCTURE.md (subset), 09-WALLET-MANAGEMENT.md, 12-DATA-LAYER.md
Phase 2-3 → 04-MINT-DETECTION.md, 10-API-LAYER.md (detection routes)
Phase 4   → 08-MEMPOOL-MONITOR.md
Phase 5   → 05-GAS-STRATEGY.md
Phase 6-7 → 07-TRANSACTION-PIPELINE.md, 06-RPC-INFRASTRUCTURE.md (Flashbots)
Phase 8   → 03-CORE-ENGINE.md (orchestrator), 12-DATA-LAYER.md (events)
Phase 9   → 11-FRONTEND.md, 10-API-LAYER.md (full)
Phase 10  → 13-DEPLOYMENT.md (observability section)
Phase 11  → all (hardening passes)
Phase 12  → 13-DEPLOYMENT.md
```

See `15-CLAUDE-CODE-WORKFLOW.md` for how to drive Claude Code effectively.
