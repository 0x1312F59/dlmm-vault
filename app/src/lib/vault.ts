// Reads the vault and builds its transactions.

import { BN, BorshCoder, EventParser, Program, type Idl } from "@coral-xyz/anchor";
import {
  ASSOCIATED_TOKEN_PROGRAM_ID,
  NATIVE_MINT,
  TOKEN_PROGRAM_ID,
  createAssociatedTokenAccountIdempotentInstruction,
  createCloseAccountInstruction,
  createSyncNativeInstruction,
  getAssociatedTokenAddressSync,
} from "@solana/spl-token";
import {
  ComputeBudgetProgram,
  Connection,
  PublicKey,
  SystemProgram,
  Transaction,
  type TransactionInstruction,
} from "@solana/web3.js";
import idlJson from "../idl/dlmm_vault.json";
import {
  DLMM_PROGRAM_ID,
  binArrayAddress,
  binArrayIndex,
  binArraysFor,
  parseBinArray,
  parsePair,
  parsePosition,
  positionAmounts,
  shareOfBin,
  type Bin,
  type Pair,
  type Position,
} from "./dlmm";
import { POOL } from "./config";

export const IDL = idlJson as Idl;
export const VAULT_PROGRAM_ID = new PublicKey(IDL.address);
const coder = new BorshCoder(IDL);
const MEMO = new PublicKey("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

const pda = (seeds: (Buffer | Uint8Array)[], program = VAULT_PROGRAM_ID) =>
  PublicKey.findProgramAddressSync(seeds, program)[0];

export const VAULT = pda([Buffer.from("vault"), POOL.toBuffer()]);
export const SHARE_MINT = pda([Buffer.from("shares"), VAULT.toBuffer()]);
export const TOKEN_X_VAULT = pda([Buffer.from("token_x"), VAULT.toBuffer()]);
export const TOKEN_Y_VAULT = pda([Buffer.from("token_y"), VAULT.toBuffer()]);
export const LOCKED_SHARES_ACCOUNT = pda([Buffer.from("locked"), VAULT.toBuffer()]);
const EVENT_AUTHORITY = pda([Buffer.from("__event_authority")], DLMM_PROGRAM_ID);
const BITMAP = pda([Buffer.from("bitmap"), POOL.toBuffer()], DLMM_PROGRAM_ID);

export interface VaultAccount {
  admin: PublicKey;
  keeper: PublicKey;
  position: PublicKey;
  lowerBinId: number;
  width: number;
  maxWidth: number;
  rebalanceCooldown: bigint;
  lastRebalanceAt: bigint;
}

export interface VaultView {
  exists: boolean;
  vault: VaultAccount | null;
  pair: Pair;
  decimalsX: number;
  decimalsY: number;
  idleX: bigint;
  idleY: bigint;
  positionX: bigint;
  positionY: bigint;
  supply: bigint;
  position: Position | null;
  /** Bins around the active bin, with the vault's share of each. */
  bins: { bin: Bin; vaultX: bigint; vaultY: bigint }[];
  hasBitmapExtension: boolean;
  user: { x: bigint; y: bigint; lamports: bigint; shares: bigint } | null;
}

const tokenAmount = (d: Uint8Array) => new DataView(d.buffer, d.byteOffset).getBigUint64(64, true);
const mintSupply = (d: Uint8Array) => new DataView(d.buffer, d.byteOffset).getBigUint64(36, true);
const mintDecimals = (d: Uint8Array) => d[44];
const hasPosition = (v: VaultAccount | null) => !!v && !v.position.equals(PublicKey.default);

function decodeVault(data: Buffer): VaultAccount {
  const raw = coder.accounts.decode("Vault", data) as Record<string, never>;
  const get = <T,>(snake: string): T => {
    const camel = snake.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
    return (raw[snake] ?? raw[camel]) as T;
  };
  return {
    admin: get<PublicKey>("admin"),
    keeper: get<PublicKey>("keeper"),
    position: get<PublicKey>("position"),
    lowerBinId: get<number>("lower_bin_id"),
    width: get<number>("width"),
    maxWidth: get<number>("max_width"),
    rebalanceCooldown: BigInt(get<BN>("rebalance_cooldown").toString()),
    lastRebalanceAt: BigInt(get<BN>("last_rebalance_at").toString()),
  };
}

/** Bins shown on the chart: this many on each side of the active bin. */
export const CHART_HALF_WIDTH = 45;

export async function loadVault(conn: Connection, owner: PublicKey | null): Promise<VaultView> {
  const [vaultAcc, pairAcc, bitmapAcc] = await conn.getMultipleAccountsInfo([VAULT, POOL, BITMAP]);
  if (!pairAcc) throw new Error(`Pool ${POOL.toBase58()} not found on this cluster`);
  const pair = parsePair(pairAcc.data);
  const vault = vaultAcc ? decodeVault(vaultAcc.data) : null;
  const position = hasPosition(vault) ? vault!.position : null;

  const lo = pair.activeId - CHART_HALF_WIDTH;
  const hi = pair.activeId + CHART_HALF_WIDTH;
  const arrayIdx = new Set<number>();
  for (let i = binArrayIndex(lo); i <= binArrayIndex(hi); i++) arrayIdx.add(i);
  if (vault && position) {
    for (let i = binArrayIndex(vault.lowerBinId); i <= binArrayIndex(vault.lowerBinId + vault.width - 1); i++) arrayIdx.add(i);
  }
  const arrayKeys = [...arrayIdx].map((i) => binArrayAddress(POOL, i));
  const userKeys = owner
    ? [
        getAssociatedTokenAddressSync(pair.tokenXMint, owner, true),
        getAssociatedTokenAddressSync(pair.tokenYMint, owner, true),
        getAssociatedTokenAddressSync(SHARE_MINT, owner, true),
        owner,
      ]
    : [];
  const keys = [TOKEN_X_VAULT, TOKEN_Y_VAULT, SHARE_MINT, pair.tokenXMint, pair.tokenYMint, ...(position ? [position] : []), ...arrayKeys, ...userKeys];
  const accs = await conn.getMultipleAccountsInfo(keys);
  let k = 0;
  const next = () => accs[k++];
  const [tx, ty, sm, mx, my] = [next(), next(), next(), next(), next()];
  const posAcc = position ? next() : null;
  const bins = new Map<number, Bin>();
  for (const _ of arrayKeys) {
    const a = next();
    if (a) for (const b of parseBinArray(a.data).bins) bins.set(b.id, b);
  }
  let user: VaultView["user"] = null;
  if (owner) {
    const [ux, uy, us, sol] = [next(), next(), next(), next()];
    user = {
      x: ux ? tokenAmount(ux.data) : 0n,
      y: uy ? tokenAmount(uy.data) : 0n,
      shares: us ? tokenAmount(us.data) : 0n,
      lamports: BigInt(sol?.lamports ?? 0),
    };
  }

  const pos = posAcc ? parsePosition(posAcc.data) : null;
  const amounts = pos ? positionAmounts(pos, bins) : { x: 0n, y: 0n };
  const chart = [];
  for (let id = lo; id <= hi; id++) {
    const bin = bins.get(id) ?? { id, amountX: 0n, amountY: 0n, liquiditySupply: 0n };
    const share = pos && id >= pos.lowerBinId && id <= pos.upperBinId ? pos.shares[id - pos.lowerBinId] : 0n;
    const s = shareOfBin(share, bin);
    chart.push({ bin, vaultX: s.x, vaultY: s.y });
  }
  return {
    exists: !!vault,
    vault,
    pair,
    decimalsX: mx ? mintDecimals(mx.data) : 9,
    decimalsY: my ? mintDecimals(my.data) : 6,
    idleX: tx ? tokenAmount(tx.data) : 0n,
    idleY: ty ? tokenAmount(ty.data) : 0n,
    positionX: amounts.x,
    positionY: amounts.y,
    supply: sm ? mintSupply(sm.data) : 0n,
    position: pos,
    bins: chart,
    hasBitmapExtension: !!bitmapAcc,
    user,
  };
}

function program(conn: Connection) {
  return new Program(IDL, { connection: conn });
}

function poolAccounts(v: VaultView) {
  return {
    lbPair: POOL,
    binArrayBitmapExtension: v.hasBitmapExtension ? BITMAP : null,
    reserveX: v.pair.reserveX,
    reserveY: v.pair.reserveY,
    tokenXMint: v.pair.tokenXMint,
    tokenYMint: v.pair.tokenYMint,
    tokenXProgram: TOKEN_PROGRAM_ID,
    tokenYProgram: TOKEN_PROGRAM_ID,
    memoProgram: MEMO,
    eventAuthority: EVENT_AUTHORITY,
    dlmmProgram: DLMM_PROGRAM_ID,
  };
}

function positionArrays(v: VaultView) {
  if (!v.vault || !hasPosition(v.vault)) return [];
  return binArraysFor(POOL, v.vault.lowerBinId, v.vault.lowerBinId + v.vault.width - 1).map((pubkey) => ({
    pubkey,
    isSigner: false,
    isWritable: true,
  }));
}

function userAccounts(v: VaultView, owner: PublicKey) {
  const ux = getAssociatedTokenAddressSync(v.pair.tokenXMint, owner, true);
  const uy = getAssociatedTokenAddressSync(v.pair.tokenYMint, owner, true);
  const us = getAssociatedTokenAddressSync(SHARE_MINT, owner, true);
  const create = [
    [ux, v.pair.tokenXMint],
    [uy, v.pair.tokenYMint],
    [us, SHARE_MINT],
  ].map(([ata, mint]) =>
    createAssociatedTokenAccountIdempotentInstruction(owner, ata, owner, mint, TOKEN_PROGRAM_ID, ASSOCIATED_TOKEN_PROGRAM_ID),
  );
  return { ux, uy, us, create };
}

function finish(ixs: TransactionInstruction[], owner: PublicKey) {
  const tx = new Transaction().add(ComputeBudgetProgram.setComputeUnitLimit({ units: 1_000_000 }), ...ixs);
  tx.feePayer = owner;
  return tx;
}

/** Deposit at most maxX/maxY. Native SOL is wrapped first when X is wrapped SOL. */
export async function depositTx(conn: Connection, v: VaultView, owner: PublicKey, maxX: bigint, maxY: bigint, minShares: bigint) {
  const { ux, uy, us, create } = userAccounts(v, owner);
  const ixs: TransactionInstruction[] = [...create];
  if (v.pair.tokenXMint.equals(NATIVE_MINT) && v.user && v.user.x < maxX) {
    ixs.push(SystemProgram.transfer({ fromPubkey: owner, toPubkey: ux, lamports: maxX - v.user.x }), createSyncNativeInstruction(ux));
  }
  const ix = await program(conn)
    .methods.deposit(bn(maxX), bn(maxY), bn(minShares))
    .accountsPartial(accounts({
      user: owner,
      vault: VAULT,
      pool: poolAccounts(v),
      position: hasPosition(v.vault) ? v.vault!.position : null,
      tokenXVault: TOKEN_X_VAULT,
      tokenYVault: TOKEN_Y_VAULT,
      shareMint: SHARE_MINT,
      lockedShares: LOCKED_SHARES_ACCOUNT,
      userTokenX: ux,
      userTokenY: uy,
      userShares: us,
      shareTokenProgram: TOKEN_PROGRAM_ID,
    }))
    .remainingAccounts(positionArrays(v))
    .instruction();
  return finish([...ixs, ix], owner);
}

/** Burn `shares`; wrapped SOL received is unwrapped back to SOL. */
export async function withdrawTx(conn: Connection, v: VaultView, owner: PublicKey, shares: bigint, minX: bigint, minY: bigint) {
  const { ux, uy, us, create } = userAccounts(v, owner);
  const ix = await program(conn)
    .methods.withdraw(bn(shares), bn(minX), bn(minY))
    .accountsPartial(accounts({
      user: owner,
      vault: VAULT,
      pool: poolAccounts(v),
      position: hasPosition(v.vault) ? v.vault!.position : null,
      tokenXVault: TOKEN_X_VAULT,
      tokenYVault: TOKEN_Y_VAULT,
      shareMint: SHARE_MINT,
      userTokenX: ux,
      userTokenY: uy,
      userShares: us,
      shareTokenProgram: TOKEN_PROGRAM_ID,
    }))
    .remainingAccounts(positionArrays(v))
    .instruction();
  const ixs = [...create, ix];
  if (v.pair.tokenXMint.equals(NATIVE_MINT)) ixs.push(createCloseAccountInstruction(ux, owner, owner));
  return finish(ixs, owner);
}

const bn = (v: bigint) => new BN(v.toString());

/** The IDL is loaded untyped, so optional accounts (null) need a cast; Anchor accepts null. */
const accounts = (o: Record<string, unknown>) => o as Record<string, PublicKey>;

/** Decoded event fields come back snake_case or camelCase depending on the coder. */
function field(d: Record<string, { toString(): string }>, snake: string) {
  const camel = snake.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());
  return (d[snake] ?? d[camel]).toString();
}

export type VaultEvent =
  | { kind: "deposited"; signature: string; time: number | null; user: string; x: bigint; y: bigint; shares: bigint }
  | { kind: "withdrawn"; signature: string; time: number | null; user: string; x: bigint; y: bigint; shares: bigint }
  | { kind: "rebalanced"; signature: string; time: number | null; lower: number; width: number; active: number };

/** The vault's recent deposits, withdrawals and rebalances, newest first. */
export async function loadEvents(conn: Connection, limit = 12): Promise<VaultEvent[]> {
  const sigs = await conn.getSignaturesForAddress(VAULT, { limit: 40 });
  const ok = sigs.filter((s) => !s.err);
  const txs = await conn.getTransactions(
    ok.map((s) => s.signature),
    { maxSupportedTransactionVersion: 0, commitment: "confirmed" },
  );
  const parser = new EventParser(VAULT_PROGRAM_ID, coder);
  const out: VaultEvent[] = [];
  txs.forEach((tx, i) => {
    const logs = tx?.meta?.logMessages;
    if (!logs) return;
    const base = { signature: ok[i].signature, time: ok[i].blockTime ?? null };
    for (const e of parser.parseLogs(logs)) {
      const d = e.data as Record<string, { toString(): string }>;
      const big = (k: string) => BigInt(field(d, k));
      const name = e.name.toLowerCase();
      if (name === "deposited" || name === "withdrawn") {
        out.push({ kind: name, ...base, user: field(d, "user"), x: big("amount_x"), y: big("amount_y"), shares: big("shares") });
      } else if (name === "rebalanced") {
        out.push({ kind: "rebalanced", ...base, lower: Number(field(d, "lower_bin_id")), width: Number(field(d, "width")), active: Number(field(d, "active_id")) });
      }
    }
  });
  return out.slice(0, limit);
}
