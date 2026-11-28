/** A token amount in base units as a decimal string, trimmed to `maxFrac` places. */
export function fmt(amount: bigint, decimals: number, maxFrac = 4): string {
  const neg = amount < 0n;
  const a = neg ? -amount : amount;
  const base = 10n ** BigInt(decimals);
  const whole = a / base;
  let frac = (a % base).toString().padStart(decimals, "0").slice(0, maxFrac).replace(/0+$/, "");
  const w = whole.toLocaleString("en-US");
  if (frac === "" && whole === 0n && a > 0n) return `${neg ? "-" : ""}<0.${"0".repeat(Math.max(maxFrac - 1, 0))}1`;
  return `${neg ? "-" : ""}${w}${frac ? "." + frac : ""}`;
}

/** Parses a decimal string typed by a person into base units; null if malformed. */
export function parseAmount(text: string, decimals: number): bigint | null {
  const t = text.trim().replace(/,/g, "");
  if (t === "") return 0n;
  if (!/^\d*\.?\d*$/.test(t) || t === ".") return null;
  const [w, f = ""] = t.split(".");
  if (f.length > decimals) return null;
  return BigInt(w || "0") * 10n ** BigInt(decimals) + BigInt((f + "0".repeat(decimals)).slice(0, decimals) || "0");
}

export const toNumber = (amount: bigint, decimals: number) => Number(amount) / 10 ** decimals;

export function fmtPrice(p: number): string {
  return p >= 100 ? p.toFixed(2) : p >= 1 ? p.toFixed(3) : p.toPrecision(4);
}

export function ago(unix: number | null): string {
  if (!unix) return "";
  const s = Math.max(0, Math.floor(Date.now() / 1000) - unix);
  if (s < 60) return `${s} s ago`;
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

export const short = (k: string) => `${k.slice(0, 4)}…${k.slice(-4)}`;
