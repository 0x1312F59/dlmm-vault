// Share math, mirroring programs/dlmm-vault/src/math.rs.

export const LOCKED_SHARES = 1_000n;

const ceilDiv = (a: bigint, b: bigint) => (a + b - 1n) / b;

export interface DepositQuote {
  shares: bigint;
  amountX: bigint;
  amountY: bigint;
}

/** What a deposit of at most maxX/maxY would mint and take, or null if it mints nothing. */
export function quoteDeposit(maxX: bigint, maxY: bigint, totalX: bigint, totalY: bigint, supply: bigint): DepositQuote | null {
  if (supply === 0n) {
    const shares = maxX + maxY;
    return shares >= 10n * LOCKED_SHARES ? { shares: shares - LOCKED_SHARES, amountX: maxX, amountY: maxY } : null;
  }
  if (totalX === 0n && totalY === 0n) return null;
  let shares: bigint | null = null;
  if (totalX > 0n) shares = (maxX * supply) / totalX;
  if (totalY > 0n) {
    const s = (maxY * supply) / totalY;
    shares = shares === null || s < shares ? s : shares;
  }
  if (!shares) return null;
  return { shares, amountX: ceilDiv(shares * totalX, supply), amountY: ceilDiv(shares * totalY, supply) };
}

/** The Y amount that matches `x` at the vault's current composition (to prefill a form). */
export function matchingY(x: bigint, totalX: bigint, totalY: bigint): bigint {
  return totalX === 0n ? 0n : ceilDiv(x * totalY, totalX);
}

export function matchingX(y: bigint, totalX: bigint, totalY: bigint): bigint {
  return totalY === 0n ? 0n : ceilDiv(y * totalX, totalY);
}

export function quoteWithdraw(shares: bigint, totalX: bigint, totalY: bigint, supply: bigint): { x: bigint; y: bigint } {
  if (supply === 0n) return { x: 0n, y: 0n };
  return { x: (shares * totalX) / supply, y: (shares * totalY) / supply };
}
