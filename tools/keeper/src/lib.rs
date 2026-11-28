//! The keeper's decision and the instructions it sends.
//!
//! [`plan`] is a pure function of the vault and pool state, so it is unit-tested here and the
//! instructions from [`Builder`] are executed against the real DLMM program in `tests/`.

use anchor_lang::{InstructionData, ToAccountMetas};
use dlmm_vault::{
    dlmm::{self, Pair},
    state::{Shape, Vault},
};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};

pub mod rpc;

pub const TOKEN: Address = Address::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const TOKEN_2022: Address = Address::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
pub const MEMO: Address = Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
pub const SYSVAR_RENT: Address = Address::from_str_const("SysvarRent111111111111111111111111111111111");
pub const COMPUTE_BUDGET: Address = Address::from_str_const("ComputeBudget111111111111111111111111111111");
pub const SYSTEM: Address = Address::from_str_const("11111111111111111111111111111111");

/// How the keeper places liquidity.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    /// Bins in each new position (at most the vault's `max_width`).
    pub width: i32,
    pub shape: Shape,
    /// Idle amounts at or above which an in-range vault deploys them.
    pub min_idle_x: u64,
    pub min_idle_y: u64,
}

/// What the vault looks like to the keeper.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub vault: Vault,
    pub active_id: i32,
    pub now: i64,
    pub idle_x: u64,
    pub idle_y: u64,
    /// Whether the current position holds any liquidity.
    pub position_has_liquidity: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Wait(String),
    /// Move to `width` bins starting at `lower_bin_id`.
    Rebalance {
        lower_bin_id: i32,
        width: i32,
    },
    DeployIdle,
}

pub fn plan(s: &Snapshot, p: &Policy) -> Action {
    let v = &s.vault;
    let width = p.width.clamp(1, v.max_width);
    let idle = s.idle_x > 0 || s.idle_y > 0;
    if !idle && !s.position_has_liquidity {
        return Action::Wait("vault is empty".into());
    }
    if v.in_range(s.active_id) {
        if s.idle_x >= p.min_idle_x.max(1) || s.idle_y >= p.min_idle_y.max(1) {
            return Action::DeployIdle;
        }
        return Action::Wait(format!(
            "active bin {} inside [{}, {}]",
            s.active_id,
            v.lower_bin_id,
            v.upper_bin_id()
        ));
    }
    let ready_at = v.last_rebalance_at + v.rebalance_cooldown;
    if s.now < ready_at {
        return Action::Wait(format!("out of range, cooldown for {} s", ready_at - s.now));
    }
    Action::Rebalance {
        lower_bin_id: s.active_id - (width - 1) / 2,
        width,
    }
}

/// Builds vault instructions for one pool.
pub struct Builder {
    pub vault: Address,
    pub state: Vault,
    pub pair: Pair,
    pub bitmap_extension: Option<Address>,
    pub token_x_program: Address,
    pub token_y_program: Address,
}

impl Builder {
    pub fn vault_address(lb_pair: &Address) -> Address {
        Address::find_program_address(
            &[dlmm_vault::state::VAULT_SEED, lb_pair.as_ref()],
            &dlmm_vault::ID,
        )
        .0
    }

    fn event_authority() -> Address {
        Address::find_program_address(&[b"__event_authority"], &dlmm_vault::lb_clmm::ID).0
    }

    pub fn pool_accounts(&self) -> dlmm_vault::accounts::DlmmPool {
        dlmm_vault::accounts::DlmmPool {
            lb_pair: self.state.lb_pair,
            bin_array_bitmap_extension: self.bitmap_extension,
            reserve_x: self.pair.reserve_x,
            reserve_y: self.pair.reserve_y,
            token_x_mint: self.pair.token_x_mint,
            token_y_mint: self.pair.token_y_mint,
            token_x_program: self.token_x_program,
            token_y_program: self.token_y_program,
            memo_program: MEMO,
            event_authority: Self::event_authority(),
            dlmm_program: dlmm_vault::lb_clmm::ID,
        }
    }

    pub fn bin_arrays(&self, lower: i32, upper: i32) -> Vec<Address> {
        dlmm::bin_array_indexes(lower, upper)
            .into_iter()
            .map(|i| dlmm::bin_array_address(&self.state.lb_pair, i))
            .collect()
    }

    fn position_arrays(&self) -> Vec<Address> {
        if self.state.has_position() {
            self.bin_arrays(self.state.lower_bin_id, self.state.upper_bin_id())
        } else {
            vec![]
        }
    }

    fn ix(accounts: Vec<AccountMeta>, data: Vec<u8>, extra: &[Address]) -> Instruction {
        let mut accounts = accounts;
        accounts.extend(extra.iter().map(|k| AccountMeta::new(*k, false)));
        Instruction {
            program_id: dlmm_vault::ID,
            accounts,
            data,
        }
    }

    /// DLMM's permissionless `initialize_bin_array`, for arrays a new range needs.
    pub fn init_bin_array(&self, funder: &Address, index: i64) -> Instruction {
        let mut data = vec![35, 86, 19, 185, 78, 212, 75, 211];
        data.extend(index.to_le_bytes());
        Instruction {
            program_id: dlmm_vault::lb_clmm::ID,
            accounts: vec![
                AccountMeta::new_readonly(self.state.lb_pair, false),
                AccountMeta::new(dlmm::bin_array_address(&self.state.lb_pair, index), false),
                AccountMeta::new(*funder, true),
                AccountMeta::new_readonly(SYSTEM, false),
            ],
            data,
        }
    }

    pub fn rebalance(&self, keeper: &Address, lower_bin_id: i32, width: i32, shape: Shape) -> Instruction {
        let old = self.position_arrays();
        let new = self.bin_arrays(lower_bin_id, lower_bin_id + width - 1);
        let accounts = dlmm_vault::accounts::Rebalance {
            keeper: *keeper,
            vault: self.vault,
            pool: self.pool_accounts(),
            old_position: self.state.has_position().then_some(self.state.position),
            new_position: dlmm::position_address(&self.state.lb_pair, &self.vault, lower_bin_id, width),
            token_x_vault: self.state.token_x_vault,
            token_y_vault: self.state.token_y_vault,
            system_program: SYSTEM,
            rent: SYSVAR_RENT,
        };
        let data = dlmm_vault::instruction::Rebalance {
            lower_bin_id,
            width,
            shape,
            old_bin_arrays: old.len() as u8,
        }
        .data();
        let extra: Vec<Address> = old.into_iter().chain(new).collect();
        Self::ix(accounts.to_account_metas(None), data, &extra)
    }

    pub fn deploy_idle(&self, keeper: &Address, shape: Shape) -> Instruction {
        let accounts = dlmm_vault::accounts::DeployIdle {
            keeper: *keeper,
            vault: self.vault,
            pool: self.pool_accounts(),
            position: self.state.position,
            token_x_vault: self.state.token_x_vault,
            token_y_vault: self.state.token_y_vault,
        };
        Self::ix(
            accounts.to_account_metas(None),
            dlmm_vault::instruction::DeployIdle { shape }.data(),
            &self.position_arrays(),
        )
    }

    pub fn harvest(&self) -> Instruction {
        let accounts = dlmm_vault::accounts::Harvest {
            vault: self.vault,
            pool: self.pool_accounts(),
            position: self.state.position,
            token_x_vault: self.state.token_x_vault,
            token_y_vault: self.state.token_y_vault,
        };
        Self::ix(
            accounts.to_account_metas(None),
            dlmm_vault::instruction::Harvest {}.data(),
            &self.position_arrays(),
        )
    }
}

/// `SetComputeUnitLimit` and, when non-zero, `SetComputeUnitPrice`.
pub fn compute_budget(units: u32, micro_lamports: u64) -> Vec<Instruction> {
    let mut out = vec![Instruction {
        program_id: COMPUTE_BUDGET,
        accounts: vec![],
        data: [vec![2u8], units.to_le_bytes().to_vec()].concat(),
    }];
    if micro_lamports > 0 {
        out.push(Instruction {
            program_id: COMPUTE_BUDGET,
            accounts: vec![],
            data: [vec![3u8], micro_lamports.to_le_bytes().to_vec()].concat(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(lower: i32, width: i32, last: i64) -> Vault {
        Vault {
            admin: Address::default(),
            keeper: Address::default(),
            lb_pair: Address::default(),
            token_x_mint: Address::default(),
            token_y_mint: Address::default(),
            token_x_vault: Address::default(),
            token_y_vault: Address::default(),
            share_mint: Address::default(),
            position: if width > 0 {
                Address::new_unique()
            } else {
                Address::default()
            },
            lower_bin_id: lower,
            width,
            max_width: 40,
            rebalance_cooldown: 600,
            last_rebalance_at: last,
            max_active_bin_slippage: 3,
            bump: 0,
            share_mint_bump: 0,
            token_x_bump: 0,
            token_y_bump: 0,
        }
    }

    fn snap(v: Vault, active: i32, now: i64, idle: (u64, u64), liq: bool) -> Snapshot {
        Snapshot {
            vault: v,
            active_id: active,
            now,
            idle_x: idle.0,
            idle_y: idle.1,
            position_has_liquidity: liq,
        }
    }

    const P: Policy = Policy {
        width: 21,
        shape: Shape::Spot,
        min_idle_x: 1_000,
        min_idle_y: 1_000,
    };

    #[test]
    fn first_deposit_opens_a_centred_position() {
        let a = plan(&snap(vault(0, 0, 0), 100, 10_000, (5_000, 5_000), false), &P);
        assert_eq!(
            a,
            Action::Rebalance {
                lower_bin_id: 90,
                width: 21
            }
        );
    }

    #[test]
    fn in_range_waits_unless_idle_is_large() {
        let v = vault(90, 21, 0);
        assert!(matches!(
            plan(&snap(v.clone(), 110, 10_000, (999, 999), true), &P),
            Action::Wait(_)
        ));
        assert_eq!(
            plan(&snap(v, 90, 10_000, (1_000, 0), true), &P),
            Action::DeployIdle
        );
    }

    #[test]
    fn out_of_range_waits_for_the_cooldown_then_recentres() {
        let v = vault(90, 21, 1_000);
        assert!(
            matches!(plan(&snap(v.clone(), 111, 1_599, (0, 0), true), &P), Action::Wait(m) if m.contains("cooldown for 1 s"))
        );
        assert_eq!(
            plan(&snap(v.clone(), 111, 1_600, (0, 0), true), &P),
            Action::Rebalance {
                lower_bin_id: 101,
                width: 21
            }
        );
        assert_eq!(
            plan(&snap(v, 89, 1_600, (0, 0), true), &P),
            Action::Rebalance {
                lower_bin_id: 79,
                width: 21
            }
        );
    }

    #[test]
    fn width_is_clamped_to_the_vault_maximum() {
        let p = Policy { width: 70, ..P };
        assert_eq!(
            plan(&snap(vault(0, 0, 0), 0, 10_000, (1, 0), false), &p),
            Action::Rebalance {
                lower_bin_id: -19,
                width: 40
            }
        );
    }

    #[test]
    fn empty_vault_does_nothing() {
        assert!(
            matches!(plan(&snap(vault(0, 0, 0), 0, 0, (0, 0), false), &P), Action::Wait(m) if m == "vault is empty")
        );
    }
}
