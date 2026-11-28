//! CPIs into Meteora DLMM, signed by the vault PDA.

use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenInterface};

use crate::{
    dlmm::Pair,
    error::VaultError,
    lb_clmm::{self, cpi, program::LbClmm, types},
    state::{Shape, Vault},
};

pub const MEMO_PROGRAM_ID: Pubkey = pubkey!("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");

/// The pool-side accounts every DLMM liquidity instruction needs.
#[derive(Accounts)]
pub struct DlmmPool<'info> {
    /// CHECK: matched against `vault.lb_pair` in [`DlmmPool::check`]; DLMM validates its content.
    #[account(mut, owner = lb_clmm::ID)]
    pub lb_pair: UncheckedAccount<'info>,
    /// CHECK: optional bitmap extension, validated by DLMM.
    #[account(mut)]
    pub bin_array_bitmap_extension: Option<UncheckedAccount<'info>>,
    /// CHECK: matched against the pool's reserve in [`DlmmPool::check`].
    #[account(mut)]
    pub reserve_x: UncheckedAccount<'info>,
    /// CHECK: matched against the pool's reserve in [`DlmmPool::check`].
    #[account(mut)]
    pub reserve_y: UncheckedAccount<'info>,
    pub token_x_mint: Box<InterfaceAccount<'info, Mint>>,
    pub token_y_mint: Box<InterfaceAccount<'info, Mint>>,
    pub token_x_program: Interface<'info, TokenInterface>,
    pub token_y_program: Interface<'info, TokenInterface>,
    /// CHECK: address checked.
    #[account(address = MEMO_PROGRAM_ID)]
    pub memo_program: UncheckedAccount<'info>,
    /// CHECK: DLMM's event authority PDA, validated by DLMM.
    pub event_authority: UncheckedAccount<'info>,
    pub dlmm_program: Program<'info, LbClmm>,
}

impl<'info> DlmmPool<'info> {
    /// Checks the accounts belong to the vault's pool and returns the parsed pool.
    pub fn check(&self, vault: &Vault) -> Result<Pair> {
        require_keys_eq!(self.lb_pair.key(), vault.lb_pair, VaultError::AccountMismatch);
        let pair = Pair::parse(&self.lb_pair.try_borrow_data()?)?;
        require_keys_eq!(self.reserve_x.key(), pair.reserve_x, VaultError::AccountMismatch);
        require_keys_eq!(self.reserve_y.key(), pair.reserve_y, VaultError::AccountMismatch);
        require_keys_eq!(
            self.token_x_mint.key(),
            vault.token_x_mint,
            VaultError::AccountMismatch
        );
        require_keys_eq!(
            self.token_y_mint.key(),
            vault.token_y_mint,
            VaultError::AccountMismatch
        );
        require_keys_eq!(
            *self.token_x_mint.to_account_info().owner,
            self.token_x_program.key(),
            VaultError::AccountMismatch
        );
        require_keys_eq!(
            *self.token_y_mint.to_account_info().owner,
            self.token_y_program.key(),
            VaultError::AccountMismatch
        );
        Ok(pair)
    }

    fn bitmap(&self) -> Option<AccountInfo<'info>> {
        self.bin_array_bitmap_extension
            .as_ref()
            .map(|a| a.to_account_info())
    }
}

/// Everything a CPI needs besides its arguments.
pub struct VaultCpi<'a, 'info> {
    pub pool: &'a DlmmPool<'info>,
    pub vault: AccountInfo<'info>,
    pub token_x_vault: AccountInfo<'info>,
    pub token_y_vault: AccountInfo<'info>,
    pub seeds: &'a [&'a [&'a [u8]]],
}

fn no_transfer_hooks() -> types::RemainingAccountsInfo {
    types::RemainingAccountsInfo { slices: vec![] }
}

impl<'a, 'info> VaultCpi<'a, 'info> {
    fn program(&self) -> Pubkey {
        self.pool.dlmm_program.key()
    }

    pub fn claim_fee(
        &self,
        position: &AccountInfo<'info>,
        bin_arrays: &[AccountInfo<'info>],
        min_bin_id: i32,
        max_bin_id: i32,
    ) -> Result<()> {
        let p = self.pool;
        let accounts = cpi::accounts::ClaimFee2 {
            lb_pair: p.lb_pair.to_account_info(),
            position: position.clone(),
            sender: self.vault.clone(),
            reserve_x: p.reserve_x.to_account_info(),
            reserve_y: p.reserve_y.to_account_info(),
            user_token_x: self.token_x_vault.clone(),
            user_token_y: self.token_y_vault.clone(),
            token_x_mint: p.token_x_mint.to_account_info(),
            token_y_mint: p.token_y_mint.to_account_info(),
            token_program_x: p.token_x_program.to_account_info(),
            token_program_y: p.token_y_program.to_account_info(),
            memo_program: p.memo_program.to_account_info(),
            event_authority: p.event_authority.to_account_info(),
            program: p.dlmm_program.to_account_info(),
        };
        let ctx = CpiContext::new_with_signer(self.program(), accounts, self.seeds)
            .with_remaining_accounts(bin_arrays.to_vec());
        cpi::claim_fee2(ctx, min_bin_id, max_bin_id, no_transfer_hooks())?;
        Ok(())
    }

    pub fn remove_liquidity(
        &self,
        position: &AccountInfo<'info>,
        bin_arrays: &[AccountInfo<'info>],
        from_bin_id: i32,
        to_bin_id: i32,
        bps: u16,
    ) -> Result<()> {
        let p = self.pool;
        let accounts = cpi::accounts::RemoveLiquidityByRange2 {
            position: position.clone(),
            lb_pair: p.lb_pair.to_account_info(),
            bin_array_bitmap_extension: p.bitmap(),
            user_token_x: self.token_x_vault.clone(),
            user_token_y: self.token_y_vault.clone(),
            reserve_x: p.reserve_x.to_account_info(),
            reserve_y: p.reserve_y.to_account_info(),
            token_x_mint: p.token_x_mint.to_account_info(),
            token_y_mint: p.token_y_mint.to_account_info(),
            sender: self.vault.clone(),
            token_x_program: p.token_x_program.to_account_info(),
            token_y_program: p.token_y_program.to_account_info(),
            memo_program: p.memo_program.to_account_info(),
            event_authority: p.event_authority.to_account_info(),
            program: p.dlmm_program.to_account_info(),
        };
        let ctx = CpiContext::new_with_signer(self.program(), accounts, self.seeds)
            .with_remaining_accounts(bin_arrays.to_vec());
        cpi::remove_liquidity_by_range2(ctx, from_bin_id, to_bin_id, bps, no_transfer_hooks())?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_liquidity(
        &self,
        position: &AccountInfo<'info>,
        bin_arrays: &[AccountInfo<'info>],
        amount_x: u64,
        amount_y: u64,
        active_id: i32,
        max_active_bin_slippage: i32,
        min_bin_id: i32,
        max_bin_id: i32,
        shape: Shape,
    ) -> Result<()> {
        let p = self.pool;
        let accounts = cpi::accounts::AddLiquidityByStrategy2 {
            position: position.clone(),
            lb_pair: p.lb_pair.to_account_info(),
            bin_array_bitmap_extension: p.bitmap(),
            user_token_x: self.token_x_vault.clone(),
            user_token_y: self.token_y_vault.clone(),
            reserve_x: p.reserve_x.to_account_info(),
            reserve_y: p.reserve_y.to_account_info(),
            token_x_mint: p.token_x_mint.to_account_info(),
            token_y_mint: p.token_y_mint.to_account_info(),
            sender: self.vault.clone(),
            token_x_program: p.token_x_program.to_account_info(),
            token_y_program: p.token_y_program.to_account_info(),
            event_authority: p.event_authority.to_account_info(),
            program: p.dlmm_program.to_account_info(),
        };
        let strategy_type = match shape {
            Shape::Spot => types::StrategyType::SpotImBalanced,
            Shape::Curve => types::StrategyType::CurveImBalanced,
            Shape::BidAsk => types::StrategyType::BidAskImBalanced,
        };
        let params = types::LiquidityParameterByStrategy {
            amount_x,
            amount_y,
            active_id,
            max_active_bin_slippage,
            strategy_parameters: types::StrategyParameters {
                min_bin_id,
                max_bin_id,
                strategy_type,
                parameteres: [0; 64],
            },
        };
        let ctx = CpiContext::new_with_signer(self.program(), accounts, self.seeds)
            .with_remaining_accounts(bin_arrays.to_vec());
        cpi::add_liquidity_by_strategy2(ctx, params, no_transfer_hooks())?;
        Ok(())
    }

    /// Opens a position PDA with the vault as both its base and its owner.
    pub fn init_position(
        &self,
        payer: &AccountInfo<'info>,
        position: &AccountInfo<'info>,
        system_program: &AccountInfo<'info>,
        rent: &AccountInfo<'info>,
        lower_bin_id: i32,
        width: i32,
    ) -> Result<()> {
        let p = self.pool;
        let accounts = cpi::accounts::InitializePositionPda {
            payer: payer.clone(),
            base: self.vault.clone(),
            position: position.clone(),
            lb_pair: p.lb_pair.to_account_info(),
            owner: self.vault.clone(),
            system_program: system_program.clone(),
            rent: rent.clone(),
            event_authority: p.event_authority.to_account_info(),
            program: p.dlmm_program.to_account_info(),
        };
        let ctx = CpiContext::new_with_signer(self.program(), accounts, self.seeds);
        cpi::initialize_position_pda(ctx, lower_bin_id, width)?;
        Ok(())
    }

    pub fn close_position(
        &self,
        position: &AccountInfo<'info>,
        rent_receiver: &AccountInfo<'info>,
    ) -> Result<()> {
        let p = self.pool;
        let accounts = cpi::accounts::ClosePosition2 {
            position: position.clone(),
            sender: self.vault.clone(),
            rent_receiver: rent_receiver.clone(),
            event_authority: p.event_authority.to_account_info(),
            program: p.dlmm_program.to_account_info(),
        };
        let ctx = CpiContext::new_with_signer(self.program(), accounts, self.seeds);
        cpi::close_position2(ctx)?;
        Ok(())
    }
}
