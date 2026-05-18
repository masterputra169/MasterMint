# Economical ABI Providers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add cheap ABI lookup fallback: Sourcify first, optional Etherscan second, configurable Blockscout third.

**Architecture:** Keep existing `AbiResolver` trait. Add provider-specific resolvers plus a fallback resolver that tries Sourcify, then Etherscan if key exists, then Blockscout if URL exists. Keep tests fully offline with `httpmock`.

**Tech Stack:** Rust 2021, reqwest, serde_json, httpmock, existing detection service.

---

## File Structure

- Modify: `crates/detection/src/lib.rs` — add Sourcify resolver, Blockscout resolver, fallback resolver, tests.
- Modify: `crates/bot-node/src/main.rs` — wire fallback resolver with env config.
- Modify: `.env.example` — add Sourcify and Blockscout env vars.

---

### Task 1: Sourcify resolver

**Files:**
- Modify: `crates/detection/src/lib.rs`

- [ ] **Step 1: Write failing test**

Add `sourcify_abi_resolver_fetches_metadata_abi` using `httpmock`. Response body:

```json
{
  "output": {
    "abi": [
      {"type":"function","name":"mint","stateMutability":"payable","inputs":[{"type":"uint256"}]}
    ]
  }
}
```

Assert `ResolvedAbi.source == "SourcifyVerified"` and selector `0xa0712d68`.

- [ ] **Step 2: Verify RED**

Run:

```powershell
rtk cargo test -p detection sourcify_abi_resolver -- --nocapture
```

Expected: FAIL because `SourcifyAbiResolver` missing.

- [ ] **Step 3: Implement resolver**

Add:

```rust
pub struct SourcifyAbiResolver { base_url: url::Url, client: reqwest::Client }
```

Fetch path `/server/v2/contract/{chain_id}/{address}` from base URL, decode `output.abi`, parse with existing ABI entry parser, return `SourcifyVerified`.

- [ ] **Step 4: Verify GREEN**

Run same command. Expected: PASS.

---

### Task 2: Blockscout resolver

**Files:**
- Modify: `crates/detection/src/lib.rs`

- [ ] **Step 1: Write failing test**

Add `blockscout_abi_resolver_fetches_getabi_result` using `httpmock`. Request query: `module=contract&action=getabi&address=...`. Response body:

```json
{
  "status":"1",
  "message":"OK",
  "result":"[{\"type\":\"function\",\"name\":\"mint\",\"stateMutability\":\"payable\",\"inputs\":[{\"type\":\"uint256\"}]}]"
}
```

Assert `ResolvedAbi.source == "BlockscoutVerified"`.

- [ ] **Step 2: Verify RED**

Run:

```powershell
rtk cargo test -p detection blockscout_abi_resolver -- --nocapture
```

Expected: FAIL because `BlockscoutAbiResolver` missing.

- [ ] **Step 3: Implement resolver**

Add:

```rust
pub struct BlockscoutAbiResolver { base_url: url::Url, client: reqwest::Client }
```

Call configured API URL with Etherscan-compatible query, parse result, return `BlockscoutVerified`.

- [ ] **Step 4: Verify GREEN**

Run same command. Expected: PASS.

---

### Task 3: Fallback resolver

**Files:**
- Modify: `crates/detection/src/lib.rs`

- [ ] **Step 1: Write failing test**

Add `economical_abi_resolver_uses_sourcify_before_etherscan` with two mock servers. Sourcify returns valid ABI, Etherscan mock exists but should have zero hits. Assert source `SourcifyVerified`.

Add `economical_abi_resolver_falls_back_to_etherscan` where Sourcify returns 404 and Etherscan returns valid ABI. Assert source `EtherscanVerified`.

Add `economical_abi_resolver_falls_back_to_blockscout` where Sourcify returns 404, no Etherscan resolver configured, Blockscout returns valid ABI. Assert source `BlockscoutVerified`.

- [ ] **Step 2: Verify RED**

Run:

```powershell
rtk cargo test -p detection economical_abi_resolver -- --nocapture
```

Expected: FAIL because `EconomicalAbiResolver` missing.

- [ ] **Step 3: Implement resolver**

Add:

```rust
pub struct EconomicalAbiResolver {
    sourcify: SourcifyAbiResolver,
    etherscan: Option<EtherscanAbiResolver>,
    blockscout: Option<BlockscoutAbiResolver>,
}
```

Try providers in order, return first success, otherwise return last error or `no ABI providers configured`.

- [ ] **Step 4: Verify GREEN**

Run same command. Expected: PASS.

---

### Task 4: Wire bot-node config

**Files:**
- Modify: `crates/bot-node/src/main.rs`
- Modify: `.env.example`

- [ ] **Step 1: Add env vars**

Add:

```env
SOURCIFY_API_BASE_URL=https://sourcify.dev
BLOCKSCOUT_API_BASE_URL=
```

- [ ] **Step 2: Wire config**

Read `SOURCIFY_API_BASE_URL`, optional `BLOCKSCOUT_API_BASE_URL`, optional `ETHERSCAN_API_KEY`.

- [ ] **Step 3: Use fallback resolver**

When direct real mode is enabled, construct:

```rust
EconomicalAbiResolver::new(sourcify_base, etherscan_optional, blockscout_optional)
```

Use it with `DirectContractResolver`.

- [ ] **Step 4: Verify compile**

Run:

```powershell
rtk cargo check -p bot-node
```

Expected: PASS.

---

### Task 5: Full verification

- [ ] Run:

```powershell
rtk cargo fmt --all
rtk cargo clippy --workspace --all-targets -- -D warnings
rtk cargo test --workspace
rtk pnpm --dir "A:\MasterMint\frontend" typecheck
```

Expected: all pass.

---

## Self-Review

**Spec coverage:** Sourcify-first, optional Etherscan, configurable Blockscout, no paid dependency required.

**Placeholder scan:** No implementation placeholders. Empty `BLOCKSCOUT_API_BASE_URL=` is deliberate optional config.

**Type consistency:** Uses existing `AbiResolver`, `ResolvedAbi`, `FunctionDescriptor`, `DetectionService`, and `DirectContractResolver`.
