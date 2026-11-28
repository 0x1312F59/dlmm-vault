//! Share accounting. Pure functions so they can be fuzzed on the host.

use crate::{dlmm::mul_div_floor, error::VaultError, state::LOCKED_SHARES};
use anchor_lang::prelude::*;

/// What a deposit mints and takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepositQuote {
    /// Shares the depositor receives.
    pub shares: u64,
    /// Shares minted to the locked account (first deposit only).
    pub locked: u64,
    pub amount_x: u64,
    pub amount_y: u64,
}

/// Quotes a deposit of at most `max_x` and `max_y` into a vault holding `total_x`/`total_y`
/// (idle plus position) with `supply` shares outstanding.
///
/// After the first deposit, shares are minted in proportion to the vault's current holdings of
/// *both* tokens, and the amounts taken are rounded up, so a deposit never dilutes existing
/// holders and needs no price.
pub fn quote_deposit(
    max_x: u64,
    max_y: u64,
    total_x: u64,
    total_y: u64,
    supply: u64,
) -> Result<DepositQuote> {
    if supply == 0 {
        let shares = (max_x as u128 + max_y as u128).min(u64::MAX as u128) as u64;
        require!(shares >= 10 * LOCKED_SHARES, VaultError::FirstDepositTooSmall);
        return Ok(DepositQuote {
            shares: shares - LOCKED_SHARES,
            locked: LOCKED_SHARES,
            amount_x: max_x,
            amount_y: max_y,
        });
    }
    require!(total_x > 0 || total_y > 0, VaultError::ZeroShares);
    let mut shares = u128::MAX;
    if total_x > 0 {
        shares = shares.min(mul_div_floor(max_x as u128, supply as u128, total_x as u128)?);
    }
    if total_y > 0 {
        shares = shares.min(mul_div_floor(max_y as u128, supply as u128, total_y as u128)?);
    }
    let shares = u64::try_from(shares).map_err(|_| VaultError::MathOverflow)?;
    require!(shares > 0, VaultError::ZeroShares);
    Ok(DepositQuote {
        shares,
        locked: 0,
        amount_x: mul_div_ceil(shares, total_x, supply)?,
        amount_y: mul_div_ceil(shares, total_y, supply)?,
    })
}

/// The amounts `shares` redeem from holdings of `total_x`/`total_y`, rounded down.
pub fn quote_withdraw(shares: u64, total_x: u64, total_y: u64, supply: u64) -> Result<(u64, u64)> {
    require!(shares <= supply && supply > 0, VaultError::MathOverflow);
    let x = mul_div_floor(shares as u128, total_x as u128, supply as u128)? as u64;
    let y = mul_div_floor(shares as u128, total_y as u128, supply as u128)? as u64;
    Ok((x, y))
}

/// The basis points of the position to remove so it releases at least `needed` out of `held`.
pub fn bps_to_release(needed: u64, held: u64) -> u16 {
    if needed == 0 {
        return 0;
    }
    if needed >= held {
        return 10_000;
    }
    let bps = (needed as u128 * 10_000).div_ceil(held as u128);
    // Rounding inside DLMM is down per bin; one extra basis point covers it.
    (bps + 1).min(10_000) as u16
}

pub fn mul_div_ceil(a: u64, b: u64, c: u64) -> Result<u64> {
    require!(c != 0, VaultError::MathOverflow);
    let v = (a as u128 * b as u128).div_ceil(c as u128);
    u64::try_from(v).map_err(|_| VaultError::MathOverflow.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn holdings() -> impl Strategy<Value = (u64, u64, u64)> {
        // (total_x, total_y, supply) of a vault that has had its first deposit.
        (0u64..1 << 60, 0u64..1 << 60, LOCKED_SHARES..1 << 62)
            .prop_filter("vault holds something", |(x, y, _)| *x > 0 || *y > 0)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20_000))]

        /// A deposit never takes more than offered and never lowers tokens per share.
        #[test]
        fn deposit_never_dilutes((tx, ty, s) in holdings(), max_x in 0u64..1 << 60, max_y in 0u64..1 << 60) {
            if let Ok(q) = quote_deposit(max_x, max_y, tx, ty, s) {
                prop_assert!(q.amount_x <= max_x && q.amount_y <= max_y);
                prop_assert!(q.shares > 0 && q.locked == 0);
                let (s, ns) = (s as u128, s as u128 + q.shares as u128);
                prop_assert!((tx as u128 + q.amount_x as u128) * s >= tx as u128 * ns);
                prop_assert!((ty as u128 + q.amount_y as u128) * s >= ty as u128 * ns);
            }
        }

        /// Depositing then immediately withdrawing the same shares never returns more.
        #[test]
        fn round_trip_never_profits((tx, ty, s) in holdings(), max_x in 0u64..1 << 60, max_y in 0u64..1 << 60) {
            if let Ok(q) = quote_deposit(max_x, max_y, tx, ty, s) {
                // A supply past u64::MAX is refused by the token program's mint_to.
                let Some(ns) = s.checked_add(q.shares) else { return Ok(()) };
                let (nx, ny) = (tx + q.amount_x, ty + q.amount_y);
                let (ox, oy) = quote_withdraw(q.shares, nx, ny, ns).unwrap();
                prop_assert!(ox <= q.amount_x && oy <= q.amount_y);
            }
        }

        /// A withdrawal never pays more than the shares' part and never lowers tokens per share.
        #[test]
        fn withdraw_never_overpays((tx, ty, s) in holdings(), part in 0u64..=u64::MAX) {
            let shares = part % (s - LOCKED_SHARES + 1);
            let (ox, oy) = quote_withdraw(shares, tx, ty, s).unwrap();
            prop_assert!(ox as u128 * s as u128 <= shares as u128 * tx as u128);
            prop_assert!(oy as u128 * s as u128 <= shares as u128 * ty as u128);
            let ns = (s - shares) as u128;
            prop_assert!((tx - ox) as u128 * s as u128 >= tx as u128 * ns);
            prop_assert!((ty - oy) as u128 * s as u128 >= ty as u128 * ns);
        }

        /// Removing the returned basis points releases at least what is needed.
        #[test]
        fn bps_cover_the_need(held in 1u64..1 << 62, needed in 0u64..1 << 62) {
            let bps = bps_to_release(needed, held) as u128;
            prop_assert!(bps <= 10_000);
            if needed < held {
                prop_assert!(held as u128 * bps / 10_000 >= needed as u128);
            } else {
                prop_assert_eq!(bps, 10_000);
            }
        }
    }

    #[test]
    fn first_deposit_locks_shares() {
        let q = quote_deposit(7_000, 3_000, 0, 0, 0).unwrap();
        assert_eq!(
            (q.shares, q.locked, q.amount_x, q.amount_y),
            (9_000, 1_000, 7_000, 3_000)
        );
        assert!(quote_deposit(9_999, 0, 0, 0, 0).is_err());
    }
}
