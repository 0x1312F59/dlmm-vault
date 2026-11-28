// Read-only views of Meteora DLMM accounts, mirroring programs/dlmm-vault/src/dlmm.rs.
// Same byte offsets, same per-bin floor rounding, so the page shows exactly what the
// program will compute.

import { PublicKey } from "@solana/web3.js";

export const DLMM_PROGRAM_ID = new PublicKey("LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo");
export const BIN_ARRAY_SIZE = 70;

const u64 = (d: Uint8Array, at: number) => new DataView(d.buffer, d.byteOffset).getBigUint64(at, true);
const i64 = (d: Uint8Array, at: number) => new DataView(d.buffer, d.byteOffset).getBigInt64(at, true);
const i32 = (d: Uint8Array, at: number) => new DataView(d.buffer, d.byteOffset).getInt32(at, true);
const u16 = (d: Uint8Array, at: number) => new DataView(d.buffer, d.byteOffset).getUint16(at, true);
const u128 = (d: Uint8Array, at: number) => u64(d, at) | (u64(d, at + 8) << 64n);
const key = (d: Uint8Array, at: number) => new PublicKey(d.subarray(at, at + 32));

export interface Pair {
  activeId: number;
  binStep: number;
  tokenXMint: PublicKey;
  tokenYMint: PublicKey;
  reserveX: PublicKey;
  reserveY: PublicKey;
  oracle: PublicKey;
}

export function parsePair(d: Uint8Array): Pair {
  return {
    activeId: i32(d, 76),
    binStep: u16(d, 80),
    tokenXMint: key(d, 88),
    tokenYMint: key(d, 120),
    reserveX: key(d, 152),
    reserveY: key(d, 184),
    oracle: key(d, 552),
  };
}

export interface Bin {
  id: number;
  amountX: bigint;
  amountY: bigint;
  liquiditySupply: bigint;
}

export interface BinArray {
  index: number;
  bins: Bin[];
}

export function parseBinArray(d: Uint8Array): BinArray {
  const index = Number(i64(d, 8));
  const bins: Bin[] = [];
  for (let i = 0; i < BIN_ARRAY_SIZE; i++) {
    const at = 56 + i * 144;
    bins.push({
      id: index * BIN_ARRAY_SIZE + i,
      amountX: u64(d, at),
      amountY: u64(d, at + 8),
      liquiditySupply: u128(d, at + 32),
    });
  }
  return { index, bins };
}

export interface Position {
  lowerBinId: number;
  upperBinId: number;
  shares: bigint[];
}

export function parsePosition(d: Uint8Array): Position {
  const lowerBinId = i32(d, 7912);
  const upperBinId = i32(d, 7916);
  const shares: bigint[] = [];
  for (let i = 0; i <= upperBinId - lowerBinId; i++) shares.push(u128(d, 72 + 16 * i));
  return { lowerBinId, upperBinId, shares };
}

export const binArrayIndex = (binId: number) => Math.floor(binId / BIN_ARRAY_SIZE);

export function binArrayAddress(lbPair: PublicKey, index: number): PublicKey {
  const buf = new Uint8Array(8);
  new DataView(buf.buffer).setBigInt64(0, BigInt(index), true);
  return PublicKey.findProgramAddressSync([Buffer.from("bin_array"), lbPair.toBuffer(), buf], DLMM_PROGRAM_ID)[0];
}

export function binArraysFor(lbPair: PublicKey, lower: number, upper: number): PublicKey[] {
  const out: PublicKey[] = [];
  for (let i = binArrayIndex(lower); i <= binArrayIndex(upper); i++) out.push(binArrayAddress(lbPair, i));
  return out;
}

/** The position's share of one bin, rounded down as DLMM does. */
export function shareOfBin(share: bigint, bin: Bin): { x: bigint; y: bigint } {
  if (share === 0n || bin.liquiditySupply === 0n) return { x: 0n, y: 0n };
  return { x: (share * bin.amountX) / bin.liquiditySupply, y: (share * bin.amountY) / bin.liquiditySupply };
}

/** Tokens the position could withdraw now, excluding unclaimed fees. */
export function positionAmounts(pos: Position, bins: Map<number, Bin>): { x: bigint; y: bigint } {
  let x = 0n;
  let y = 0n;
  pos.shares.forEach((share, i) => {
    const bin = bins.get(pos.lowerBinId + i);
    if (!bin) throw new Error(`bin ${pos.lowerBinId + i} not loaded`);
    const s = shareOfBin(share, bin);
    x += s.x;
    y += s.y;
  });
  return { x, y };
}

/** Price of one whole X in whole Y at a bin. */
export function binPrice(binId: number, binStep: number, decimalsX: number, decimalsY: number): number {
  return Math.pow(1 + binStep / 10_000, binId) * Math.pow(10, decimalsX - decimalsY);
}
