# dlmm-vault

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Anchor](https://img.shields.io/badge/Anchor-1.2-512da8.svg)](programs/dlmm-vault/Cargo.toml)
[![Solana](https://img.shields.io/badge/Solana-Agave%204.4-14f195.svg)](scripts/localnet.sh)
[![Next.js](https://img.shields.io/badge/Next.js-16-black.svg)](app/package.json)

A vault that provides liquidity to one [Meteora DLMM](https://docs.meteora.ag/) pool for many
depositors. People deposit both tokens and receive shares; a keeper moves the vault's single
position back around the price whenever the price leaves it. The keeper decides when, the
program decides what is allowed, and nobody but a share holder can take tokens out.

![The vault on a local validator: the pool's bins, the vault's range and its own liquidity](docs/images/vault.png)

## Background

A DLMM pool splits liquidity into discrete price bins. Only the bin holding the current price
earns fees, so a position pays only while the price stays inside its range. Once the price
leaves, the position holds a single token and earns nothing until someone moves it. Doing that
by hand is a chore; doing it for many people at once raises three problems:

- **Valuing a deposit.** A shared position holds two tokens in a mix that changes with every
  swap. Pricing a new deposit from the pool's current price lets anyone who can move that price
  for one transaction mint cheap shares.
- **Fees in flight.** Fees accrue in the pool until they are claimed. A deposit made just before
  a claim takes a cut of fees earned before it arrived.
- **Who moves the money.** The operator who rebalances must not be able to withdraw, churn the
  position, or open it somewhere the price is not.

The vault answers each: deposits and withdrawals are pro-rata in *both* tokens, so no price is
needed; pending fees are claimed before every share change; and the keeper's instruction is
fenced in by the program (below).

## How it works

```text
 depositor                      dlmm-vault program                         Meteora DLMM
 ─────────                      ──────────────────                         ────────────
 deposit(max_x, max_y)  ───▶  claim pending fees ──────────────────────▶  claim_fee2
                              value = idle + Σ bins share·amount/supply
                              take both tokens pro-rata, mint shares
 withdraw(shares)       ───▶  claim pending fees ──────────────────────▶  claim_fee2
                              pay from idle; the rest from the position ─▶ remove_liquidity_by_range2

 keeper                 ───▶  rebalance(lower, width)
                              only if the price left the range,
                              the cooldown passed, width ≤ max,
                              the new range contains the active bin
                              close old position, open new one ───────▶  close_position2,
                              with everything the vault holds             initialize_position_pda,
                                                                          add_liquidity_by_strategy2
```

1. **One vault, one pool, one position.** The vault PDA owns its token accounts, its share mint
   and a DLMM position of up to 70 bins, opened as a DLMM position PDA with the vault as both
   base and owner.
2. **Deposits match the vault's mix.** If the vault holds 60% of its value in SOL, a deposit
   brings SOL and USDC in that proportion. Shares are minted on the scarcer side and the amounts
   taken are rounded up, so existing holders never lose tokens per share.
3. **Withdrawals pay both tokens.** Idle tokens go first; whatever they cannot cover is removed
   from the position in whole basis points, the excess staying idle.
4. **The keeper only re-centres.** A rebalance closes an out-of-range position and opens a new one
   around the active bin with everything the vault holds. New deposits and claimed fees wait idle
   until the keeper adds them to the in-range position.

[docs/design.md](docs/design.md) covers the accounts, the share formulas and the trust model.

## Engineering decisions

| Concern | Approach |
|---|---|
| Valuing the vault | No price at all: the vault holds `X` and `Y`, deposits and withdrawals are pro-rata in both, so a manipulated pool price cannot mint cheap shares |
| Reading DLMM accounts | Fixed byte offsets from DLMM's on-chain IDL, not generated structs: DLMM is built for SBF where `u128` is 8-byte aligned, so `repr(C)` mirrors on the host lay out differently. Every offset is checked against mainnet accounts |
| Position value | `share × bin_amount / liquidity_supply` per bin, rounded down exactly as DLMM rounds, with a 256-bit intermediate product |
| Fees earned before a deposit | `claim_fee` runs before every deposit and withdrawal, so pending fees go to whoever held shares while they accrued |
| First-depositor inflation | 1,000 shares minted to a locked account on the first deposit; the supply never returns to zero |
| Keeper powers | Must be the configured keeper; cannot rebalance an in-range position; cooldown between rebalances; width capped; the new range must contain the active bin; DLMM's own active-bin slippage check. No instruction pays the keeper or the admin |
| Fake bin arrays | Bin arrays passed in must be owned by DLMM, belong to this pool, appear once and sit at their PDA. The last check is redundant on mainnet, but the tests showed DLMM's `claim_fee` itself accepts a bin array outside its PDA |
| CPI into an unlicensed program | DLMM's source has no licence, so nothing of it is copied: the CPI client is generated with `declare_program!` from the IDL stored on chain, and the program binary is downloaded by each user from mainnet for tests |
| Anchor CLI | Not needed. Programs build with `cargo build-sbf`; the IDL comes from a 20-line tool on `anchor-lang-idl` |

## Architecture

```text
 ┌────────────────────────────── local validator (or any cluster) ───────────────────────────────┐
 │  dlmm-vault program  ── CPI ──▶  Meteora DLMM program  ◀──  SOL-USDC pool, mainnet state     │
 └──────────▲──────────────────────────────▲───────────────────────────────────▲────────────────┘
            │ deposit / withdraw           │ rebalance / deploy_idle           │ swaps (demo)
     web app (Next.js)                keeper (Rust)                       demo trader (Rust)
```

| Part | What it does |
|---|---|
| [`programs/dlmm-vault`](programs/dlmm-vault) | The Anchor program: share math (`math.rs`), DLMM account readers (`dlmm.rs`), CPIs (`meteora.rs`), instructions |
| [`tools/keeper`](tools/keeper) | The keeper: a pure decision function (`plan`), instruction builders, a small JSON-RPC client; creates missing bin arrays before a rebalance |
| [`tools/keeper/src/bin/demo.rs`](tools/keeper/src/bin/demo.rs) | Local demo: creates and seeds the vault, then trades against the pool so the price wanders |
| [`tools/fixtures`](tools/fixtures) | Downloads the pool, its reserves, bins and oracle, DLMM's binary and its on-chain IDL from mainnet |
| [`tools/idl`](tools/idl) | Builds the vault's IDL without the Anchor CLI |
| [`app`](app) | The web app: the pool's bins with the vault's range and its own liquidity, deposit and withdraw, the vault's holdings, recent activity |

## Running it

Requires Rust, the [Solana CLI](https://docs.anza.xyz/cli/install) (Agave 4.x) and Node 22.

```console
$ git clone https://github.com/0x1312F59/dlmm-vault && cd dlmm-vault
$ cargo run -p fixtures -- --program-only                       # DLMM's binary, from mainnet
$ cargo build-sbf --manifest-path programs/dlmm-vault/Cargo.toml
$ scripts/localnet.sh                                           # terminal 1: local validator
$ cargo run -p keeper --bin demo -- setup                       # terminal 2: vault + first deposit
$ cargo run -p keeper -- --pool 5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6 \
    --keypair target/localnet/keeper.json --width 31            # terminal 2: keeper
$ cargo run -p keeper --bin demo -- trade --every 8             # terminal 3: a trader moving the price
$ cd app && npm install && FAUCET_KEYPAIR=../target/localnet/faucet.json npm run dev   # terminal 4
```

Open http://localhost:3010. The validator loads the SOL-USDC pool exactly as it was on mainnet
when the committed fixtures in `tests/fixtures/accounts` were taken (`cargo run -p fixtures`
without the flag refreshes them to today's state), with one change: the USDC mint's authority is a local key, so the
faucet can mint test USDC.

### Trying it

- **Connect the burner wallet.** On a local validator the page offers a burner wallet kept in the
  browser; *Get test tokens* sends it 20 SOL and 2,000 USDC.
- **Deposit.** Typing an amount of SOL fills in the USDC that matches the vault's mix.
- **Watch the keeper.** The trader walks the price; when it leaves the vault's range, the keeper
  moves the position after the cooldown and the range on the chart follows.
- **Withdraw.** Any share of your position, paid in both tokens, fees included.

The keys in `target/localnet/` and the burner wallet exist only on the local validator and must
never hold real funds.

## Testing

```console
$ cargo run -p fixtures -- --program-only
$ cargo build-sbf --manifest-path programs/dlmm-vault/Cargo.toml
$ cargo test --workspace --release
$ cd app && npm test                      # TypeScript share math and formatting
$ CHROME=/path/to/chrome npm run e2e      # browser, against the running local stack
```

The program tests run the real DLMM binary in [LiteSVM](https://github.com/LiteSVM/litesvm), on
the mainnet pool's accounts, with no mocks.

| Suite | Covers |
|---|---|
| Layout (3) | Every DLMM offset against mainnet accounts: the pool's mints, reserves and oracle, the bin arrays' pool and index, which side of the active bin holds which token, and the position DLMM opens for the vault |
| Lifecycle (10) | The first deposit and its locked shares, rebalancing at unchanged value, pro-rata deposits rounding against the depositor, minimum shares, swap fees reaching holders, partial withdrawals from idle then the position, minimum amounts, deploying idle tokens, permissionless harvest, fees earned before a deposit staying with earlier holders |
| Keeper limits (9) | Only the keeper, the new range around the active bin, the width cap, no churn while in range, the cooldown, a full exit and re-entry when the price leaves the range (value conserved, rent returned), bounded config, admin-only config |
| Security (8) | Bin arrays from another program, another pool, or outside their PDA; a missing bin array; a missing position; depositing someone else's tokens; the first-depositor inflation attack; a vault for a fake pool |
| Share math (8) | Property tests (20,000 cases each): deposits never dilute, a deposit-withdraw round trip never profits, withdrawals never overpay, removal basis points always cover the need; 256-bit `mul_div` |
| Invariants (1) | 64 runs × 100 random actions by three depositors, a trader and the keeper: no token created or destroyed across all accounts, the keeper and admin never hold tokens, locked shares never move, tokens per share never fall on deposit, withdrawal or harvest, everyone can exit at the end. The run counts what actually executed (about 1,600 deposits, 1,000 withdrawals, 1,900 swaps, 200 rebalances and 470 refused ones) |
| Compute (1) | Every instruction under 1M compute units at widths of 1, 11, 41 and 70 bins |
| Keeper (5) | The decision function: first position, waiting in range, deploying idle tokens, the cooldown, the width cap |
| Web (6 + end to end) | Share math and amount parsing in TypeScript; in a browser against the running stack: burner wallet, faucet, deposit, withdraw half |

The suite was checked against thirteen deliberately injected bugs
([`scripts/mutation-check.py`](scripts/mutation-check.py)): rounding a deposit down or a
withdrawal up, minting from the larger side, no locked shares, rounding removal basis points
down, skipping the fee claim before a deposit, burning half the shares, accepting bin arrays
outside their PDA, letting anyone rebalance, allowing in-range churn, no cooldown, ignoring the
width cap, and a range that does not contain the active bin. Each is caught.

Compute units, measured by [`tests/compute.rs`](programs/dlmm-vault/tests/compute.rs) on the
mainnet pool (Solana's per-transaction limit is 1.4M; the test fails above 1M):

| Position width | Open | Deposit | Withdraw 10% | Exit and re-open | Withdraw all |
|---:|---:|---:|---:|---:|---:|
| 1 bin | 76k | 69k | 66k | 145k | 91k |
| 11 bins | 129k | 134k | 131k | 257k | 196k |
| 41 bins | 295k | 152k | 150k | 593k | 517k |
| 70 bins | 462k | 225k | 222k | 919k | 525k |

## Design

The page is built around the pool's bins, the thing a DLMM liquidity provider actually reasons
about. The active price is the one large element, set in Archivo at its widest; next to it, a
single sentence says whether the vault is earning and, if not, when the keeper may act. Below,
the pool's liquidity per bin in steel, the vault's range as a cobalt band, the active bin as an
amber rule, and the vault's own liquidity in a strip of its own scale underneath, since a vault
is usually a sliver of the pool. The deposit form is the only boxed element, because it is the
only place to act.

## Limitations

- **Local demo.** The program has not been deployed to devnet or mainnet.
- **Not audited.** Treat this as reference code.
- **Trust in the keeper's timing.** The keeper cannot take funds, churn the position or open it
  away from the price, but it chooses when to rebalance an out-of-range position. A keeper that
  also trades could time that moment. See [docs/design.md](docs/design.md#residual-risks).
- **One pool type tested.** SPL Token pools. The account types accept Token-2022 mints, but
  transfer hooks are not supported and Token-2022 is untested. DLMM farm rewards are not claimed.
- **Tied to DLMM's layout.** Offsets come from DLMM's IDL 0.12.0; a DLMM upgrade that changes the
  account layout needs a vault upgrade. `tests/layout.rs` fails first if it happens.
- **Wide positions are heavy.** Exiting and re-opening a 70-bin position costs about 0.92M compute
  units, under the 1.4M limit but with less room than narrower ranges; a keeper on a congested
  network will want a priority fee (`--priority-fee`).

## License

[MIT](LICENSE). Meteora DLMM is a separate program by Meteora; this repository contains none of
its code and downloads its binary from mainnet for testing.
