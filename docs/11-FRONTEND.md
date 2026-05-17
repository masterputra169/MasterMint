# 11 — Frontend

Next.js 15 (App Router) + Tailwind v4 + shadcn/ui. Localhost-only operator dashboard.

## Goals

- Real-time visibility: blocks, gas, target lifecycle, mempool competition.
- Fast paste-to-arm flow: paste URL → review detection report → adjust → arm.
- Wallet management UI.
- Clear, calm under pressure (no flashing red numbers during gas wars).

## Stack

- **Next.js 15** — App Router only.
- **React 19** — concurrent rendering, transitions for live updates.
- **Tailwind v4** — modern config, CSS variables.
- **shadcn/ui** — accessible primitives, copy-paste components.
- **TanStack Query** — REST fetching with cache invalidation.
- **Zustand** — small global stores (WS connection, settings).
- **`viem`** — utilities only (formatEther, parseAbi). Don't use it for transactions; the bot does that.
- **`sonner`** — toast notifications.
- **`lucide-react`** — icons.
- **`@radix-ui/react-*`** — dialog, tabs, etc.

## App Routes

```
/                         → Dashboard (overview)
/targets                  → Target list
/targets/new              → Add target (paste URL flow)
/targets/[id]             → Target detail (live tx tracker)
/wallets                  → Wallet list + add
/wallets/[id]             → Wallet detail (tx history)
/gas                      → Gas oracle live view
/mempool                  → Live mempool feed (filter by contract)
/settings                 → RPC endpoints, auth, system info
```

## Layout

```tsx
// app/layout.tsx
export default function RootLayout({ children }) {
  return (
    <html lang="en" className="dark">
      <body className="bg-zinc-950 text-zinc-100">
        <Providers>
          <div className="flex h-screen">
            <Sidebar />
            <div className="flex-1 flex flex-col overflow-hidden">
              <Topbar />
              <main className="flex-1 overflow-auto p-6">{children}</main>
            </div>
          </div>
          <Toaster />
        </Providers>
      </body>
    </html>
  );
}
```

Sidebar: nav links + WS connection indicator + active targets count.
Topbar: current block, gas (gwei), wallet count, alerts.

## Dashboard (`/`)

Single screen, no scrolling on 1080p. Five panels in a 12-col grid:

```
┌────────────────────────────────────────────────────────────────┐
│ [Block #21000000  Base 12.3 gwei  Gas Auto: 50 prio / 200 max] │  ← stat strip (col-span 12)
├──────────────────────────────────┬──────────────────────────────┤
│ Active Targets (3)               │ Live Block Feed              │
│ ┌─────────────────────────────┐  │ ┌─────────────────────────┐  │
│ │ TargetCard ARMED           │  │ │ #21000000 — 0.95 used   │  │
│ │ TargetCard SUBMITTING      │  │ │ #20999999 — 0.62 used   │  │
│ │ TargetCard CONFIRMED  ✔    │  │ │ ...                     │  │
│ └─────────────────────────────┘  │ └─────────────────────────┘  │
├──────────────────────────────────┼──────────────────────────────┤
│ Wallets (4)                      │ Mempool Pressure             │
│ minter-1 ETH 1.5 — 0 inflight    │ [chart: prio fee p95 over t] │
│ minter-2 ETH 0.8 — 1 inflight    │                              │
│ ...                              │                              │
└──────────────────────────────────┴──────────────────────────────┘
```

## Add Target Flow (`/targets/new`)

Single form, instant detection, live preview.

### Step 1: Paste URL

```tsx
<Input
  placeholder="https://opensea.io/collection/... or custom mint URL or 0x..."
  onChange={debouncedAnalyze}
/>
```

While typing (debounced 500ms): `POST /api/v1/detection/analyze`. Show loading skeleton.

### Step 2: Review Detection Report

```
┌─ Detection Report ────────────────────────────────────────┐
│  URL Type:        OpenSea Drop          [HIGH confidence] │
│  Contract:        0x1a2b3c... ✔ Verified  [view ↗]        │
│  Mint Function:   mintPublic(uint256) [score 180]         │
│  Price:           0.05 ETH                                │
│  Max per tx:      5                                       │
│  Trigger:         Timestamp (in 2h 15m)                   │
│  Warnings:        — none —                                │
│                                                           │
│  [Edit fields ▾]                          [Continue →]    │
└───────────────────────────────────────────────────────────┘
```

If confidence < High:
- Show editable fields inline.
- Disable [Continue] until user explicitly confirms each warning.

### Step 3: Configure Execution

```
┌─ Execution ──────────────────────────────────────────────────┐
│ Wallets: [✔ minter-1] [✔ minter-2] [  minter-3]              │
│ Quantity per tx: [1 ▾]                                       │
│ Max per wallet:  [1 ▾]                                       │
│                                                              │
│ Gas Mode:    ( ) Conservative  (•) Auto  ( ) Aggressive  ( ) Custom
│ Priority Cap: [ 100 ] gwei                                    │
│ Max Fee Cap:  [ 300 ] gwei                                    │
│ Gas Limit:    [ 250000 ]                                      │
│                                                              │
│ Channels:                                                    │
│   ☑ Erigon Local      ☑ Alchemy public                       │
│   ☑ Flashbots bundle  ☑ bloXroute stealth                    │
│                                                              │
│ Estimated cost per attempt: ~$25 USD (at current gas)        │
│ Total committed if all fire: ~$50 USD across 2 wallets       │
│                                                              │
│              [Save as Draft]    [ARM TARGET]                 │
└──────────────────────────────────────────────────────────────┘
```

`ARM TARGET` shows a final confirm modal listing **everything** about to commit funds.

### Step 4: Live View (`/targets/[id]`)

After arming:

```
┌─ TargetCard ─────────────────────────────────────────────────┐
│ OS Drop X        ARMED   Trigger fires in 02:15:00           │
│ Contract: 0x...    Wallets: 2    Pre-signed: 2 txs           │
│ Gas (live):  prio 87 / max 220 gwei                          │
├──────────────────────────────────────────────────────────────┤
│ Inflight Channel Status:                                     │
│  ─ Public (alchemy)  ─                                       │
│  ─ Public (erigon)   ─                                       │
│  ─ Flashbots         ─                                       │
│  ─ bloXroute         ─                                       │
├──────────────────────────────────────────────────────────────┤
│ Live competitor view (last 10s):                             │
│  Pending txs to contract: 12  | Top prio fee: 95 gwei        │
└──────────────────────────────────────────────────────────────┘
```

After trigger fires, channel status fills with results in real time:
- ⏳ pending → ✅ broadcast accepted → 🟢 confirmed in block N → grey if loser

## Real-Time Updates

WS is the source of truth for live state. Architecture:

```ts
// lib/ws-client.ts
export class WsClient {
  private socket: WebSocket;
  private listeners = new Map<string, Set<Listener>>();

  connect() {
    this.socket = new WebSocket(`${WS_URL}?token=${TOKEN}`);
    this.socket.onmessage = (e) => {
      const env = JSON.parse(e.data);
      this.listeners.get(env.type)?.forEach(l => l(env.data));
      this.listeners.get('*')?.forEach(l => l(env));
    };
    this.socket.onclose = () => setTimeout(() => this.connect(), this.backoff());
  }

  on(type: string, fn: Listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, new Set());
    this.listeners.get(type)!.add(fn);
    return () => this.listeners.get(type)!.delete(fn);
  }
}

export const ws = new WsClient();
```

```ts
// stores/live-store.ts
import { create } from 'zustand';

export const useLive = create<LiveState>((set) => ({
  block: null,
  gas: null,
  targets: {},
  wallets: {},

  init() {
    ws.on('block.new', b => set({ block: b }));
    ws.on('gas.update', g => set({ gas: g }));
    ws.on('target.confirmed', t => {
      set(s => ({ targets: { ...s.targets, [t.id]: { ...s.targets[t.id], status: 'CONFIRMED' } } }));
    });
    // ...
  }
}));
```

## TanStack Query Setup

REST data fetched via `useQuery`. Keep WS-pushed state out of query cache (or invalidate on relevant WS events):

```ts
const { data: targets } = useQuery({
  queryKey: ['targets'],
  queryFn: () => api.get('/targets'),
});

useEffect(() => {
  return ws.on('target.armed', () => qc.invalidateQueries({ queryKey: ['targets'] }));
}, []);
```

## Components (shadcn/ui-based)

- `<TargetCard target={target} live={liveData} />` — single target row, animated state transitions.
- `<DetectionReport report={...} onEdit={...} />` — collapsible field-by-field review.
- `<GasPanel current mode />` — live gas viz with sparkline.
- `<WalletRow wallet balance inflight />` — single row.
- `<LiveFeed source="block" | "mempool" max={50} />` — virtualized list.
- `<ChannelStatus channel result />` — inflight pill (gray | yellow | green | red).
- `<EthAmount wei />` — formats wei to ETH/gwei nicely.

## Forms

Use `react-hook-form` + zod for validation. URL paste is debounced; everything else is on-submit.

```ts
const schema = z.object({
  url: z.string().url(),
  label: z.string().min(1).max(64),
  walletIds: z.array(z.string().uuid()).min(1),
  gasMode: z.enum(['Conservative', 'Auto', 'Aggressive', 'Custom']),
  // ...
});
```

## Error Handling

- All fetch failures → toast (`sonner`).
- Connection lost banner at top of screen.
- WS reconnect attempts shown discreetly in topbar.

## Number Formatting

- Prices in ETH (4 decimals) with USD subscript using a cached coingecko price.
- Gas in gwei (1 decimal).
- Time in operator local timezone with relative time hints ("in 2h 15m").

## Visual Language

- Dark theme by default.
- Status colors:
  - DRAFT: zinc-400
  - ARMED: amber-400
  - TRIGGERED: orange-400
  - SUBMITTING: blue-400
  - CONFIRMED: emerald-400
  - FAILED: rose-400
- Avoid red flashing. Use subtle pulses for state changes; let numbers breathe.
- Monospace font for hashes, addresses, gas values.

## Performance

- 50 blocks in feed → virtualize.
- Mempool feed → cap at 100 visible, drop oldest.
- Don't re-render the whole tree on every WS event; subscribe per component.
- Use `React.memo` and `useMemo` for derived stats.

## Build & Run

```bash
cd frontend
pnpm install
pnpm dev    # localhost:3000
```

For prod:
```bash
pnpm build
pnpm start  # or pm2/systemd
```

## Mobile

Out of scope for v1. Dashboard assumes desktop ≥1280px.

## Accessibility

- All interactive elements keyboard-navigable.
- Status changes announced via `aria-live="polite"`.
- shadcn/ui primitives are a11y-ready by default.

## Don't Forget

- Rotating the auth token requires updating both `.env` files and restarting both services.
- Confirm modal before any irreversible action (arm, disarm during inflight, delete wallet).
- Display `trace_id` from API errors for debugging.
- Show "wrong network / chain id mismatch" banner if frontend's expectation diverges from backend's chain ID.
