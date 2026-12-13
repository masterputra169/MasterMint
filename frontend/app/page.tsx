"use client";

import { FormEvent, useEffect, useState } from "react";

const setupItems = [
  "Rust workspace skeleton",
  "Mock RPC provider",
  "REST API health routes",
  "Frontend backend polling",
  "Mock detection pipeline",
];

const chains = [
  { id: 1, label: "Ethereum" },
  { id: 11155111, label: "Sepolia" },
  { id: 8453, label: "Base" },
];

const apiUrl = process.env.NEXT_PUBLIC_API_URL || "http://localhost:8080";

type SystemInfo = {
  current_block: number;
  uptime_seconds: number;
  chain_id: number;
  mode: string;
};

type GasPrice = {
  mode: string;
  base_fee: string;
  predicted_base_fee: string;
  max_fee_per_gas: string;
  max_priority_fee_per_gas: string;
};

type LiveEvent = {
  type: string;
  payload: Record<string, unknown>;
  at: string;
};

type DetectionReport = {
  url: string;
  url_kind: Record<string, string>;
  contracts_found: Array<{
    address: string;
    score: number;
    verified: boolean;
    source: string;
  }>;
  selected_contract: string | null;
  abi: {
    source: string;
    functions: Array<{
      name: string;
      selector: string;
      inputs: string[];
      payable: boolean;
      visibility: string;
    }>;
    is_proxy: boolean;
    implementation: string | null;
  } | null;
  mint_function: {
    name: string;
    selector: string;
    score: number;
    payable: boolean;
  } | null;
  mint_target: {
    platform: string;
    contract: string;
    function_name: string;
    selector: string;
    payable: boolean;
    value_wei: string | null;
    arguments: Array<{
      name: string;
      kind: string;
      source: string;
      value: string | null;
    }>;
    confidence: number;
  } | null;
  sale_state: {
    active: boolean | null;
    start_time: number | null;
    end_time: number | null;
    max_per_wallet: number | null;
    max_per_tx: number | null;
  } | null;
  price_wei: string | null;
  max_per_tx: number | null;
  confidence: "Low" | "Medium" | "High";
  warnings: string[];
  elapsed_ms: number;
};

export default function Home() {
  const [systemInfo, setSystemInfo] = useState<SystemInfo | null>(null);
  const [offline, setOffline] = useState(false);
  const [detectionUrl, setDetectionUrl] = useState("https://opensea.io/collection/example-drop");
  const [detectionReport, setDetectionReport] = useState<DetectionReport | null>(null);
  const [detectionError, setDetectionError] = useState<string | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [selectedChain, setSelectedChain] = useState<number | null>(null);
  const [gasPrice, setGasPrice] = useState<GasPrice | null>(null);
  const [gasMode, setGasMode] = useState("auto");
  const [lastEvent, setLastEvent] = useState<LiveEvent | null>(null);

  const effectiveChain = selectedChain ?? systemInfo?.chain_id ?? 11155111;

  useEffect(() => {
    const fetchGas = async () => {
      try {
        const response = await fetch(`${apiUrl}/api/v1/gas/preview?mode=${gasMode}`);
        if (!response.ok) {
          return;
        }
        const data = (await response.json()) as GasPrice;
        setGasPrice(data);
      } catch {
        return;
      }
    };

    fetchGas();
    const interval = setInterval(fetchGas, 12000);
    return () => clearInterval(interval);
  }, [gasMode]);

  useEffect(() => {
    const source = new EventSource(`${apiUrl}/api/v1/events`);
    source.onmessage = (event) => {
      try {
        const parsed = JSON.parse(event.data) as LiveEvent;
        setLastEvent(parsed);
        if (parsed.type === "gas") {
          setGasPrice((current) =>
            current ? { ...current, ...(parsed.payload as Partial<GasPrice>) } : current,
          );
        }
      } catch {
        return;
      }
    };
    return () => source.close();
  }, []);

  useEffect(() => {
    const fetchSystemInfo = async () => {
      try {
        const response = await fetch(`${apiUrl}/api/v1/system/info`);
        if (!response.ok) {
          setOffline(true);
          return;
        }

        const data = (await response.json()) as SystemInfo;
        setSystemInfo(data);
        setOffline(false);
      } catch {
        setOffline(true);
      }
    };

    fetchSystemInfo();
    const interval = setInterval(fetchSystemInfo, 5000);
    return () => clearInterval(interval);
  }, []);

  const runAnalyze = async (url: string, chainId: number) => {
    setDetecting(true);
    setDetectionError(null);

    try {
      const response = await fetch(`${apiUrl}/api/v1/detection/analyze`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ url, chain_id: chainId }),
      });

      if (!response.ok) {
        setDetectionError("Detection request failed. Check URL and backend status.");
        return;
      }

      const report = (await response.json()) as DetectionReport;
      setDetectionReport(report);
    } catch {
      setDetectionError("Backend unavailable. Start bot-node, then retry detection.");
    } finally {
      setDetecting(false);
    }
  };

  const analyzeDetection = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const trimmed = detectionUrl.trim();
    if (!trimmed) {
      setDetectionError("Enter a URL or contract address.");
      return;
    }
    setDetectionReport(null);
    await runAnalyze(trimmed, effectiveChain);
  };

  const analyzeCandidate = async (address: string) => {
    setDetectionUrl(address);
    await runAnalyze(address, effectiveChain);
  };

  return (
    <main className="min-h-screen px-6 py-10 sm:px-10 lg:px-16">
      <section className="mx-auto flex max-w-5xl flex-col gap-8">
        <div className="rounded-3xl border border-white/10 bg-white/5 p-8 shadow-2xl shadow-black/30 backdrop-blur">
          <p className="text-sm uppercase tracking-[0.35em] text-[var(--accent)]">MasterMint</p>
          <h1 className="mt-4 max-w-3xl text-5xl font-semibold tracking-tight sm:text-7xl">
            Phase 2 detection pipeline online.
          </h1>
          <p className="mt-6 max-w-2xl text-lg leading-8 text-[var(--muted)]">
            Paste a mint or drop URL to get a read-only detection report before target creation exists.
          </p>
        </div>

        <div className="rounded-3xl border border-white/10 bg-[var(--surface)] p-6">
          <p className="text-sm uppercase tracking-[0.25em] text-[var(--muted)]">Backend status</p>
          {offline ? (
            <div className="mt-4">
              <p className="text-3xl font-semibold text-red-300">Backend offline</p>
              <p className="mt-2 text-sm text-[var(--muted)]">
                Start bot-node in mock mode to stream current block data.
              </p>
            </div>
          ) : systemInfo ? (
            <div className="mt-5 grid gap-4 sm:grid-cols-4">
              <Metric label="Current block" value={systemInfo.current_block.toLocaleString()} />
              <Metric label="Chain ID" value={systemInfo.chain_id.toString()} />
              <Metric label="Mode" value={systemInfo.mode} />
              <Metric label="Uptime" value={`${systemInfo.uptime_seconds}s`} />
            </div>
          ) : (
            <p className="mt-4 text-2xl font-semibold text-[var(--muted)]">Connecting...</p>
          )}
        </div>

        <div className="rounded-3xl border border-white/10 bg-[var(--surface)] p-6">
          <div className="flex flex-col gap-2 sm:flex-row sm:items-end sm:justify-between">
            <div>
              <p className="text-sm uppercase tracking-[0.25em] text-[var(--muted)]">Gas oracle</p>
              <h2 className="mt-3 text-3xl font-semibold">Live fee preview</h2>
            </div>
            <select
              value={gasMode}
              onChange={(event) => setGasMode(event.target.value)}
              aria-label="Gas mode"
              className="rounded-2xl border border-white/10 bg-white/10 px-4 py-3 text-sm outline-none transition focus:border-[var(--accent)]"
            >
              <option value="conservative" className="bg-black">
                Conservative
              </option>
              <option value="auto" className="bg-black">
                Auto
              </option>
              <option value="aggressive" className="bg-black">
                Aggressive
              </option>
            </select>
          </div>
          {gasPrice ? (
            <div className="mt-5 grid gap-4 sm:grid-cols-4">
              <Metric label="Base fee" value={formatGwei(gasPrice.base_fee)} />
              <Metric label="Predicted next" value={formatGwei(gasPrice.predicted_base_fee)} />
              <Metric label="Max fee" value={formatGwei(gasPrice.max_fee_per_gas)} />
              <Metric label="Priority" value={formatGwei(gasPrice.max_priority_fee_per_gas)} />
            </div>
          ) : (
            <p className="mt-4 text-2xl font-semibold text-[var(--muted)]">
              Waiting for gas oracle...
            </p>
          )}
          {lastEvent ? (
            <p className="mt-4 text-xs uppercase tracking-[0.2em] text-[var(--muted)]">
              Last event · {lastEvent.type} · {new Date(lastEvent.at).toLocaleTimeString()}
            </p>
          ) : null}
        </div>

        <div className="rounded-3xl border border-white/10 bg-black/25 p-6 shadow-2xl shadow-black/20">
          <div className="flex flex-col gap-2 sm:flex-row sm:items-end sm:justify-between">
            <div>
              <p className="text-sm uppercase tracking-[0.25em] text-[var(--muted)]">URL detection</p>
              <h2 className="mt-3 text-3xl font-semibold">Mint report preview</h2>
            </div>
            <p className="text-sm text-[var(--muted)]">Read-only real ABI resolver · no signing · no minting</p>
          </div>

          <form onSubmit={analyzeDetection} className="mt-6 flex flex-col gap-3 sm:flex-row">
            <input
              value={detectionUrl}
              onChange={(event) => setDetectionUrl(event.target.value)}
              placeholder="https://opensea.io/collection/example-drop"
              className="min-w-0 flex-1 rounded-2xl border border-white/10 bg-white/10 px-4 py-3 text-sm outline-none transition focus:border-[var(--accent)]"
            />
            <select
              value={effectiveChain}
              onChange={(event) => setSelectedChain(Number(event.target.value))}
              aria-label="Chain"
              className="rounded-2xl border border-white/10 bg-white/10 px-4 py-3 text-sm outline-none transition focus:border-[var(--accent)]"
            >
              {chains.map((chain) => (
                <option key={chain.id} value={chain.id} className="bg-black">
                  {chain.label}
                </option>
              ))}
            </select>
            <button
              type="submit"
              disabled={detecting}
              className="rounded-2xl bg-[var(--accent)] px-5 py-3 text-sm font-semibold text-black transition hover:brightness-110 disabled:cursor-not-allowed disabled:opacity-60"
            >
              {detecting ? "Analyzing..." : "Analyze URL"}
            </button>
          </form>

          {detectionError ? <p className="mt-4 text-sm text-red-300">{detectionError}</p> : null}

          {detectionReport ? (
            <div className="mt-6 grid gap-4 lg:grid-cols-[0.8fr_1.2fr]">
              <div className="rounded-2xl border border-white/10 bg-white/5 p-5">
                <p className="text-xs uppercase tracking-[0.2em] text-[var(--muted)]">Confidence</p>
                <p className={`mt-3 text-4xl font-semibold ${confidenceColor(detectionReport.confidence)}`}>
                  {detectionReport.confidence}
                </p>
                <p className="mt-3 break-all text-sm text-[var(--muted)]">{detectionReport.url}</p>
                <p className="mt-3 text-xs text-[var(--muted)]">Resolved in {detectionReport.elapsed_ms}ms</p>
              </div>

              <div className="grid gap-4 sm:grid-cols-2">
                <Metric label="URL kind" value={detectionReport.url_kind.kind ?? "Unknown"} />
                <Metric label="Contract" value={detectionReport.selected_contract ?? "None"} />
                <Metric
                  label="Mint function"
                  value={
                    detectionReport.mint_function
                      ? `${detectionReport.mint_function.name}${detectionReport.mint_function.payable ? " · payable" : ""}`
                      : "None"
                  }
                />
                <Metric
                  label="Selector"
                  value={detectionReport.mint_target?.selector ?? detectionReport.mint_function?.selector ?? "None"}
                />
                <Metric
                  label="Mint target"
                  value={detectionReport.mint_target?.contract ?? "None"}
                />
                <Metric
                  label="Price wei"
                  value={detectionReport.price_wei ?? "None"}
                />
                <Metric
                  label="ABI source"
                  value={detectionReport.abi?.source ?? "None"}
                />
                <Metric
                  label="ABI functions"
                  value={detectionReport.abi ? `${detectionReport.abi.functions.length}` : "None"}
                />
              </div>

              {detectionReport.contracts_found.length > 0 ? (
                <div className="rounded-2xl border border-white/10 bg-white/5 p-5 lg:col-span-2">
                  <p className="text-xs uppercase tracking-[0.2em] text-[var(--muted)]">Contract candidates</p>
                  <ul className="mt-3 space-y-2 text-sm">
                    {detectionReport.contracts_found.map((candidate) => {
                      const isSelected = candidate.address === detectionReport.selected_contract;
                      return (
                        <li
                          key={`${candidate.address}-${candidate.source}`}
                          className={`flex flex-col gap-2 rounded-xl border px-3 py-2 sm:flex-row sm:items-center sm:justify-between ${
                            isSelected ? "border-[var(--accent)]/60 bg-[var(--accent)]/10" : "border-white/10"
                          }`}
                        >
                          <span className="break-all font-mono text-[var(--muted)]">{candidate.address}</span>
                          <span className="flex items-center gap-3">
                            <span className="text-xs uppercase tracking-[0.2em] text-[var(--accent)]">
                              {candidate.source} · score {candidate.score} · {candidate.verified ? "verified" : "unverified"}
                            </span>
                            <button
                              type="button"
                              disabled={detecting}
                              onClick={() => analyzeCandidate(candidate.address)}
                              className="rounded-lg border border-white/15 px-2 py-1 text-xs text-[var(--muted)] transition hover:border-[var(--accent)] hover:text-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-50"
                            >
                              Inspect
                            </button>
                          </span>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ) : null}

              {detectionReport.warnings.length > 0 ? (
                <div className="rounded-2xl border border-yellow-400/20 bg-yellow-400/10 p-5 lg:col-span-2">
                  <p className="text-xs uppercase tracking-[0.2em] text-yellow-200">Warnings</p>
                  <ul className="mt-3 list-disc space-y-1 pl-5 text-sm text-yellow-100">
                    {detectionReport.warnings.map((warning) => (
                      <li key={warning}>{warning}</li>
                    ))}
                  </ul>
                </div>
              ) : null}
            </div>
          ) : null}
        </div>

        <div className="grid gap-4 sm:grid-cols-2">
          {setupItems.map((item) => (
            <div key={item} className="rounded-2xl border border-white/10 bg-[var(--surface)] p-5">
              <p className="text-sm text-[var(--muted)]">Ready</p>
              <p className="mt-2 text-xl font-medium">{item}</p>
            </div>
          ))}
        </div>
      </section>
    </main>
  );
}

function Metric({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-2xl border border-white/10 bg-black/20 p-4">
      <p className="text-xs uppercase tracking-[0.2em] text-[var(--muted)]">{label}</p>
      <p className="mt-2 break-words text-2xl font-semibold">{value}</p>
    </div>
  );
}

function confidenceColor(confidence: DetectionReport["confidence"]): string {
  if (confidence === "High") {
    return "text-emerald-300";
  }
  if (confidence === "Medium") {
    return "text-yellow-200";
  }
  return "text-red-300";
}

function formatGwei(wei: string): string {
  try {
    return `${(Number(BigInt(wei)) / 1e9).toFixed(2)} gwei`;
  } catch {
    return wei;
  }
}
