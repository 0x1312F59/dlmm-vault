"use client";

import { useState } from "react";
import { binPrice } from "@/lib/dlmm";
import { fmtPrice, toNumber } from "@/lib/format";
import { SYMBOL_X, SYMBOL_Y } from "@/lib/config";
import type { VaultView } from "@/lib/vault";

// Pool bars on top; the vault's own bins in a strip below on their own scale, since the
// vault is usually a sliver of the pool and would not show on the pool's scale.
const POOL_H = 190;
const GAP = 14;
const VAULT_H = 56;
const H = POOL_H + GAP + VAULT_H + 28;
const VAULT_TOP = POOL_H + GAP;

/**
 * Pool liquidity per bin around the active bin, the vault's own liquidity per bin below it,
 * and the vault's range as a band. Bars are the value of each bin in Y at that bin's price.
 */
export function BinLadder({ view }: { view: VaultView }) {
  const [hover, setHover] = useState<number | null>(null);
  const { pair, decimalsX, decimalsY, vault } = view;
  const price = (id: number) => binPrice(id, pair.binStep, decimalsX, decimalsY);
  const value = (x: bigint, y: bigint, id: number) => toNumber(x, decimalsX) * price(id) + toNumber(y, decimalsY);

  const rows = view.bins.map(({ bin, vaultX, vaultY }) => ({
    id: bin.id,
    pool: value(bin.amountX, bin.amountY, bin.id),
    mine: value(vaultX, vaultY, bin.id),
    x: bin.amountX,
    y: bin.amountY,
  }));
  // Scale to a high percentile, not the max: one deep bin would flatten the rest.
  const sorted = rows.map((r) => r.pool).sort((a, b) => a - b);
  const cap = Math.max(sorted[Math.floor(sorted.length * 0.95)] ?? 1, 1e-9);
  const n = rows.length;
  const W = 1000;
  const bw = W / n;
  const y = (v: number) => POOL_H * (1 - Math.min(v / cap, 1));
  const capMine = Math.max(...rows.map((r) => r.mine), 1e-9);
  const yMine = (v: number) => VAULT_H * Math.min(v / capMine, 1);
  const inRange = (id: number) => !!vault && view.position !== null && id >= vault.lowerBinId && id <= vault.lowerBinId + vault.width - 1;
  const rangeIdx = rows.map((r, i) => (inRange(r.id) ? i : -1)).filter((i) => i >= 0);
  const activeIdx = rows.findIndex((r) => r.id === pair.activeId);
  const h = hover !== null ? rows[hover] : null;
  const ticks = [0, Math.floor(n / 4), Math.floor(n / 2), Math.floor((3 * n) / 4), n - 1];

  return (
    <figure className="ladder">
      <svg
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        role="img"
        aria-label={`Liquidity in ${n} bins around the active price; the vault holds bins ${vault?.lowerBinId ?? "none"} onwards`}
        onMouseLeave={() => setHover(null)}
      >
        {rangeIdx.length > 0 && (
          <rect className="range" x={rangeIdx[0] * bw} y={0} width={rangeIdx.length * bw} height={VAULT_TOP + VAULT_H} />
        )}
        {rows.map((r, i) => (
          <g key={r.id} onMouseEnter={() => setHover(i)}>
            <rect className="hit" x={i * bw} y={0} width={bw} height={VAULT_TOP + VAULT_H} />
            <rect className={r.id < pair.activeId ? "bar y" : r.id > pair.activeId ? "bar x" : "bar both"} x={i * bw + bw * 0.12} y={y(r.pool)} width={bw * 0.76} height={POOL_H - y(r.pool)} />
            {r.mine > 0 && <rect className="mine" x={i * bw + bw * 0.12} y={VAULT_TOP} width={bw * 0.76} height={yMine(r.mine)} />}
          </g>
        ))}
        {activeIdx >= 0 && <line className="active" x1={(activeIdx + 0.5) * bw} x2={(activeIdx + 0.5) * bw} y1={0} y2={VAULT_TOP + VAULT_H} />}
        <line className="axis" x1={0} x2={W} y1={POOL_H} y2={POOL_H} />
        <line className="axis" x1={0} x2={W} y1={VAULT_TOP} y2={VAULT_TOP} />
      </svg>
      <div className="ticks" aria-hidden>
        {ticks.map((i) => (
          <span key={i} style={{ left: `${((i + 0.5) / n) * 100}%` }}>
            {fmtPrice(price(rows[i].id))}
          </span>
        ))}
      </div>
      <figcaption>
        {h ? (
          <>
            Bin {h.id} at {fmtPrice(price(h.id))} {SYMBOL_Y}: pool holds {fmtPrice(toNumber(h.x, decimalsX))} {SYMBOL_X} and{" "}
            {fmtPrice(toNumber(h.y, decimalsY))} {SYMBOL_Y}
            {h.mine > 0 ? `, the vault ${((h.mine / h.pool) * 100).toFixed(2)}% of it` : ""}.
          </>
        ) : (
          <>
            <span className="key k-pool" /> Pool liquidity per bin, above the line <span className="key k-mine" /> The vault&apos;s liquidity per
            bin, below it, on its own scale <span className="key k-active" /> Active bin. Point at a bin to see what it holds.
          </>
        )}
      </figcaption>
    </figure>
  );
}
