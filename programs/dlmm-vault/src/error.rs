use anchor_lang::prelude::*;

#[error_code]
pub enum VaultError {
    #[msg("account is not a DLMM LbPair")]
    NotAnLbPair,
    #[msg("account is not a DLMM PositionV2")]
    NotAPosition,
    #[msg("account is not a bin array of this pool")]
    NotABinArray,
    #[msg("a bin array the position touches was not passed")]
    MissingBinArray,
    #[msg("arithmetic overflow")]
    MathOverflow,
    #[msg("only the keeper can do this")]
    NotKeeper,
    #[msg("only the admin can do this")]
    NotAdmin,
    #[msg("account does not match the vault or the pool")]
    AccountMismatch,
    #[msg("position width must be between 1 and the vault's maximum")]
    InvalidWidth,
    #[msg("the active bin must lie inside the new range")]
    ActiveBinOutsideRange,
    #[msg("the position is still in range: rebalancing now would only churn")]
    PositionInRange,
    #[msg("the rebalance cooldown has not passed")]
    Cooldown,
    #[msg("the vault has no position")]
    NoPosition,
    #[msg("deposit too small: no shares would be minted")]
    ZeroShares,
    #[msg("fewer shares than the minimum asked for")]
    SharesBelowMinimum,
    #[msg("first deposit too small")]
    FirstDepositTooSmall,
    #[msg("withdrawal below the minimum amounts asked for")]
    AmountBelowMinimum,
    #[msg("strategy type not allowed")]
    StrategyNotAllowed,
    #[msg("config value out of bounds")]
    InvalidConfig,
}
