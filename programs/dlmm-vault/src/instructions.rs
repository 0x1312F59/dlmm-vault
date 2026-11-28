use anchor_lang::prelude::*;
use anchor_spl::{
    token::Token,
    token_interface::{self, Burn, Mint, MintTo, TokenAccount, TokenInterface, TransferChecked},
};

use crate::{
    dlmm::{self, BinArray, Pair, Position, MAX_POSITION_WIDTH},
    error::VaultError,
    lb_clmm,
    math::{self, bps_to_release},
    meteora::*,
    state::*,
};

// ---------------------------------------------------------------------------------------------
// Events

#[event]
pub struct Deposited {
    pub vault: Pubkey,
    pub user: Pubkey,
    pub amount_x: u64,
    pub amount_y: u64,
    pub shares: u64,
}

#[event]
pub struct Withdrawn {
    pub vault: Pubkey,
    pub user: Pubkey,
    pub amount_x: u64,
    pub amount_y: u64,
    pub shares: u64,
}

#[event]
pub struct Rebalanced {
    pub vault: Pubkey,
    pub position: Pubkey,
    pub lower_bin_id: i32,
    pub width: i32,
    pub active_id: i32,
    pub amount_x: u64,
    pub amount_y: u64,
}

// ---------------------------------------------------------------------------------------------
// initialize_vault

#[derive(Accounts)]
pub struct InitializeVault<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(
        init,
        payer = admin,
        space = 8 + Vault::INIT_SPACE,
        seeds = [VAULT_SEED, lb_pair.key().as_ref()],
        bump,
    )]
    pub vault: Box<Account<'info, Vault>>,
    /// CHECK: owner checked; parsed in the handler.
    #[account(owner = lb_clmm::ID)]
    pub lb_pair: UncheckedAccount<'info>,
    #[account(mint::token_program = token_x_program)]
    pub token_x_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mint::token_program = token_y_program)]
    pub token_y_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(
        init,
        payer = admin,
        seeds = [TOKEN_X_SEED, vault.key().as_ref()],
        bump,
        token::mint = token_x_mint,
        token::authority = vault,
        token::token_program = token_x_program,
    )]
    pub token_x_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(
        init,
        payer = admin,
        seeds = [TOKEN_Y_SEED, vault.key().as_ref()],
        bump,
        token::mint = token_y_mint,
        token::authority = vault,
        token::token_program = token_y_program,
    )]
    pub token_y_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(
        init,
        payer = admin,
        seeds = [SHARE_MINT_SEED, vault.key().as_ref()],
        bump,
        mint::decimals = 9,
        mint::authority = vault,
        mint::token_program = share_token_program,
    )]
    pub share_mint: Box<InterfaceAccount<'info, Mint>>,
    /// Holds [`LOCKED_SHARES`]; no instruction ever moves them.
    #[account(
        init,
        payer = admin,
        seeds = [LOCKED_SHARES_SEED, vault.key().as_ref()],
        bump,
        token::mint = share_mint,
        token::authority = vault,
        token::token_program = share_token_program,
    )]
    pub locked_shares: Box<InterfaceAccount<'info, TokenAccount>>,
    pub token_x_program: Interface<'info, TokenInterface>,
    pub token_y_program: Interface<'info, TokenInterface>,
    pub share_token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

pub fn initialize_vault(ctx: Context<InitializeVault>, config: VaultConfig) -> Result<()> {
    require!(config.validate(), VaultError::InvalidConfig);
    let pair = Pair::parse(&ctx.accounts.lb_pair.try_borrow_data()?)?;
    require_keys_eq!(
        pair.token_x_mint,
        ctx.accounts.token_x_mint.key(),
        VaultError::AccountMismatch
    );
    require_keys_eq!(
        pair.token_y_mint,
        ctx.accounts.token_y_mint.key(),
        VaultError::AccountMismatch
    );

    let vault = &mut ctx.accounts.vault;
    vault.set_inner(Vault {
        admin: ctx.accounts.admin.key(),
        keeper: config.keeper,
        lb_pair: ctx.accounts.lb_pair.key(),
        token_x_mint: pair.token_x_mint,
        token_y_mint: pair.token_y_mint,
        token_x_vault: ctx.accounts.token_x_vault.key(),
        token_y_vault: ctx.accounts.token_y_vault.key(),
        share_mint: ctx.accounts.share_mint.key(),
        position: Pubkey::default(),
        lower_bin_id: 0,
        width: 0,
        max_width: config.max_width,
        rebalance_cooldown: config.rebalance_cooldown,
        last_rebalance_at: 0,
        max_active_bin_slippage: config.max_active_bin_slippage,
        bump: ctx.bumps.vault,
        share_mint_bump: ctx.bumps.share_mint,
        token_x_bump: ctx.bumps.token_x_vault,
        token_y_bump: ctx.bumps.token_y_vault,
    });
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Shared helpers

macro_rules! vault_seeds {
    ($vault:expr) => {
        &[VAULT_SEED, $vault.lb_pair.as_ref(), &[$vault.bump]]
    };
}

/// Checks the optional position account against the vault.
fn check_position(vault: &Vault, position: &Option<UncheckedAccount>) -> Result<()> {
    match position {
        Some(p) => require_keys_eq!(p.key(), vault.position, VaultError::AccountMismatch),
        None => require!(!vault.has_position(), VaultError::AccountMismatch),
    }
    Ok(())
}

/// The tokens the position holds right now (fees excluded), read from the passed bin arrays.
fn position_amounts(
    vault: &Account<Vault>,
    position: &AccountInfo,
    bin_arrays: &[AccountInfo],
) -> Result<(u64, u64, Position)> {
    let pos = Position::parse(&position.try_borrow_data()?)?;
    require_keys_eq!(pos.lb_pair, vault.lb_pair, VaultError::AccountMismatch);
    require_keys_eq!(pos.owner, vault.key(), VaultError::AccountMismatch);
    let arrays: Vec<BinArray> = dlmm::parse_bin_arrays(bin_arrays, &vault.lb_pair)?;
    let (x, y) = dlmm::position_amounts(&pos, &arrays)?;
    Ok((x, y, pos))
}

fn reload_amount(acc: &mut InterfaceAccount<TokenAccount>) -> Result<u64> {
    acc.reload()?;
    Ok(acc.amount)
}

// ---------------------------------------------------------------------------------------------
// deposit / withdraw

#[derive(Accounts)]
pub struct Deposit<'info> {
    pub user: Signer<'info>,
    #[account(seeds = [VAULT_SEED, vault.lb_pair.as_ref()], bump = vault.bump)]
    pub vault: Box<Account<'info, Vault>>,
    pub pool: DlmmPool<'info>,
    /// CHECK: must be `vault.position` when the vault has one.
    #[account(mut)]
    pub position: Option<UncheckedAccount<'info>>,
    #[account(mut, address = vault.token_x_vault)]
    pub token_x_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.token_y_vault)]
    pub token_y_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.share_mint)]
    pub share_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [LOCKED_SHARES_SEED, vault.key().as_ref()], bump)]
    pub locked_shares: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = vault.token_x_mint, token::authority = user)]
    pub user_token_x: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = vault.token_y_mint, token::authority = user)]
    pub user_token_y: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = vault.share_mint)]
    pub user_shares: Box<InterfaceAccount<'info, TokenAccount>>,
    pub share_token_program: Program<'info, Token>,
}

pub fn deposit<'info>(
    ctx: Context<'info, Deposit<'info>>,
    max_x: u64,
    max_y: u64,
    min_shares: u64,
) -> Result<()> {
    let a = ctx.accounts;
    let vault = &a.vault;
    a.pool.check(vault)?;
    check_position(vault, &a.position)?;
    let seeds: &[&[u8]] = vault_seeds!(vault);
    let signer = &[seeds];

    let (pos_x, pos_y) = match &a.position {
        Some(position) => {
            let position = position.to_account_info();
            let vs = VaultCpi {
                pool: &a.pool,
                vault: vault.to_account_info(),
                token_x_vault: a.token_x_vault.to_account_info(),
                token_y_vault: a.token_y_vault.to_account_info(),
                seeds: signer,
            };
            vs.claim_fee(
                &position,
                ctx.remaining_accounts,
                vault.lower_bin_id,
                vault.upper_bin_id(),
            )?;
            let (x, y, _) = position_amounts(vault, &position, ctx.remaining_accounts)?;
            (x, y)
        }
        None => (0, 0),
    };
    let total_x = reload_amount(&mut a.token_x_vault)? + pos_x;
    let total_y = reload_amount(&mut a.token_y_vault)? + pos_y;
    let quote = math::quote_deposit(max_x, max_y, total_x, total_y, a.share_mint.supply)?;
    require!(quote.shares >= min_shares, VaultError::SharesBelowMinimum);

    for (amount, from, to, mint, program) in [
        (
            quote.amount_x,
            &a.user_token_x,
            &a.token_x_vault,
            &a.pool.token_x_mint,
            &a.pool.token_x_program,
        ),
        (
            quote.amount_y,
            &a.user_token_y,
            &a.token_y_vault,
            &a.pool.token_y_mint,
            &a.pool.token_y_program,
        ),
    ] {
        if amount == 0 {
            continue;
        }
        token_interface::transfer_checked(
            CpiContext::new(
                program.key(),
                TransferChecked {
                    from: from.to_account_info(),
                    mint: mint.to_account_info(),
                    to: to.to_account_info(),
                    authority: a.user.to_account_info(),
                },
            ),
            amount,
            mint.decimals,
        )?;
    }
    for (amount, to) in [(quote.shares, &a.user_shares), (quote.locked, &a.locked_shares)] {
        if amount == 0 {
            continue;
        }
        token_interface::mint_to(
            CpiContext::new_with_signer(
                a.share_token_program.key(),
                MintTo {
                    mint: a.share_mint.to_account_info(),
                    to: to.to_account_info(),
                    authority: vault.to_account_info(),
                },
                signer,
            ),
            amount,
        )?;
    }
    emit!(Deposited {
        vault: vault.key(),
        user: a.user.key(),
        amount_x: quote.amount_x,
        amount_y: quote.amount_y,
        shares: quote.shares,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct Withdraw<'info> {
    pub user: Signer<'info>,
    #[account(seeds = [VAULT_SEED, vault.lb_pair.as_ref()], bump = vault.bump)]
    pub vault: Box<Account<'info, Vault>>,
    pub pool: DlmmPool<'info>,
    /// CHECK: must be `vault.position` when the vault has one.
    #[account(mut)]
    pub position: Option<UncheckedAccount<'info>>,
    #[account(mut, address = vault.token_x_vault)]
    pub token_x_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.token_y_vault)]
    pub token_y_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.share_mint)]
    pub share_mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, token::mint = vault.token_x_mint)]
    pub user_token_x: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = vault.token_y_mint)]
    pub user_token_y: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, token::mint = vault.share_mint, token::authority = user)]
    pub user_shares: Box<InterfaceAccount<'info, TokenAccount>>,
    pub share_token_program: Program<'info, Token>,
}

pub fn withdraw<'info>(
    ctx: Context<'info, Withdraw<'info>>,
    shares: u64,
    min_x: u64,
    min_y: u64,
) -> Result<()> {
    require!(shares > 0, VaultError::ZeroShares);
    let a = ctx.accounts;
    let vault = &a.vault;
    a.pool.check(vault)?;
    check_position(vault, &a.position)?;
    let seeds: &[&[u8]] = vault_seeds!(vault);
    let signer = &[seeds];
    let supply = a.share_mint.supply;

    let (mut out_x, mut out_y) = match &a.position {
        Some(position) => {
            let position = position.to_account_info();
            let vs = VaultCpi {
                pool: &a.pool,
                vault: vault.to_account_info(),
                token_x_vault: a.token_x_vault.to_account_info(),
                token_y_vault: a.token_y_vault.to_account_info(),
                seeds: signer,
            };
            let (lower, upper) = (vault.lower_bin_id, vault.upper_bin_id());
            vs.claim_fee(&position, ctx.remaining_accounts, lower, upper)?;
            let (pos_x, pos_y, pos) = position_amounts(vault, &position, ctx.remaining_accounts)?;
            let idle_x = reload_amount(&mut a.token_x_vault)?;
            let idle_y = reload_amount(&mut a.token_y_vault)?;
            let (out_x, out_y) = math::quote_withdraw(shares, idle_x + pos_x, idle_y + pos_y, supply)?;
            // Take what idle tokens cannot cover from the position; any excess stays idle.
            let bps = bps_to_release(out_x.saturating_sub(idle_x), pos_x)
                .max(bps_to_release(out_y.saturating_sub(idle_y), pos_y));
            if bps > 0 && pos.has_liquidity() {
                vs.remove_liquidity(&position, ctx.remaining_accounts, lower, upper, bps)?;
            }
            (out_x, out_y)
        }
        None => {
            let (x, y) = (a.token_x_vault.amount, a.token_y_vault.amount);
            math::quote_withdraw(shares, x, y, supply)?
        }
    };
    // DLMM rounds down per bin; never pay more than the vault now holds.
    out_x = out_x.min(reload_amount(&mut a.token_x_vault)?);
    out_y = out_y.min(reload_amount(&mut a.token_y_vault)?);
    require!(out_x >= min_x && out_y >= min_y, VaultError::AmountBelowMinimum);

    token_interface::burn(
        CpiContext::new(
            a.share_token_program.key(),
            Burn {
                mint: a.share_mint.to_account_info(),
                from: a.user_shares.to_account_info(),
                authority: a.user.to_account_info(),
            },
        ),
        shares,
    )?;
    for (amount, from, to, mint, program) in [
        (
            out_x,
            &a.token_x_vault,
            &a.user_token_x,
            &a.pool.token_x_mint,
            &a.pool.token_x_program,
        ),
        (
            out_y,
            &a.token_y_vault,
            &a.user_token_y,
            &a.pool.token_y_mint,
            &a.pool.token_y_program,
        ),
    ] {
        if amount == 0 {
            continue;
        }
        token_interface::transfer_checked(
            CpiContext::new_with_signer(
                program.key(),
                TransferChecked {
                    from: from.to_account_info(),
                    mint: mint.to_account_info(),
                    to: to.to_account_info(),
                    authority: vault.to_account_info(),
                },
                signer,
            ),
            amount,
            mint.decimals,
        )?;
    }
    emit!(Withdrawn {
        vault: vault.key(),
        user: a.user.key(),
        amount_x: out_x,
        amount_y: out_y,
        shares
    });
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// harvest

#[derive(Accounts)]
pub struct Harvest<'info> {
    #[account(seeds = [VAULT_SEED, vault.lb_pair.as_ref()], bump = vault.bump)]
    pub vault: Box<Account<'info, Vault>>,
    pub pool: DlmmPool<'info>,
    /// CHECK: address checked.
    #[account(mut, address = vault.position @ VaultError::NoPosition)]
    pub position: UncheckedAccount<'info>,
    #[account(mut, address = vault.token_x_vault)]
    pub token_x_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.token_y_vault)]
    pub token_y_vault: Box<InterfaceAccount<'info, TokenAccount>>,
}

pub fn harvest<'info>(ctx: Context<'info, Harvest<'info>>) -> Result<()> {
    let a = ctx.accounts;
    let vault = &a.vault;
    require!(vault.has_position(), VaultError::NoPosition);
    a.pool.check(vault)?;
    let seeds: &[&[u8]] = vault_seeds!(vault);
    let vs = VaultCpi {
        pool: &a.pool,
        vault: vault.to_account_info(),
        token_x_vault: a.token_x_vault.to_account_info(),
        token_y_vault: a.token_y_vault.to_account_info(),
        seeds: &[seeds],
    };
    vs.claim_fee(
        &a.position.to_account_info(),
        ctx.remaining_accounts,
        vault.lower_bin_id,
        vault.upper_bin_id(),
    )
}

// ---------------------------------------------------------------------------------------------
// rebalance / deploy_idle

#[derive(Accounts)]
pub struct Rebalance<'info> {
    #[account(mut, address = vault.keeper @ VaultError::NotKeeper)]
    pub keeper: Signer<'info>,
    #[account(mut, seeds = [VAULT_SEED, vault.lb_pair.as_ref()], bump = vault.bump)]
    pub vault: Box<Account<'info, Vault>>,
    pub pool: DlmmPool<'info>,
    /// CHECK: must be `vault.position` when the vault has one.
    #[account(mut)]
    pub old_position: Option<UncheckedAccount<'info>>,
    /// CHECK: the position PDA DLMM creates; its seeds are checked by DLMM and in the handler.
    #[account(mut)]
    pub new_position: UncheckedAccount<'info>,
    #[account(mut, address = vault.token_x_vault)]
    pub token_x_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.token_y_vault)]
    pub token_y_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

pub fn rebalance<'info>(
    ctx: Context<'info, Rebalance<'info>>,
    lower_bin_id: i32,
    width: i32,
    shape: Shape,
    old_bin_arrays: u8,
) -> Result<()> {
    let a = ctx.accounts;
    let now = Clock::get()?.unix_timestamp;
    {
        let vault = &a.vault;
        require!(
            now >= vault.last_rebalance_at + vault.rebalance_cooldown,
            VaultError::Cooldown
        );
        require!(
            width >= 1 && width <= vault.max_width && width <= MAX_POSITION_WIDTH,
            VaultError::InvalidWidth
        );
        check_position(vault, &a.old_position)?;
    }
    let pair = a.pool.check(&a.vault)?;
    let active = pair.active_id;
    let upper_bin_id = lower_bin_id
        .checked_add(width - 1)
        .ok_or(VaultError::MathOverflow)?;
    require!(
        (lower_bin_id..=upper_bin_id).contains(&active),
        VaultError::ActiveBinOutsideRange
    );
    require_keys_eq!(
        a.new_position.key(),
        dlmm::position_address(&a.vault.lb_pair, &a.vault.key(), lower_bin_id, width),
        VaultError::AccountMismatch
    );
    let split = (old_bin_arrays as usize).min(ctx.remaining_accounts.len());
    let (old_arrays, new_arrays) = ctx.remaining_accounts.split_at(split);

    let vault = &a.vault;
    let seeds: &[&[u8]] = vault_seeds!(vault);
    let signer = &[seeds];
    let vs = VaultCpi {
        pool: &a.pool,
        vault: vault.to_account_info(),
        token_x_vault: a.token_x_vault.to_account_info(),
        token_y_vault: a.token_y_vault.to_account_info(),
        seeds: signer,
    };

    if let Some(old) = &a.old_position {
        let old = old.to_account_info();
        let pos = Position::parse(&old.try_borrow_data()?)?;
        // Rebalancing an in-range position would only realise the keeper's view of the price.
        require!(
            !vault.in_range(active) || !pos.has_liquidity(),
            VaultError::PositionInRange
        );
        let (lower, upper) = (vault.lower_bin_id, vault.upper_bin_id());
        vs.claim_fee(&old, old_arrays, lower, upper)?;
        if pos.has_liquidity() {
            vs.remove_liquidity(&old, old_arrays, lower, upper, 10_000)?;
        }
        vs.close_position(&old, &a.keeper.to_account_info())?;
    }

    let new_position = a.new_position.to_account_info();
    vs.init_position(
        &a.keeper.to_account_info(),
        &new_position,
        &a.system_program.to_account_info(),
        &a.rent.to_account_info(),
        lower_bin_id,
        width,
    )?;
    let amount_x = reload_amount(&mut a.token_x_vault)?;
    let amount_y = reload_amount(&mut a.token_y_vault)?;
    if amount_x > 0 || amount_y > 0 {
        let vs = VaultCpi {
            pool: &a.pool,
            vault: a.vault.to_account_info(),
            token_x_vault: a.token_x_vault.to_account_info(),
            token_y_vault: a.token_y_vault.to_account_info(),
            seeds: signer,
        };
        vs.add_liquidity(
            &new_position,
            new_arrays,
            amount_x,
            amount_y,
            active,
            a.vault.max_active_bin_slippage,
            lower_bin_id,
            upper_bin_id,
            shape,
        )?;
    }

    let vault_key = a.vault.key();
    let vault = &mut a.vault;
    vault.position = new_position.key();
    vault.lower_bin_id = lower_bin_id;
    vault.width = width;
    vault.last_rebalance_at = now;
    emit!(Rebalanced {
        vault: vault_key,
        position: new_position.key(),
        lower_bin_id,
        width,
        active_id: active,
        amount_x,
        amount_y,
    });
    Ok(())
}

#[derive(Accounts)]
pub struct DeployIdle<'info> {
    #[account(address = vault.keeper @ VaultError::NotKeeper)]
    pub keeper: Signer<'info>,
    #[account(seeds = [VAULT_SEED, vault.lb_pair.as_ref()], bump = vault.bump)]
    pub vault: Box<Account<'info, Vault>>,
    pub pool: DlmmPool<'info>,
    /// CHECK: address checked.
    #[account(mut, address = vault.position @ VaultError::NoPosition)]
    pub position: UncheckedAccount<'info>,
    #[account(mut, address = vault.token_x_vault)]
    pub token_x_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, address = vault.token_y_vault)]
    pub token_y_vault: Box<InterfaceAccount<'info, TokenAccount>>,
}

pub fn deploy_idle<'info>(ctx: Context<'info, DeployIdle<'info>>, shape: Shape) -> Result<()> {
    let a = ctx.accounts;
    let vault = &a.vault;
    require!(vault.has_position(), VaultError::NoPosition);
    let pair = a.pool.check(vault)?;
    require!(vault.in_range(pair.active_id), VaultError::ActiveBinOutsideRange);
    let (amount_x, amount_y) = (a.token_x_vault.amount, a.token_y_vault.amount);
    if amount_x == 0 && amount_y == 0 {
        return Ok(());
    }
    let seeds: &[&[u8]] = vault_seeds!(vault);
    let vs = VaultCpi {
        pool: &a.pool,
        vault: vault.to_account_info(),
        token_x_vault: a.token_x_vault.to_account_info(),
        token_y_vault: a.token_y_vault.to_account_info(),
        seeds: &[seeds],
    };
    vs.add_liquidity(
        &a.position.to_account_info(),
        ctx.remaining_accounts,
        amount_x,
        amount_y,
        pair.active_id,
        vault.max_active_bin_slippage,
        vault.lower_bin_id,
        vault.upper_bin_id(),
        shape,
    )
}

// ---------------------------------------------------------------------------------------------
// set_config

#[derive(Accounts)]
pub struct SetConfig<'info> {
    #[account(address = vault.admin @ VaultError::NotAdmin)]
    pub admin: Signer<'info>,
    #[account(mut)]
    pub vault: Box<Account<'info, Vault>>,
}

pub fn set_config(ctx: Context<SetConfig>, config: VaultConfig) -> Result<()> {
    require!(config.validate(), VaultError::InvalidConfig);
    let vault = &mut ctx.accounts.vault;
    vault.keeper = config.keeper;
    vault.max_width = config.max_width;
    vault.rebalance_cooldown = config.rebalance_cooldown;
    vault.max_active_bin_slippage = config.max_active_bin_slippage;
    Ok(())
}
