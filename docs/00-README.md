# NFT Mint Bot — Tier S (Ethereum)

High-performance NFT minting bot designed to compete in gas wars on Ethereum mainnet. Built for OpenSea drops and custom project websites with auto-detection from a pasted URL.

## Goals

1. **Sub-50ms hot-path latency** from trigger detection → transaction broadcast.
2. **Multi-channel submission**: public mempool + Flashbots + bloXroute simultaneously.
3. **Auto-detection pipeline** that takes a URL (OpenSea drop or custom site) and produces a complete mint configuration without manual ABI hunting.
4. **Simple operator UI** for monitoring + adding targets.
5. **Self-custodial**: keys never leave the operator's machine; signing service is local-only.

## Tech Stack (Tier S)

| Layer | Choice | Why |
|---|---|---|
| Hot-path engine | **Rust** + `alloy-rs` | Zero-allocation TX construction, predictable latency, no GC |
| Async runtime | **Tokio** | Industry standard, excellent multi-RPC concurrency |
| Detection helpers | **Rust** + `headless_chrome` (optional Python fallback) | Fast HTML parsing; headless only when needed |
| RPC | **Self-hosted Erigon** + Alchemy/QuickNode fallback | Sub-10ms mempool latency |
| Private order flow | **Flashbots Protect**, **MEV-Share**, **bloXroute** | Anti-frontrun + top-of-block placement |
| Frontend | **Next.js 15** + Tailwind v4 + shadcn/ui | Fast iteration, real-time WS dashboard |
| API gateway | **Axum** (Rust) — REST + WebSocket | Same process as engine, no IPC overhead |
| State store | **Redis** (hot state) + **Postgres** (history) | Redis for nonce/tx state, Postgres for audit |
| Deployment | **Bare-metal VPS** (Hetzner Frankfurt or OVH) | Co-located near major builders |
| Observability | **OpenTelemetry** → **Grafana + Loki + Tempo** | Latency histograms per stage |

## File Index

Read in this order. Each file is self-contained enough to feed individually to Claude Code.

| # | File | Purpose |
|---|---|---|
| 00 | `00-README.md` | This file |
| 01 | `01-ARCHITECTURE.md` | System design, component diagram, data flow |
| 02 | `02-PROJECT-STRUCTURE.md` | Cargo workspace + Next.js monorepo layout |
| 03 | `03-CORE-ENGINE.md` | Rust backend services overview |
| 04 | `04-MINT-DETECTION.md` | URL → mint config pipeline (OpenSea + custom) |
| 05 | `05-GAS-STRATEGY.md` | EIP-1559 dynamic bidding, percentile model |
| 06 | `06-RPC-INFRASTRUCTURE.md` | Erigon self-host, multi-provider, WS subs |
| 07 | `07-TRANSACTION-PIPELINE.md` | Pre-signing, multi-channel submission, Flashbots |
| 08 | `08-MEMPOOL-MONITOR.md` | Trigger detection, contract state watching |
| 09 | `09-WALLET-MANAGEMENT.md` | Multi-wallet, nonce tracking, key security |
| 10 | `10-API-LAYER.md` | REST + WebSocket contracts |
| 11 | `11-FRONTEND.md` | Next.js dashboard spec |
| 12 | `12-DATA-LAYER.md` | Redis + Postgres schemas |
| 13 | `13-DEPLOYMENT.md` | VPS sizing, systemd, observability |
| 14 | `14-ROADMAP.md` | Phased implementation order |
| 15 | `15-CLAUDE-CODE-WORKFLOW.md` | How to drive Claude Code with this plan |

## Quick Start (Reading Order)

1. Skim `01-ARCHITECTURE.md` for the big picture.
2. Read `14-ROADMAP.md` to understand phasing.
3. Start with Phase 1 files: `02`, `03`, `06`, `09`.
4. Hand each phase's files to Claude Code one at a time.
5. Use `15-CLAUDE-CODE-WORKFLOW.md` as your operating manual.

## Honest Disclaimers

- Mainnet gas wars in 2026 are dominated by professional searchers with custom builders. This bot will be competitive against amateur/mid-tier bots, not against top-tier MEV teams running co-located with builders.
- Better odds: niche drops, custom-site mints with weaker bot protection, L2 expansions of this codebase.
- This is operational tooling. You are responsible for legal compliance in your jurisdiction (some chains/marketplaces forbid bot use in ToS).
- Never run with funded wallets until end-to-end tested on Sepolia/Holesky.

## Non-Goals

- Cross-chain at launch (Ethereum mainnet only; L2s are roadmap).
- Sniping listed NFTs on secondary markets (different problem; different bot).
- Trading/MEV beyond minting.
- Multi-tenant SaaS (this is single-operator tooling).
