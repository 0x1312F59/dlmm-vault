//! Read-only views of Meteora DLMM accounts, and the token amounts a position owns.
//!
//! The accounts are read at fixed byte offsets rather than through generated structs: DLMM is
//! compiled for SBF, where `u128` is 8-byte aligned, so `#[repr(C)]` mirrors built for the host
//! (the keeper, the tests) would lay the fields out differently. The offsets below come from the
//! on-chain IDL (version 0.12.0) and are checked against mainnet accounts in `tests/`.

use anchor_lang::prelude::*;

use crate::error::VaultError;

pub const BIN_ARRAY_SIZE: i32 = 70;
pub const MAX_POSITION_WIDTH: i32 = 70;

pub const LB_PAIR_DISCRIMINATOR: [u8; 8] = [33, 11, 49, 98, 181, 101, 177, 13];
pub const BIN_ARRAY_DISCRIMINATOR: [u8; 8] = [92, 142, 92, 220, 5, 148, 70, 181];
pub const POSITION_V2_DISCRIMINATOR: [u8; 8] = [117, 176, 212, 199, 245, 180, 133, 182];

mod off {
    pub const PAIR_ACTIVE_ID: usize = 76;
    pub const PAIR_BIN_STEP: usize = 80;
    pub const PAIR_MINT_X: usize = 88;
    pub const PAIR_MINT_Y: usize = 120;
    pub const PAIR_RESERVE_X: usize = 152;
    pub const PAIR_RESERVE_Y: usize = 184;
    pub const PAIR_ORACLE: usize = 552;
    pub const PAIR_LEN: usize = 904;

    pub const ARRAY_INDEX: usize = 8;
    pub const ARRAY_LB_PAIR: usize = 24;
    pub const ARRAY_BINS: usize = 56;
    pub const BIN_LEN: usize = 144;
    pub const BIN_AMOUNT_X: usize = 0;
    pub const BIN_AMOUNT_Y: usize = 8;
    pub const BIN_LIQUIDITY_SUPPLY: usize = 32;
    pub const ARRAY_LEN: usize = ARRAY_BINS + 70 * BIN_LEN;

    pub const POS_LB_PAIR: usize = 8;
    pub const POS_OWNER: usize = 40;
    pub const POS_SHARES: usize = 72;
    pub const POS_LOWER: usize = 7912;
    pub const POS_UPPER: usize = 7916;
    pub const POS_LEN: usize = 8120;
}

fn read<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    data[at..at + N].try_into().unwrap()
}
fn pubkey_at(data: &[u8], at: usize) -> Pubkey {
    Pubkey::new_from_array(read(data, at))
}
fn i32_at(data: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(read(data, at))
}
fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(read(data, at))
}
fn u128_at(data: &[u8], at: usize) -> u128 {
    u128::from_le_bytes(read(data, at))
}

/// The fields of an `LbPair` the vault needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub active_id: i32,
    pub bin_step: u16,
    pub token_x_mint: Pubkey,
    pub token_y_mint: Pubkey,
    pub reserve_x: Pubkey,
    pub reserve_y: Pubkey,
    pub oracle: Pubkey,
}

impl Pair {
    pub fn parse(data: &[u8]) -> Result<Self> {
        require!(
            data.len() >= off::PAIR_LEN && data[..8] == LB_PAIR_DISCRIMINATOR,
            VaultError::NotAnLbPair
        );
        Ok(Self {
            active_id: i32_at(data, off::PAIR_ACTIVE_ID),
            bin_step: u16::from_le_bytes(read(data, off::PAIR_BIN_STEP)),
            token_x_mint: pubkey_at(data, off::PAIR_MINT_X),
            token_y_mint: pubkey_at(data, off::PAIR_MINT_Y),
            reserve_x: pubkey_at(data, off::PAIR_RESERVE_X),
            reserve_y: pubkey_at(data, off::PAIR_RESERVE_Y),
            oracle: pubkey_at(data, off::PAIR_ORACLE),
        })
    }
}

/// A position's per-bin liquidity shares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub lb_pair: Pubkey,
    pub owner: Pubkey,
    pub lower_bin_id: i32,
    pub upper_bin_id: i32,
    /// `shares[i]` is the share of bin `lower_bin_id + i`.
    pub shares: Vec<u128>,
}

impl Position {
    pub fn parse(data: &[u8]) -> Result<Self> {
        require!(
            data.len() >= off::POS_LEN && data[..8] == POSITION_V2_DISCRIMINATOR,
            VaultError::NotAPosition
        );
        let lower = i32_at(data, off::POS_LOWER);
        let upper = i32_at(data, off::POS_UPPER);
        let width = upper - lower + 1;
        require!(
            (1..=MAX_POSITION_WIDTH).contains(&width),
            VaultError::NotAPosition
        );
        let shares = (0..width as usize)
            .map(|i| u128_at(data, off::POS_SHARES + 16 * i))
            .collect();
        Ok(Self {
            lb_pair: pubkey_at(data, off::POS_LB_PAIR),
            owner: pubkey_at(data, off::POS_OWNER),
            lower_bin_id: lower,
            upper_bin_id: upper,
            shares,
        })
    }

    pub fn has_liquidity(&self) -> bool {
        self.shares.iter().any(|s| *s > 0)
    }
}

/// The reserves and total liquidity of one bin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bin {
    pub amount_x: u64,
    pub amount_y: u64,
    pub liquidity_supply: u128,
}

/// A parsed `BinArray`: 70 consecutive bins starting at `index * 70`.
#[derive(Clone, Debug)]
pub struct BinArray {
    pub index: i64,
    pub lb_pair: Pubkey,
    pub bins: Vec<Bin>,
}

impl BinArray {
    pub fn parse(data: &[u8]) -> Result<Self> {
        require!(
            data.len() >= off::ARRAY_LEN && data[..8] == BIN_ARRAY_DISCRIMINATOR,
            VaultError::NotABinArray
        );
        let bins = (0..BIN_ARRAY_SIZE as usize)
            .map(|i| {
                let at = off::ARRAY_BINS + i * off::BIN_LEN;
                Bin {
                    amount_x: u64_at(data, at + off::BIN_AMOUNT_X),
                    amount_y: u64_at(data, at + off::BIN_AMOUNT_Y),
                    liquidity_supply: u128_at(data, at + off::BIN_LIQUIDITY_SUPPLY),
                }
            })
            .collect();
        Ok(Self {
            index: i64::from_le_bytes(read(data, off::ARRAY_INDEX)),
            lb_pair: pubkey_at(data, off::ARRAY_LB_PAIR),
            bins,
        })
    }

    pub fn lower_bin_id(&self) -> i32 {
        (self.index as i32) * BIN_ARRAY_SIZE
    }
}

/// The index of the bin array holding `bin_id`.
pub fn bin_array_index(bin_id: i32) -> i64 {
    bin_id.div_euclid(BIN_ARRAY_SIZE) as i64
}

/// The bin array indexes a range of bins touches (one or two for a width of at most 70).
pub fn bin_array_indexes(lower_bin_id: i32, upper_bin_id: i32) -> Vec<i64> {
    (bin_array_index(lower_bin_id)..=bin_array_index(upper_bin_id)).collect()
}

pub fn bin_array_address(lb_pair: &Pubkey, index: i64) -> Pubkey {
    Pubkey::find_program_address(
        &[b"bin_array", lb_pair.as_ref(), &index.to_le_bytes()],
        &crate::lb_clmm::ID,
    )
    .0
}

pub fn position_address(lb_pair: &Pubkey, base: &Pubkey, lower_bin_id: i32, width: i32) -> Pubkey {
    Pubkey::find_program_address(
        &[
            b"position",
            lb_pair.as_ref(),
            base.as_ref(),
            &lower_bin_id.to_le_bytes(),
            &width.to_le_bytes(),
        ],
        &crate::lb_clmm::ID,
    )
    .0
}

/// The token amounts a position could withdraw right now, excluding unclaimed fees:
/// for every bin, `share * amount / liquidity_supply`, rounded down as DLMM does.
///
/// `arrays` must hold every bin array the position touches, all of `lb_pair`.
pub fn position_amounts(position: &Position, arrays: &[BinArray]) -> Result<(u64, u64)> {
    let (mut x, mut y) = (0u128, 0u128);
    for (i, share) in position.shares.iter().enumerate() {
        if *share == 0 {
            continue;
        }
        let bin_id = position.lower_bin_id + i as i32;
        let array = arrays
            .iter()
            .find(|a| a.index == bin_array_index(bin_id))
            .ok_or(VaultError::MissingBinArray)?;
        let bin = array.bins[(bin_id - array.lower_bin_id()) as usize];
        if bin.liquidity_supply == 0 {
            continue;
        }
        x += mul_div_floor(*share, bin.amount_x as u128, bin.liquidity_supply)?;
        y += mul_div_floor(*share, bin.amount_y as u128, bin.liquidity_supply)?;
    }
    Ok((
        u64::try_from(x).map_err(|_| VaultError::MathOverflow)?,
        u64::try_from(y).map_err(|_| VaultError::MathOverflow)?,
    ))
}

/// `a * b / c` rounded down, with a 256-bit intermediate product.
pub fn mul_div_floor(a: u128, b: u128, c: u128) -> Result<u128> {
    require!(c != 0, VaultError::MathOverflow);
    let (hi, lo) = mul_wide(a, b);
    div_wide(hi, lo, c).ok_or_else(|| VaultError::MathOverflow.into())
}

fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    let mask = u64::MAX as u128;
    let (a1, a0) = (a >> 64, a & mask);
    let (b1, b0) = (b >> 64, b & mask);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 64) + (p01 & mask) + (p10 & mask);
    let lo = (p00 & mask) | (mid << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    (hi, lo)
}

/// `(hi * 2^128 + lo) / d`, or `None` if the quotient does not fit in 128 bits.
fn div_wide(hi: u128, lo: u128, d: u128) -> Option<u128> {
    if hi == 0 {
        return Some(lo / d);
    }
    if hi >= d {
        return None;
    }
    // Shift-subtract long division; the quotient fits because hi < d.
    let (mut rem, mut q) = (hi, 0u128);
    for i in (0..128).rev() {
        let carry = rem >> 127;
        rem = (rem << 1) | ((lo >> i) & 1);
        q <<= 1;
        if carry == 1 || rem >= d {
            rem = rem.wrapping_sub(d);
            q |= 1;
        }
    }
    Some(q)
}

/// Accounts handed in as `remaining_accounts` that must be bin arrays of `lb_pair`.
pub fn parse_bin_arrays(accounts: &[AccountInfo], lb_pair: &Pubkey) -> Result<Vec<BinArray>> {
    let mut out: Vec<BinArray> = Vec::with_capacity(accounts.len());
    for acc in accounts {
        require_keys_eq!(*acc.owner, crate::lb_clmm::ID, VaultError::NotABinArray);
        let array = BinArray::parse(&acc.try_borrow_data()?)?;
        require_keys_eq!(array.lb_pair, *lb_pair, VaultError::NotABinArray);
        // Only DLMM can write accounts it owns, but it does not check that a bin array sits at
        // its PDA when claiming fees; checking here keeps the vault's view of its holdings tied
        // to the canonical arrays whatever DLMM does.
        require_keys_eq!(
            *acc.key,
            bin_array_address(lb_pair, array.index),
            VaultError::NotABinArray
        );
        require!(
            out.iter().all(|a| a.index != array.index),
            VaultError::NotABinArray
        );
        out.push(array);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_mul_div_matches_u128_when_it_fits() {
        for (a, b, c) in [
            (7u128, 9u128, 4u128),
            (u64::MAX as u128, 3, 2),
            (1 << 100, 1 << 20, 1 << 30),
        ] {
            assert_eq!(mul_div_floor(a, b, c).unwrap(), a * b / c);
        }
    }

    #[test]
    fn wide_mul_div_handles_256_bit_products() {
        // (2^127) * (2^64) / 2^70 = 2^121
        assert_eq!(mul_div_floor(1 << 127, 1 << 64, 1 << 70).unwrap(), 1 << 121);
        assert_eq!(mul_div_floor(u128::MAX, u128::MAX, u128::MAX).unwrap(), u128::MAX);
        assert!(mul_div_floor(u128::MAX, 2, 1).is_err());
    }

    #[test]
    fn bin_array_index_rounds_toward_negative_infinity() {
        assert_eq!(bin_array_index(0), 0);
        assert_eq!(bin_array_index(69), 0);
        assert_eq!(bin_array_index(-1), -1);
        assert_eq!(bin_array_index(-70), -1);
        assert_eq!(bin_array_index(-71), -2);
        assert_eq!(bin_array_indexes(-6630, -6561), vec![-95, -94]);
    }
}
