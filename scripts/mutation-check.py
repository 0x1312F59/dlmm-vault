#!/usr/bin/env python3
"""Injects known bugs into the program one at a time and checks the test suite catches each.

    python3 scripts/mutation-check.py            # all mutants
    python3 scripts/mutation-check.py 3 7        # only mutants 3 and 7

Every mutant edits one source file, rebuilds the SBF program, runs the whole test suite and
restores the file. A mutant "survives" if all tests still pass: that is a gap in the tests.
"""
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SRC = ROOT / "programs/dlmm-vault/src"

MUTANTS = [
    ("deposit rounds the amounts taken down instead of up", "math.rs",
     "amount_x: mul_div_ceil(shares, total_x, supply)?,",
     "amount_x: (shares as u128 * total_x as u128 / supply as u128) as u64,"),
    ("withdrawal rounds the amounts paid up", "math.rs",
     "let x = mul_div_floor(shares as u128, total_x as u128, supply as u128)? as u64;",
     "let x = (shares as u128 * total_x as u128).div_ceil(supply as u128) as u64;"),
    ("shares minted from the larger side instead of the smaller", "math.rs",
     "shares = shares.min(mul_div_floor(max_y as u128, supply as u128, total_y as u128)?);",
     "shares = if shares == u128::MAX { mul_div_floor(max_y as u128, supply as u128, total_y as u128)? } "
     "else { shares.max(mul_div_floor(max_y as u128, supply as u128, total_y as u128)?) };"),
    ("no locked shares on the first deposit", "state.rs",
     "pub const LOCKED_SHARES: u64 = 1_000;", "pub const LOCKED_SHARES: u64 = 0;"),
    ("position removal rounds the basis points down", "math.rs",
     "let bps = (needed as u128 * 10_000).div_ceil(held as u128);\n    // Rounding inside DLMM is down per bin; one extra basis point covers it.\n    (bps + 1).min(10_000) as u16",
     "let bps = (needed as u128 * 10_000) / held as u128;\n    bps.min(10_000) as u16"),
    ("deposit does not claim pending fees first", "instructions.rs",
     "            vs.claim_fee(\n                &position,\n                ctx.remaining_accounts,\n                vault.lower_bin_id,\n                vault.upper_bin_id(),\n            )?;\n            let (x, y, _)",
     "            let (x, y, _)"),
    ("withdrawal burns half the shares", "instructions.rs",
     "            },\n        ),\n        shares,\n    )?;",
     "            },\n        ),\n        shares / 2,\n    )?;"),
    ("bin arrays accepted outside their PDA", "dlmm.rs",
     "        require_keys_eq!(\n            *acc.key,\n            bin_array_address(lb_pair, array.index),\n            VaultError::NotABinArray\n        );\n",
     ""),
    ("anyone can rebalance", "instructions.rs",
     "    #[account(mut, address = vault.keeper @ VaultError::NotKeeper)]\n    pub keeper: Signer<'info>,",
     "    #[account(mut)]\n    pub keeper: Signer<'info>,"),
    ("in-range positions can be churned", "instructions.rs",
     "!vault.in_range(active) || !pos.has_liquidity(),\n            VaultError::PositionInRange",
     "true,\n            VaultError::PositionInRange"),
    ("no rebalance cooldown", "instructions.rs",
     "now >= vault.last_rebalance_at + vault.rebalance_cooldown,\n            VaultError::Cooldown",
     "true,\n            VaultError::Cooldown"),
    ("keeper may exceed the configured width", "instructions.rs",
     "width >= 1 && width <= vault.max_width && width <= MAX_POSITION_WIDTH,",
     "width >= 1 && width <= MAX_POSITION_WIDTH,"),
    ("new range need not contain the active bin", "instructions.rs",
     "(lower_bin_id..=upper_bin_id).contains(&active),\n        VaultError::ActiveBinOutsideRange",
     "true,\n        VaultError::ActiveBinOutsideRange"),
]


def run(cmd):
    return subprocess.run(cmd, cwd=ROOT, shell=True, capture_output=True, text=True)


def main():
    only = {int(a) for a in sys.argv[1:]}
    survived = []
    for n, (what, file, old, new) in enumerate(MUTANTS, 1):
        if only and n not in only:
            continue
        path = SRC / file
        original = path.read_text()
        if original.count(old) != 1:
            print(f"{n:2}. {what}: pattern not found exactly once in {file}")
            survived.append(n)
            continue
        path.write_text(original.replace(old, new))
        try:
            build = run("cargo build-sbf --manifest-path programs/dlmm-vault/Cargo.toml")
            if build.returncode != 0:
                print(f"{n:2}. {what}: does not compile\n{build.stderr[-2000:]}")
                survived.append(n)
                continue
            test = run("cargo test -p dlmm-vault --release --no-fail-fast")
            caught = test.returncode != 0
            failing = sorted({l.split()[1] for l in test.stdout.splitlines()
                              if l.startswith("test ") and l.endswith("FAILED")})
            if caught and not failing:
                print(f"{n:2}. {what}: tests do not compile\n{test.stderr[-1500:]}")
                survived.append(n)
                continue
            print(f"{n:2}. {what}: {'caught by ' + ', '.join(failing) if caught else 'SURVIVED'}")
            if not caught:
                survived.append(n)
        finally:
            path.write_text(original)
    run("cargo build-sbf --manifest-path programs/dlmm-vault/Cargo.toml")
    if survived:
        print(f"survived: {survived}")
        sys.exit(1)
    print("all mutants caught")


if __name__ == "__main__":
    main()
