# Design

## Accounts

One vault per DLMM pool. Every account below is a PDA of the vault program, so nobody holds a key
to any of them.

| Account | Seeds | Holds |
|---|---|---|
| `Vault` | `["vault", lb_pair]` | Config, the current position and its range |
| Token X / Y | `["token_x", vault]`, `["token_y", vault]` | Idle tokens: new deposits and claimed fees |
| Share mint | `["shares", vault]` | Mint authority is the vault |
| Locked shares | `["locked", vault]` | 1,000 shares minted on the first deposit, never moved |
| DLMM position | DLMM's `["position", lb_pair, vault, lower_bin_id, width]` | The vault is both the base and the owner |

The vault holds at most one DLMM position of 1 to 70 bins.

## Instructions

| Instruction | Signer | What it does |
|---|---|---|
| `initialize_vault` | admin | Creates the accounts above and sets the config |
| `deposit` | user | Claims pending fees, values the vault, takes both tokens pro-rata, mints shares |
| `withdraw` | user | Claims pending fees, pays the shares' part from idle tokens, removing liquidity from the position for the rest |
| `harvest` | anyone | Claims the position's fees into the vault |
| `rebalance` | keeper | Closes the out-of-range position and opens a new one around the active bin with everything the vault holds |
| `deploy_idle` | keeper | Adds idle tokens to the in-range position |
| `set_config` | admin | Changes the keeper, the maximum width, the cooldown and the bin slippage, within fixed bounds |

## Valuing the vault without a price

The vault never needs a price. It holds `X = idle_x + position_x` and `Y = idle_y + position_y`,
where the position's amounts are read from the pool's bins: for each bin the vault has a share
of, `share * bin_amount / bin_liquidity_supply`, rounded down, which is the same computation DLMM
does when liquidity is removed.

- **Deposits** mint `min(max_x * S / X, max_y * S / Y)` shares and take `ceil(shares * X / S)`
  and `ceil(shares * Y / S)`. The depositor brings both tokens in the vault's current mix, so
  tokens per share never fall for existing holders, whatever the price.
- **Withdrawals** pay `floor(shares * X / S)` and `floor(shares * Y / S)`.
- **Fees are claimed before every deposit and withdrawal**, so pending fees belong to whoever held
  shares while they were earned. Without this, a deposit just before a large claim would take a
  share of fees it did not earn (one of the injected bugs below).

The first deposit sets the mix and mints `amount_x + amount_y` shares, 1,000 of which go to the
locked account. The supply therefore never returns to zero, and a first depositor who donates
tokens to the vault to inflate the share price pays for that inflation themselves.

## What the keeper and the admin can do

Neither can move tokens anywhere: the only transfers out of the vault go to the signer of
`withdraw`, in exchange for burnt shares.

The keeper chooses when and where to open a position, within limits the program enforces:

- the new range must contain the active bin;
- the width must not exceed `max_width` (at most 70);
- an in-range position holding liquidity cannot be rebalanced: moving it would only realise the
  keeper's view of the price, and a malicious keeper could otherwise churn the position;
- two rebalances are at least `rebalance_cooldown` apart (at most a week);
- DLMM rejects the deposit if the active bin moved more than `max_active_bin_slippage` bins
  (at most 20) since the keeper read it.

The admin can only change those four values within the same bounds, including who the keeper is.

### Residual risks

- **Keeper timing.** A keeper can still choose the moment it rebalances an out-of-range position,
  for example right after pushing the price itself. The cooldown and the out-of-range rule bound
  how often, and `max_active_bin_slippage` bounds how far the price may move inside one
  transaction, but holders do trust the keeper not to sandwich its own rebalance.
- **Rounding dust.** Removing liquidity in whole basis points, and DLMM's per-bin floor, leave up
  to one base unit per bin behind on each withdrawal. It stays in the pool's bins, owned by the
  remaining liquidity providers, and the tests allow exactly that much.
- **DLMM itself.** The vault trusts the DLMM program and reads its accounts at fixed offsets
  (`programs/dlmm-vault/src/dlmm.rs`, checked against mainnet accounts by `tests/layout.rs`). A
  DLMM upgrade that changes the layout would need a vault upgrade.
- **Not covered.** Farm rewards (DLMM's `reward_infos`) are not claimed, mints with transfer hooks
  are not supported, and Token-2022 mints are accepted by the account types but not tested.

## Defense in depth on bin arrays

Every bin array passed to `deposit` or `withdraw` is checked to be owned by DLMM, to belong to the
vault's pool, to appear once, and to sit at its PDA. The PDA check is redundant on mainnet, where
only DLMM can write DLMM-owned accounts, but the tests show DLMM's own `claim_fee` accepts a bin
array at a non-canonical address, so the vault does not rely on DLMM for it.
