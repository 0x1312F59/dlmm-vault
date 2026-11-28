//! A share-based vault that provides liquidity to one Meteora DLMM pool.
//!
//! Depositors put in both tokens in proportion to what the vault already holds and receive
//! shares. A keeper moves the vault's single DLMM position back around the active bin when the
//! price leaves its range. Neither the keeper nor the admin can take tokens out: the only
//! instructions that move tokens out of the vault pay share holders.

use anchor_lang::prelude::*;

declare_id!("D7Q3dqKntPzkT6hER6G6TkYqg1fAvFUkKsaExdSyNDKX");
declare_program!(lb_clmm);

pub mod dlmm;
pub mod error;
pub mod instructions;
pub mod math;
pub mod meteora;
pub mod state;

use instructions::*;
use state::{Shape, VaultConfig};

#[program]
pub mod dlmm_vault {
    use super::*;

    /// Creates the vault for one DLMM pool, with its token accounts and share mint.
    pub fn initialize_vault(ctx: Context<InitializeVault>, config: VaultConfig) -> Result<()> {
        instructions::initialize_vault(ctx, config)
    }

    /// Deposits at most `max_x`/`max_y` in proportion to the vault's holdings.
    pub fn deposit<'info>(
        ctx: Context<'info, Deposit<'info>>,
        max_x: u64,
        max_y: u64,
        min_shares: u64,
    ) -> Result<()> {
        instructions::deposit(ctx, max_x, max_y, min_shares)
    }

    /// Burns `shares` for the matching part of the vault's idle tokens and position.
    pub fn withdraw<'info>(
        ctx: Context<'info, Withdraw<'info>>,
        shares: u64,
        min_x: u64,
        min_y: u64,
    ) -> Result<()> {
        instructions::withdraw(ctx, shares, min_x, min_y)
    }

    /// Claims the position's swap fees into the vault (anyone may call it).
    pub fn harvest<'info>(ctx: Context<'info, Harvest<'info>>) -> Result<()> {
        instructions::harvest(ctx)
    }

    /// Keeper: closes the out-of-range position and opens `width` bins from `lower_bin_id`
    /// around the active bin with everything the vault holds. The first
    /// `old_bin_arrays` remaining accounts cover the old position, the rest the new one.
    pub fn rebalance<'info>(
        ctx: Context<'info, Rebalance<'info>>,
        lower_bin_id: i32,
        width: i32,
        shape: Shape,
        old_bin_arrays: u8,
    ) -> Result<()> {
        instructions::rebalance(ctx, lower_bin_id, width, shape, old_bin_arrays)
    }

    /// Keeper: adds idle tokens (new deposits, harvested fees) to the in-range position.
    pub fn deploy_idle<'info>(ctx: Context<'info, DeployIdle<'info>>, shape: Shape) -> Result<()> {
        instructions::deploy_idle(ctx, shape)
    }

    /// Admin: changes the keeper and the bounds it works within.
    pub fn set_config(ctx: Context<SetConfig>, config: VaultConfig) -> Result<()> {
        instructions::set_config(ctx, config)
    }
}
