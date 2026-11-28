#!/usr/bin/env bash
# Starts a local validator with Meteora DLMM, the vault program and the SOL-USDC pool exactly
# as it was on mainnet when the fixtures were taken. Keys live in target/localnet/.
#
#   cargo run -p fixtures && cargo build-sbf --manifest-path programs/dlmm-vault/Cargo.toml
#   scripts/localnet.sh            # runs in the foreground; Ctrl-C stops it
set -euo pipefail
cd "$(dirname "$0")/.."
DIR=target/localnet
mkdir -p "$DIR"
for key in faucet admin keeper; do
  [ -f "$DIR/$key.json" ] || solana-keygen new --no-bip39-passphrase --silent --outfile "$DIR/$key.json" >/dev/null
done
python3 scripts/localnet_accounts.py tests/fixtures "$DIR/accounts" "$(solana-keygen pubkey "$DIR/faucet.json")"
# Loaded at the declared ID, so it does not matter which keypair cargo build-sbf generated.
VAULT_ID=$(grep -oP 'declare_id!\("\K[^"]+' programs/dlmm-vault/src/lib.rs)
exec solana-test-validator --reset --quiet --ledger "$DIR/ledger" \
  --bpf-program LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo tests/fixtures/lb_clmm.so \
  --bpf-program "$VAULT_ID" target/deploy/dlmm_vault.so \
  --account-dir "$DIR/accounts"
