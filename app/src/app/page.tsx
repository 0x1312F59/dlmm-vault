"use client";

import { useConnection, useWallet } from "@solana/wallet-adapter-react";
import { WalletMultiButton } from "@solana/wallet-adapter-react-ui";
import { useCallback, useEffect, useState } from "react";
import { BinLadder } from "@/components/BinLadder";
import { Trade } from "@/components/Trade";
import { LOCALNET, POOL, SYMBOL_X, SYMBOL_Y } from "@/lib/config";
import { binPrice } from "@/lib/dlmm";
import { ago, fmt, fmtPrice, short, toNumber } from "@/lib/format";
import { quoteWithdraw } from "@/lib/shares";
import { loadEvents, loadVault, VAULT, type VaultEvent, type VaultView } from "@/lib/vault";

export default function Page() {
  const { connection } = useConnection();
  const { publicKey } = useWallet();
  const [view, setView] = useState<VaultView | null>(null);
  const [events, setEvents] = useState<VaultEvent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setView(await loadVault(connection, publicKey));
      setEvents(await loadEvents(connection));
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [connection, publicKey]);

  useEffect(() => {
    refresh();
    const t = setInterval(refresh, 4000);
    return () => clearInterval(t);
  }, [refresh]);

  const done = (msg: string) => {
    setToast(msg);
    setTimeout(() => setToast(null), 4000);
    refresh();
  };

  return (
    <main>
      <header className="top">
        <div className="brand">
          <span className="mark">dlmm-vault</span>
          <span className="pool">
            {SYMBOL_X}/{SYMBOL_Y} pool <code title={POOL.toBase58()}>{short(POOL.toBase58())}</code> on Meteora DLMM
          </span>
        </div>
        <div className="actions">
          {LOCALNET && publicKey && <Faucet owner={publicKey.toBase58()} onDone={done} />}
          <WalletMultiButton />
        </div>
      </header>

      {error && <p className="banner error">Could not read the vault: {error}</p>}
      {!view && !error && <p className="banner">Reading the pool…</p>}
      {view && <Body view={view} events={events} onDone={done} />}
      {toast && (
        <p className="toast" role="status">
          {toast}
        </p>
      )}
    </main>
  );
}

function Body({ view, events, onDone }: { view: VaultView; events: VaultEvent[]; onDone: (m: string) => void }) {
  const { pair, vault, decimalsX, decimalsY } = view;
  const price = (id: number) => binPrice(id, pair.binStep, decimalsX, decimalsY);
  const p = price(pair.activeId);
  const totalX = view.idleX + view.positionX;
  const totalY = view.idleY + view.positionY;
  const value = toNumber(totalX, decimalsX) * p + toNumber(totalY, decimalsY);
  const hasPos = !!view.position;
  const lower = vault?.lowerBinId ?? 0;
  const upper = lower + (vault?.width ?? 1) - 1;
  const inRange = hasPos && pair.activeId >= lower && pair.activeId <= upper;
  const now = Math.floor(Date.now() / 1000);
  const readyAt = vault ? Number(vault.lastRebalanceAt + vault.rebalanceCooldown) : 0;
  const mine = view.user ? quoteWithdraw(view.user.shares, totalX, totalY, view.supply) : null;

  let status: string;
  if (!view.exists) status = "No vault has been created for this pool yet.";
  else if (!hasPos) status = "The vault holds no position yet. The keeper opens one around the price after the first deposit.";
  else if (inRange)
    status = `In range. The vault earns fees on every swap between ${fmtPrice(price(lower))} and ${fmtPrice(price(upper))} ${SYMBOL_Y}.`;
  else
    status = `Out of range: the price left ${fmtPrice(price(lower))}–${fmtPrice(price(upper))} ${SYMBOL_Y}. ${
      readyAt > now ? `The keeper can move the position in ${Math.ceil((readyAt - now) / 60)} min.` : "The keeper can move the position now."
    }`;

  return (
    <>
      <section className="hero">
        <div className="price">
          <span className="big">{fmtPrice(p)}</span>
          <span className="unit">
            {SYMBOL_Y} per {SYMBOL_X} in the active bin, {pair.activeId}
          </span>
        </div>
        <p className={`status ${inRange ? "ok" : hasPos ? "warn" : ""}`}>{status}</p>
      </section>

      <BinLadder view={view} />

      <div className="columns">
        <div>
          <h2>Your shares</h2>
          {view.user ? (
            <p className="yours">
              {fmt(view.user.shares, 9)} shares, redeemable for {fmt(mine!.x, decimalsX)} {SYMBOL_X} and {fmt(mine!.y, decimalsY)} {SYMBOL_Y}.
            </p>
          ) : (
            <p className="yours">Connect a wallet to see your shares.</p>
          )}
          {view.exists && <Trade view={view} onDone={onDone} />}
        </div>

        <div>
          <h2>The vault</h2>
          <dl className="figures">
            <dt>Holds</dt>
            <dd>
              {fmt(totalX, decimalsX)} {SYMBOL_X} and {fmt(totalY, decimalsY)} {SYMBOL_Y}
              <small>worth {value.toLocaleString("en-US", { maximumFractionDigits: 2 })} {SYMBOL_Y} at the active price</small>
            </dd>
            <dt>In the position</dt>
            <dd>
              {fmt(view.positionX, decimalsX)} {SYMBOL_X} and {fmt(view.positionY, decimalsY)} {SYMBOL_Y}
              <small>{hasPos ? `${vault!.width} bins from ${lower} to ${upper}` : "no position"}</small>
            </dd>
            <dt>Waiting to be added</dt>
            <dd>
              {fmt(view.idleX, decimalsX)} {SYMBOL_X} and {fmt(view.idleY, decimalsY)} {SYMBOL_Y}
              <small>deposits and claimed fees, added by the keeper</small>
            </dd>
            <dt>Shares</dt>
            <dd>
              {fmt(view.supply, 9)}
              <small>
                {view.supply > 0n ? (() => {
                  const one = quoteWithdraw(1_000_000_000n, totalX, totalY, view.supply);
                  return `one share redeems ${fmt(one.x, decimalsX, 6)} ${SYMBOL_X} and ${fmt(one.y, decimalsY, 6)} ${SYMBOL_Y}`;
                })() : "no shares yet"}
              </small>
            </dd>
            <dt>Keeper</dt>
            <dd>
              <code>{vault ? short(vault.keeper.toBase58()) : "–"}</code>
              <small>{vault ? `moves the position at most every ${Number(vault.rebalanceCooldown) / 60} min, never wider than ${vault.maxWidth} bins` : ""}</small>
            </dd>
          </dl>

          <h2>Activity</h2>
          {events.length === 0 ? (
            <p className="muted">Nothing has happened in this vault yet.</p>
          ) : (
            <ol className="activity">
              {events.map((e) => (
                <li key={e.signature + e.kind}>
                  <span className={`what ${e.kind}`}>{e.kind === "deposited" ? "Deposit" : e.kind === "withdrawn" ? "Withdrawal" : "Rebalance"}</span>
                  <span className="detail">
                    {e.kind === "rebalanced"
                      ? `to ${e.width} bins around ${fmtPrice(price(e.active))} ${SYMBOL_Y}`
                      : `${fmt(e.x, decimalsX)} ${SYMBOL_X} and ${fmt(e.y, decimalsY)} ${SYMBOL_Y} by ${short(e.user)}`}
                  </span>
                  <time>{ago(e.time)}</time>
                </li>
              ))}
            </ol>
          )}
        </div>
      </div>
      <footer>
        Vault <code>{VAULT.toBase58()}</code>. Amounts are computed from the pool&apos;s bins the same way the program computes them.
      </footer>
    </>
  );
}

function Faucet({ owner, onDone }: { owner: string; onDone: (m: string) => void }) {
  const [busy, setBusy] = useState(false);
  return (
    <button
      className="ghost"
      disabled={busy}
      onClick={async () => {
        setBusy(true);
        const r = await fetch("/api/faucet", { method: "POST", body: JSON.stringify({ owner }) });
        setBusy(false);
        onDone(r.ok ? "Sent 20 SOL and 2,000 test USDC" : "The faucet is not configured: see scripts/localnet.sh");
      }}
    >
      {busy ? "Sending…" : "Get test tokens"}
    </button>
  );
}
