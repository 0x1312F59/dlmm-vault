// Local validator only: airdrops SOL and mints test USDC to a wallet. The localnet script
// gives the cloned USDC mint a local mint authority (see scripts/localnet.sh).
import { NextResponse } from "next/server";
import { Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, Transaction, sendAndConfirmTransaction } from "@solana/web3.js";
import { createAssociatedTokenAccountIdempotentInstruction, createMintToInstruction, getAssociatedTokenAddressSync } from "@solana/spl-token";
import { readFileSync } from "node:fs";
import { LOCALNET, RPC_URL } from "@/lib/config";

const USDC = new PublicKey(process.env.NEXT_PUBLIC_MINT_Y ?? "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

export async function POST(req: Request) {
  const path = process.env.FAUCET_KEYPAIR;
  if (!LOCALNET || !path) return NextResponse.json({ error: "The faucet only runs against the local validator." }, { status: 404 });
  const { owner } = (await req.json()) as { owner: string };
  const to = new PublicKey(owner);
  const faucet = Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(path, "utf8"))));
  const conn = new Connection(RPC_URL, "confirmed");
  const sig = await conn.requestAirdrop(to, 20 * LAMPORTS_PER_SOL);
  await conn.confirmTransaction(sig, "confirmed");
  const ata = getAssociatedTokenAddressSync(USDC, to, true);
  const tx = new Transaction().add(
    createAssociatedTokenAccountIdempotentInstruction(faucet.publicKey, ata, to, USDC),
    createMintToInstruction(USDC, ata, faucet.publicKey, 2_000_000_000n),
  );
  await sendAndConfirmTransaction(conn, tx, [faucet]);
  return NextResponse.json({ sol: 20, usdc: 2000 });
}
