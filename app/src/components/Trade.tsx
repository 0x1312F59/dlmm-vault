"use client";

import { useConnection, useWallet } from "@solana/wallet-adapter-react";
import { useMemo, useState } from "react";
import { SYMBOL_X, SYMBOL_Y } from "@/lib/config";
import { fmt, parseAmount } from "@/lib/format";
import { matchingX, matchingY, quoteDeposit, quoteWithdraw } from "@/lib/shares";
import { depositTx, loadVault, withdrawTx, type VaultView } from "@/lib/vault";

/** Slippage allowed between the preview and execution: 0.5%. */
const SLIPPAGE_BPS = 50n;
const withSlippage = (v: bigint) => (v * (10_000n - SLIPPAGE_BPS)) / 10_000n;

export function Trade({ view, onDone }: { view: VaultView; onDone: (msg: string) => void }) {
  const [mode, setMode] = useState<"deposit" | "withdraw">("deposit");
  return (
    <section className="trade" aria-label="Deposit or withdraw">
      <div className="tabs" role="tablist">
        {(["deposit", "withdraw"] as const).map((m) => (
          <button key={m} role="tab" aria-selected={mode === m} className={mode === m ? "on" : ""} onClick={() => setMode(m)}>
            {m === "deposit" ? "Deposit" : "Withdraw"}
          </button>
        ))}
      </div>
      {mode === "deposit" ? <Deposit view={view} onDone={onDone} /> : <Withdraw view={view} onDone={onDone} />}
    </section>
  );
}

function useSend(onDone: (msg: string) => void) {
  const { connection } = useConnection();
  const { sendTransaction } = useWallet();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const send = async (build: () => Promise<import("@solana/web3.js").Transaction>, done: string, after?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      const tx = await build();
      const sig = await sendTransaction(tx, connection);
      await connection.confirmTransaction(sig, "confirmed");
      after?.();
      onDone(done);
    } catch (e) {
      setError(readable(e));
    } finally {
      setBusy(false);
    }
  };
  return { send, busy, error };
}

/** What to tell the user for the vault errors a person can run into. */
const FRIENDLY: Record<string, string> = {
  AmountBelowMinimum: "The price moved while the transaction was on its way, so you would have received less than shown. Nothing was withdrawn; try again.",
  SharesBelowMinimum: "The price moved while the transaction was on its way, so you would have received fewer shares than shown. Nothing was deposited; try again.",
  ZeroShares: "This deposit is too small to mint a share.",
  FirstDepositTooSmall: "The first deposit must add up to at least 10,000 base units.",
};

/** The vault's error message from a failed transaction, or the wallet's. */
function readable(e: unknown): string {
  const err = e as { logs?: string[]; message?: string };
  const logs: string[] = err?.logs ?? [];
  const all = [...logs, err?.message ?? ""].join("\n");
  const code = /Error Code: (\w+)/.exec(all)?.[1];
  if (code && FRIENDLY[code]) return FRIENDLY[code];
  const msg = logs.map((l) => /Error Message: (.*)\./.exec(l)?.[1]).find(Boolean);
  if (msg) return msg.charAt(0).toUpperCase() + msg.slice(1) + ".";
  const text = e instanceof Error ? e.message : String(e);
  return text.includes("User rejected") ? "You cancelled the transaction in your wallet." : text;
}

function Deposit({ view, onDone }: { view: VaultView; onDone: (msg: string) => void }) {
  const { publicKey } = useWallet();
  const { connection } = useConnection();
  const [tx, setTx] = useState("");
  const [ty, setTy] = useState("");
  const { send, busy, error } = useSend(onDone);
  const totalX = view.idleX + view.positionX;
  const totalY = view.idleY + view.positionY;
  const first = view.supply === 0n;
  const x = parseAmount(tx, view.decimalsX);
  const y = parseAmount(ty, view.decimalsY);
  const quote = useMemo(() => (x !== null && y !== null ? quoteDeposit(x, y, totalX, totalY, view.supply) : null), [x, y, totalX, totalY, view.supply]);
  // SOL also pays fees and account rent: keep 0.05 SOL back.
  const balX = view.user ? view.user.x + (view.user.lamports > 50_000_000n ? view.user.lamports - 50_000_000n : 0n) : 0n;
  const balY = view.user?.y ?? 0n;
  const short = quote && (quote.amountX > balX || quote.amountY > balY);

  const setX = (s: string) => {
    setTx(s);
    const v = parseAmount(s, view.decimalsX);
    if (v !== null && !first && totalX > 0n) setTy(fmt(matchingY(v, totalX, totalY), view.decimalsY, view.decimalsY).replace(/,/g, ""));
  };
  const setY = (s: string) => {
    setTy(s);
    const v = parseAmount(s, view.decimalsY);
    if (v !== null && !first && totalY > 0n) setTx(fmt(matchingX(v, totalX, totalY), view.decimalsX, view.decimalsX).replace(/,/g, ""));
  };

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (!publicKey || !quote || x === null || y === null) return;
        // Quote again from fresh state: the page may be a few seconds old.
        const build = async () => {
          const fresh = await loadVault(connection, publicKey);
          const q = quoteDeposit(x, y, fresh.idleX + fresh.positionX, fresh.idleY + fresh.positionY, fresh.supply);
          if (!q) throw new Error("This deposit is too small to mint a share.");
          return depositTx(connection, fresh, publicKey, x, y, withSlippage(q.shares));
        };
        send(build, "Deposited", () => {
          setTx("");
          setTy("");
        });
      }}
    >
      <p className="hint">
        {first
          ? "This is the first deposit: it sets the vault's mix of the two tokens."
          : `New deposits match the vault's current mix, so you put in both tokens. Typing one fills the other.`}
      </p>
      <Field label={SYMBOL_X} value={tx} onChange={setX} balance={fmt(balX, view.decimalsX)} onMax={() => setX(fmt(balX, view.decimalsX, view.decimalsX).replace(/,/g, ""))} />
      <Field label={SYMBOL_Y} value={ty} onChange={setY} balance={fmt(balY, view.decimalsY)} onMax={() => setY(fmt(balY, view.decimalsY, view.decimalsY).replace(/,/g, ""))} />
      <dl className="preview">
        <dt>You receive</dt>
        <dd>{quote ? `${fmt(quote.shares, 9)} shares` : "–"}</dd>
        <dt>You pay</dt>
        <dd>{quote ? `${fmt(quote.amountX, view.decimalsX)} ${SYMBOL_X} and ${fmt(quote.amountY, view.decimalsY)} ${SYMBOL_Y}` : "–"}</dd>
      </dl>
      {short && <p className="error">Not enough balance for this deposit.</p>}
      {error && <p className="error">{error}</p>}
      <button className="primary" disabled={!publicKey || !quote || !!short || busy}>
        {!publicKey ? "Connect a wallet to deposit" : busy ? "Depositing…" : "Deposit"}
      </button>
    </form>
  );
}

function Withdraw({ view, onDone }: { view: VaultView; onDone: (msg: string) => void }) {
  const { publicKey } = useWallet();
  const { connection } = useConnection();
  const [pct, setPct] = useState(100);
  const { send, busy, error } = useSend(onDone);
  const held = view.user?.shares ?? 0n;
  const shares = (held * BigInt(pct)) / 100n;
  const out = quoteWithdraw(shares, view.idleX + view.positionX, view.idleY + view.positionY, view.supply);

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (!publicKey || shares === 0n) return;
        const build = async () => {
          const fresh = await loadVault(connection, publicKey);
          const n = ((fresh.user?.shares ?? 0n) * BigInt(pct)) / 100n;
          const q = quoteWithdraw(n, fresh.idleX + fresh.positionX, fresh.idleY + fresh.positionY, fresh.supply);
          return withdrawTx(connection, fresh, publicKey, n, withSlippage(q.x), withSlippage(q.y));
        };
        send(build, "Withdrawn");
      }}
    >
      <p className="hint">Withdrawals pay out both tokens in the vault&apos;s current mix, swap fees included.</p>
      <label className="slider">
        <span>
          {pct}% of your {fmt(held, 9)} shares
        </span>
        <input type="range" min={1} max={100} value={pct} onChange={(e) => setPct(Number(e.target.value))} />
      </label>
      <dl className="preview">
        <dt>You receive</dt>
        <dd>
          {fmt(out.x, view.decimalsX)} {SYMBOL_X} and {fmt(out.y, view.decimalsY)} {SYMBOL_Y}
        </dd>
      </dl>
      {error && <p className="error">{error}</p>}
      <button className="primary" disabled={!publicKey || shares === 0n || busy}>
        {!publicKey ? "Connect a wallet to withdraw" : held === 0n ? "No shares to withdraw" : busy ? "Withdrawing…" : "Withdraw"}
      </button>
    </form>
  );
}

function Field(p: { label: string; value: string; onChange: (s: string) => void; balance: string; onMax: () => void }) {
  return (
    <label className="field">
      <span className="name">{p.label}</span>
      <input inputMode="decimal" placeholder="0.0" value={p.value} onChange={(e) => p.onChange(e.target.value)} />
      <button type="button" className="max" onClick={p.onMax}>
        Max {p.balance}
      </button>
    </label>
  );
}
