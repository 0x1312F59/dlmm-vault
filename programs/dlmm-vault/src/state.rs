use anchor_lang::prelude::*;

pub const VAULT_SEED: &[u8] = b"vault";
pub const SHARE_MINT_SEED: &[u8] = b"shares";
pub const TOKEN_X_SEED: &[u8] = b"token_x";
pub const TOKEN_Y_SEED: &[u8] = b"token_y";
pub const LOCKED_SHARES_SEED: &[u8] = b"locked";

/// Shares minted on the first deposit to an account nobody controls, so the share supply never
/// returns to zero and the first depositor cannot inflate the share price against the next one.
pub const LOCKED_SHARES: u64 = 1_000;

/// Upper bounds the admin cannot exceed.
pub const MAX_COOLDOWN_SECONDS: i64 = 7 * 24 * 3600;
pub const MAX_ACTIVE_BIN_SLIPPAGE: i32 = 20;

/// One vault per DLMM pool. The vault PDA owns the idle token accounts and the DLMM position;
/// no instruction moves tokens anywhere except back to share holders.
#[account]
#[derive(InitSpace, Debug, PartialEq, Eq)]
pub struct Vault {
    /// Can change the keeper and the bounds below; cannot move funds.
    pub admin: Pubkey,
    /// Can rebalance the position within the bounds below; cannot move funds.
    pub keeper: Pubkey,
    pub lb_pair: Pubkey,
    pub token_x_mint: Pubkey,
    pub token_y_mint: Pubkey,
    pub token_x_vault: Pubkey,
    pub token_y_vault: Pubkey,
    pub share_mint: Pubkey,
    /// The current DLMM position, or the default key when the vault holds none.
    pub position: Pubkey,
    pub lower_bin_id: i32,
    pub width: i32,
    /// Widest position the keeper may open (at most 70 bins).
    pub max_width: i32,
    /// Minimum seconds between two rebalances.
    pub rebalance_cooldown: i64,
    pub last_rebalance_at: i64,
    /// How far the active bin may move between the keeper's observation and execution.
    pub max_active_bin_slippage: i32,
    pub bump: u8,
    pub share_mint_bump: u8,
    pub token_x_bump: u8,
    pub token_y_bump: u8,
}

impl Vault {
    pub fn has_position(&self) -> bool {
        self.position != Pubkey::default()
    }

    pub fn upper_bin_id(&self) -> i32 {
        self.lower_bin_id + self.width - 1
    }

    pub fn in_range(&self, bin_id: i32) -> bool {
        self.has_position() && (self.lower_bin_id..=self.upper_bin_id()).contains(&bin_id)
    }
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultConfig {
    pub keeper: Pubkey,
    pub max_width: i32,
    pub rebalance_cooldown: i64,
    pub max_active_bin_slippage: i32,
}

impl VaultConfig {
    pub fn validate(&self) -> bool {
        (1..=crate::dlmm::MAX_POSITION_WIDTH).contains(&self.max_width)
            && (0..=MAX_COOLDOWN_SECONDS).contains(&self.rebalance_cooldown)
            && (0..=MAX_ACTIVE_BIN_SLIPPAGE).contains(&self.max_active_bin_slippage)
    }
}

/// How the keeper spreads liquidity over the range; maps to DLMM's imbalanced strategies,
/// which accept any ratio of the two tokens.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Spot,
    Curve,
    BidAsk,
}
