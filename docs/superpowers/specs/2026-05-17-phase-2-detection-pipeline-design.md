# Phase 2 — Detection Pipeline Design

**Date:** 2026-05-17  
**Phase:** 2 (Detection Pipeline)  
**Status:** Approved for planning  
**Approach:** Mock-first detection with real provider boundaries

## Overview

Phase 2 adds the cold-path detection pipeline: an operator pastes a URL and receives a read-only `DetectionReport` plus a proposed mint configuration. This phase does not arm targets, sign transactions, or depend on real OpenSea/Etherscan credentials. It builds stable interfaces now and provides mock/static resolvers so development can continue while Rust tooling, Docker, Redis, and external API keys remain unavailable.

## Goals

1. Implement URL classification in `crates/detection`:
   - OpenSea drop URL
   - OpenSea collection URL
   - Etherscan contract URL
   - direct contract address
   - custom site URL
   - unknown input
2. Add detection domain models:
   - `DetectionRequest`
   - `DetectionReport`
   - `UrlKind`
   - `CandidateContract`
   - `ResolvedAbi`
   - `FunctionDescriptor`
   - `FunctionCandidate`
   - `Confidence`
   - `TriggerSpec`
3. Add provider boundaries:
   - `AbiResolver` trait
   - `ContractResolver` trait
   - mock/static implementations for local development
4. Implement mint-function heuristic:
   - score function names like `mint`, `publicMint`, `claim`, `purchase`
   - add bonuses for payable functions and useful argument shapes
   - subtract score for admin/dev/test signals
5. Implement confidence scoring with warnings.
6. Add `POST /api/v1/detection/analyze` to `crates/api`.
7. Update frontend with a paste-URL form and read-only report panel.

## Non-goals

Phase 2 does not include:

- real Reservoir API integration
- real Etherscan v2 API integration
- Redis-backed cache
- target creation from detection report
- manual candidate editing UI
- headless browser custom-site rendering
- bytecode selector analysis
- wallet import, signing, transaction submission, or mint execution

These are later hardening or Phase 3+ work.

## Architecture

### Detection crate

`crates/detection` owns the detection pipeline and remains independent from Axum/frontend concerns.

Core service:

```rust
pub struct DetectionService<R, A> {
    contract_resolver: R,
    abi_resolver: A,
}
```

Traits:

```rust
#[async_trait]
pub trait ContractResolver: Send + Sync {
    async fn resolve_contracts(&self, kind: &UrlKind) -> anyhow::Result<Vec<CandidateContract>>;
}

#[async_trait]
pub trait AbiResolver: Send + Sync {
    async fn resolve_abi(&self, address: &str, chain_id: u64) -> anyhow::Result<ResolvedAbi>;
}
```

Mock implementations return deterministic data for known URL patterns and direct contract addresses. Real clients can later implement the same traits without changing API handlers or frontend shape.

### API crate

`crates/api` extends `AppState` with `detection: DetectionService`. It exposes:

```text
POST /api/v1/detection/analyze
```

Request:

```json
{
  "url": "https://opensea.io/collection/example-drop",
  "chain_id": 1
}
```

Response:

```json
{
  "url": "https://opensea.io/collection/example-drop",
  "url_kind": { "kind": "OpenSeaCollection", "slug": "example-drop" },
  "contracts_found": [
    { "address": "0x0000000000000000000000000000000000000000", "score": 90, "verified": true, "source": "mock" }
  ],
  "selected_contract": "0x0000000000000000000000000000000000000000",
  "abi": { "source": "Mock", "functions": [] },
  "mint_function": { "name": "mint", "selector": "0x1249c58b", "score": 160, "payable": true },
  "price_wei": "0",
  "max_per_tx": 1,
  "trigger": { "kind": "Manual" },
  "confidence": "High",
  "warnings": [],
  "elapsed_ms": 1
}
```

### Frontend

`frontend/app/page.tsx` adds a detection form below the backend status panel. It posts to `NEXT_PUBLIC_API_URL/api/v1/detection/analyze` and renders:

- confidence badge
- URL kind
- selected contract
- mint function candidate
- warnings
- raw-ish proposed fields for operator review

No target creation button in Phase 2.

## Data Flow

1. User enters URL in frontend.
2. Frontend posts URL and chain ID to API.
3. API calls `DetectionService.analyze()`.
4. Detection service classifies URL.
5. Mock contract resolver returns candidate contracts.
6. Mock ABI resolver returns function descriptors.
7. Heuristic ranks mint functions.
8. Confidence scorer computes High/Medium/Low.
9. API returns `DetectionReport` JSON.
10. Frontend displays read-only report.

## Error Handling

- Empty URL returns `VALIDATION_FAILED`.
- Unknown URL kind returns a report with `Confidence::Low` and warnings, not a crash.
- Resolver failures return `DETECTION_FAILED` JSON.
- No `.unwrap()` in non-test Rust code.
- No hardcoded secrets or real API keys.
- Frontend shows user-friendly errors without leaking internals.

## Testing Strategy

Rust tests after toolchain is installed:

- classifier test for OpenSea, Etherscan, direct contract, custom site, unknown
- heuristic test for mint/admin/payable scoring
- confidence scoring tests
- detection service tests using mock resolvers
- API route test for `POST /api/v1/detection/analyze`

Frontend checks:

- `pnpm typecheck`
- `pnpm build`

## Success Criteria

Phase 2 is complete when:

1. `DetectionService` returns deterministic reports for representative URL kinds.
2. `POST /api/v1/detection/analyze` returns valid JSON.
3. Frontend can submit a URL and display report or error state.
4. Unit/API tests exist for detection logic.
5. Frontend typecheck and build pass.
6. Rust verification is ready to run when toolchain exists.
7. No secrets, no private keys, no transaction-signing behavior.

## Later Work

- Real Reservoir client
- Real Etherscan v2 ABI client
- Redis cache namespace `detection:*`
- Headless browser fallback for custom sites
- Bytecode selector heuristic
- Target creation from High confidence reports
