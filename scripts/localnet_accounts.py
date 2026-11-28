#!/usr/bin/env python3
"""Converts tests/fixtures/accounts/*.json into solana-test-validator's --account-dir format.

The Y mint (USDC) gets the faucet key as its mint authority, so the local faucet can mint
test USDC. Nothing else is changed: the pool, its reserves and bins are mainnet's.

    scripts/localnet_accounts.py <fixtures dir> <out dir> <faucet pubkey>
"""
import base64
import json
import pathlib
import sys

ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def b58decode(s: str) -> bytes:
    n = 0
    for c in s:
        n = n * 58 + ALPHABET.index(c)
    raw = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return b"\0" * (len(s) - len(s.lstrip("1"))) + raw


def main():
    fixtures, out, faucet = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3]
    out.mkdir(parents=True, exist_ok=True)
    for old in out.glob("*.json"):
        old.unlink()
    for path in sorted((fixtures / "accounts").glob("*.json")):
        acc = json.loads(path.read_text())
        data = base64.b64decode(acc["data"])
        if path.stem == "mint_y":
            # COption<Pubkey> mint_authority: u32 tag, then the key.
            data = (1).to_bytes(4, "little") + b58decode(faucet).rjust(32, b"\0") + data[36:]
        (out / path.name).write_text(json.dumps({
            "pubkey": acc["pubkey"],
            "account": {
                "lamports": acc["lamports"],
                "data": [base64.b64encode(data).decode(), "base64"],
                "owner": acc["owner"],
                "executable": False,
                "rentEpoch": 0,
                "space": len(data),
            },
        }))
    print(f"{len(list(out.glob('*.json')))} accounts written to {out}")


if __name__ == "__main__":
    main()
