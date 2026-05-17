# Tutorial Phase 2 Detection Pipeline

Tutorial lengkap menjalankan Phase 2 MasterMint dari awal sampai test detection feature.

---

## Prasyarat

- Windows 10/11
- Node.js 18+ sudah terinstall
- pnpm sudah terinstall
- Terminal PowerShell

---

## Langkah 1: Install Rust Toolchain

### 1.1 Install Rustup

Buka PowerShell dan jalankan:

```powershell
winget install Rustlang.Rustup
```

Atau download manual dari: https://rustup.rs/

### 1.2 Verifikasi Instalasi

**PENTING:** Setelah install selesai, **tutup dan buka ulang terminal** supaya PATH kebaca.

Lalu cek:

```powershell
rustc --version
cargo --version
```

Harus muncul versi seperti:
```
rustc 1.78.0 (9b00956e5 2024-04-29)
cargo 1.78.0 (54d8815d0 2024-03-26)
```

---

## Langkah 2: Verifikasi Rust Code

### 2.1 Format Check

```powershell
cd A:\MasterMint
rtk cargo fmt --all --check
```

Expected: `Diff in ...` atau tidak ada output (artinya sudah formatted).

### 2.2 Clippy Lint

```powershell
rtk cargo clippy --workspace --all-targets -- -D warnings
```

Expected: `Finished` tanpa warning/error.

### 2.3 Run Tests

```powershell
rtk cargo test --workspace
```

Expected:
```
running 9 tests
test detection::tests::classifies_opensea_collection_url ... ok
test detection::tests::classifies_etherscan_contract_url ... ok
test detection::tests::classifies_direct_contract_address ... ok
test detection::tests::mint_payable_uint256_beats_owner_mint ... ok
test detection::tests::unknown_input_returns_low_confidence_with_warning ... ok
test detection::tests::opensea_collection_returns_high_confidence_with_selected_contract ... ok
test api::tests::health_returns_ok ... ok
test api::tests::system_info_returns_current_block ... ok
test api::tests::detection_analyze_returns_report ... ok

test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

---

## Langkah 3: Install Frontend Dependencies

```powershell
cd A:\MasterMint\frontend
pnpm install
```

### 3.1 Verifikasi Frontend

```powershell
rtk pnpm typecheck
```

Expected: `TypeScript compilation completed`

```powershell
rtk pnpm build
```

Expected: `✓ Compiled successfully`

---

## Langkah 4: Start Backend (Bot-Node)

Buka terminal PowerShell pertama:

```powershell
cd A:\MasterMint\crates\bot-node
cargo run
```

Expected output:
```
2026-05-17T10:52:44.871Z  INFO bot_node: MasterMint API server starting addr=127.0.0.1:8080
2026-05-17T10:52:56.871Z  INFO bot_node: current block block=21000000
2026-05-17T10:53:08.871Z  INFO bot_node: current block block=21000001
```

**Jangan tutup terminal ini.** Backend harus terus jalan.

---

## Langkah 5: Start Frontend

Buka terminal PowerShell **kedua** (backend tetap jalan di terminal pertama):

```powershell
cd A:\MasterMint\frontend
pnpm dev
```

Expected output:
```
▲ Next.js 15.5.18
- Local:        http://localhost:3000
- Network:      http://192.168.1.x:3000

✓ Ready in 1.2s
```

**Jangan tutup terminal ini.** Frontend harus terus jalan.

---

## Langkah 6: Test Detection Feature

### 6.1 Buka Browser

Buka browser dan akses:
```
http://localhost:3000
```

### 6.2 Cek Backend Status

Di halaman utama, bagian "Backend status" harus menunjukkan:
- Current block: 21,000,000 (atau lebih)
- Chain ID: 11155111
- Mode: mock
- Uptime: bertambah setiap refresh

Kalau muncul "Backend offline", berarti backend belum jalan atau error.

### 6.3 Test URL Detection

Scroll ke bagian "URL detection" → "Mint report preview".

**Test Case 1: OpenSea Collection**

Input URL:
```
https://opensea.io/collection/example-drop
```

Klik "Analyze URL".

Expected result:
- Confidence: **High**
- URL kind: OpenSeaCollection
- Contract: 0x0000000000000000000000000000000000000000
- Mint function: mint
- Selector: 0x1249c58b
- Resolved in: ~1-5ms
- Warnings: (kosong)

**Test Case 2: Etherscan Contract**

Input URL:
```
https://etherscan.io/address/0x0000000000000000000000000000000000000000
```

Klik "Analyze URL".

Expected result:
- Confidence: **High**
- URL kind: EtherscanContract
- Contract: 0x0000000000000000000000000000000000000000
- Mint function: mint
- Selector: 0x1249c58b

**Test Case 3: Direct Contract Address**

Input URL:
```
0x0000000000000000000000000000000000000000
```

Klik "Analyze URL".

Expected result:
- Confidence: **High**
- URL kind: DirectContract
- Contract: 0x0000000000000000000000000000000000000000

**Test Case 4: Unknown Input**

Input URL:
```
not a valid url
```

Klik "Analyze URL".

Expected result:
- Confidence: **Low**
- URL kind: Unknown
- Contract: None
- Mint function: None
- Warnings:
  - input could not be classified
  - no contract candidates found
  - no mint function candidate found

**Test Case 5: Empty URL**

Kosongkan input, klik "Analyze URL".

Expected result:
- Error message: "Detection request failed. Check URL and backend status."

---

## Langkah 7: Stop Services

### 7.1 Stop Frontend

Di terminal frontend (terminal kedua), tekan:
```
Ctrl + C
```

### 7.2 Stop Backend

Di terminal backend (terminal pertama), tekan:
```
Ctrl + C
```

---

## Troubleshooting

### Backend tidak start

**Error: `Binary 'cargo' not found on PATH`**

Solusi:
1. Pastikan Rust sudah terinstall: `rustc --version`
2. Tutup dan buka ulang terminal
3. Restart Claude Code session

**Error: `Address already in use (os error 10048)`**

Solusi:
1. Port 8080 sudah dipakai proses lain
2. Cari proses yang pakai port 8080:
   ```powershell
   netstat -ano | findstr :8080
   ```
3. Kill proses tersebut atau ubah port di `crates/bot-node/src/main.rs`

### Frontend tidak connect ke backend

**Error: "Backend offline"**

Solusi:
1. Pastikan backend jalan di terminal pertama
2. Cek log backend ada error atau tidak
3. Cek `http://localhost:8080/api/v1/health` di browser, harus return `{"status":"ok"}`

**Error: "Detection request failed"**

Solusi:
1. Buka DevTools browser (F12)
2. Lihat tab Network, cari request ke `/api/v1/detection/analyze`
3. Cek response error message
4. Pastikan backend tidak crash

### Tests gagal

**Error: `test result: FAILED. 0 passed; 9 failed`**

Solusi:
1. Baca error message di output test
2. Kemungkinan ada perubahan code yang break test
3. Run test spesifik untuk debug:
   ```powershell
   cargo test --package detection classifies_opensea_collection_url -- --nocapture
   ```

---

## Next Steps

Setelah Phase 2 jalan:

1. **Lanjut Phase 3**: Target creation, Redis caching, real provider integration
2. **Setup Docker**: Redis container untuk caching
3. **Real API Keys**: Alchemy/Infura RPC, Etherscan API, Reservoir API
4. **Production Deploy**: Docker Compose, environment variables, reverse proxy

Lihat `docs/14-ROADMAP.md` untuk detail Phase 3.

---

## Catatan Penting

- **Mock Mode**: Phase 2 pakai mock resolver, tidak hit real API.
- **No Signing**: Tidak ada wallet import, signing, atau transaction submission.
- **No Minting**: Detection hanya read-only report, tidak execute mint.
- **Security**: Tidak ada private key, mnemonic, atau API token di source code.

Phase 2 fokus di **detection pipeline architecture** dengan mock data, bukan production-ready minting.
