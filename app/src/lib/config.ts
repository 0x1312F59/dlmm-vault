import { PublicKey } from "@solana/web3.js";

export const RPC_URL = process.env.NEXT_PUBLIC_RPC_URL ?? "http://127.0.0.1:8899";
/** The DLMM pool the vault provides liquidity to (SOL-USDC by default). */
export const POOL = new PublicKey(process.env.NEXT_PUBLIC_POOL ?? "5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6");
/** On the local validator the page offers test tokens and a burner wallet. */
export const LOCALNET = RPC_URL.includes("127.0.0.1") || RPC_URL.includes("localhost");
export const SYMBOL_X = process.env.NEXT_PUBLIC_SYMBOL_X ?? "SOL";
export const SYMBOL_Y = process.env.NEXT_PUBLIC_SYMBOL_Y ?? "USDC";
