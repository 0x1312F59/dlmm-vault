//! Test harness: the vault and the real Meteora DLMM program in LiteSVM, on top of the SOL-USDC
//! pool exactly as it was on mainnet when `cargo run -p fixtures` ran.
// LiteSVM's TransactionResult carries the full metadata in its error; that is the point here.
#![allow(dead_code, clippy::result_large_err)]

use std::{collections::HashMap, path::PathBuf, str::FromStr};

use anchor_lang::{AccountDeserialize, InstructionData, ToAccountMetas};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use dlmm_vault::{
    dlmm::{self, BinArray, Pair, Position},
    state::{
        Shape, Vault, VaultConfig, LOCKED_SHARES_SEED, SHARE_MINT_SEED, TOKEN_X_SEED, TOKEN_Y_SEED,
        VAULT_SEED,
    },
};
use litesvm::{types::TransactionResult, LiteSVM};
use solana_account::Account;
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;

pub type Pubkey = Address;

pub const DLMM: Pubkey = dlmm_vault::lb_clmm::ID;
pub const TOKEN: Pubkey = Address::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const MEMO: Pubkey = Address::from_str_const("MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr");
pub const COMPUTE_BUDGET: Pubkey = Address::from_str_const("ComputeBudget111111111111111111111111111111");
pub const SYSVAR_RENT: Pubkey = Address::from_str_const("SysvarRent111111111111111111111111111111111");

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

pub fn read_fixture(name: &str) -> (Pubkey, Account) {
    let path = fixtures().join(format!("accounts/{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing {path:?}: run `cargo run -p fixtures`"));
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let key = Address::from_str(v["pubkey"].as_str().unwrap()).unwrap();
    let account = Account {
        lamports: v["lamports"].as_u64().unwrap(),
        data: B64.decode(v["data"].as_str().unwrap()).unwrap(),
        owner: Address::from_str(v["owner"].as_str().unwrap()).unwrap(),
        executable: false,
        rent_epoch: 0,
    };
    (key, account)
}

pub fn fixture_bin_array_indexes() -> Vec<i64> {
    let mut out: Vec<i64> = std::fs::read_dir(fixtures().join("accounts"))
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_prefix("bin_array_")?
                .strip_suffix(".json")?
                .parse()
                .ok()
        })
        .collect();
    out.sort();
    out
}

pub const NATIVE_MINT: Pubkey = Address::from_str_const("So11111111111111111111111111111111111111112");
pub const TOKEN_ACCOUNT_RENT: u64 = 2_039_280;

/// An SPL token account. Wrapped-SOL accounts are marked native and hold `amount` in lamports
/// on top of rent, as the token program expects.
pub fn token_account(mint: &Pubkey, owner: &Pubkey, amount: u64) -> Account {
    let mut d = vec![0u8; 165];
    d[0..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1; // initialized
    let mut lamports = TOKEN_ACCOUNT_RENT;
    if *mint == NATIVE_MINT {
        d[109] = 1; // is_native: Some(rent reserve)
        d[113..121].copy_from_slice(&TOKEN_ACCOUNT_RENT.to_le_bytes());
        lamports += amount;
    }
    Account {
        lamports,
        data: d,
        owner: TOKEN,
        executable: false,
        rent_epoch: 0,
    }
}

pub struct Env {
    pub svm: LiteSVM,
    pub admin: Keypair,
    pub keeper: Keypair,
    pub lb_pair: Pubkey,
    pub pair: Pair,
    pub bitmap_extension: Option<Pubkey>,
    pub vault: Pubkey,
    pub share_mint: Pubkey,
    pub token_x_vault: Pubkey,
    pub token_y_vault: Pubkey,
    pub locked_shares: Pubkey,
    pub event_authority: Pubkey,
    /// Token accounts created by [`Env::fund`], per (owner, mint).
    pub token_accounts: HashMap<(Pubkey, Pubkey), Pubkey>,
}

pub fn config(keeper: &Pubkey) -> VaultConfig {
    VaultConfig {
        keeper: *keeper,
        max_width: 70,
        rebalance_cooldown: 600,
        max_active_bin_slippage: 3,
    }
}

impl Env {
    /// The pool and both programs, without a vault.
    pub fn pool_only() -> Self {
        let mut svm = LiteSVM::new().with_log_bytes_limit(Some(100_000));
        svm.add_program_from_file(DLMM, fixtures().join("lb_clmm.so"))
            .expect("tests/fixtures/lb_clmm.so missing: run `cargo run -p fixtures`");
        let vault_so = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/deploy/dlmm_vault.so");
        svm.add_program_from_file(dlmm_vault::ID, &vault_so)
            .expect("target/deploy/dlmm_vault.so missing: run `cargo build-sbf` first");

        let mut lb_pair = Pubkey::default();
        let mut bitmap_extension = None;
        let names = [
            "lb_pair",
            "reserve_x",
            "reserve_y",
            "mint_x",
            "mint_y",
            "oracle",
            "bitmap_extension",
        ];
        for name in names {
            let path = fixtures().join(format!("accounts/{name}.json"));
            if !path.exists() {
                continue;
            }
            let (key, acc) = read_fixture(name);
            match name {
                "lb_pair" => lb_pair = key,
                "bitmap_extension" => bitmap_extension = Some(key),
                _ => {}
            }
            svm.set_account(key, acc).unwrap();
        }
        for i in fixture_bin_array_indexes() {
            let (key, acc) = read_fixture(&format!("bin_array_{i}"));
            svm.set_account(key, acc).unwrap();
        }
        let pair = Pair::parse(&svm.get_account(&lb_pair).unwrap().data).unwrap();

        // Run at the pool's last update time so DLMM's volatility and activation state holds.
        let last_updated = i64::from_le_bytes(
            svm.get_account(&lb_pair).unwrap().data[712..720]
                .try_into()
                .unwrap(),
        );
        let mut clock: solana_clock::Clock = svm.get_sysvar();
        clock.unix_timestamp = last_updated + 1;
        clock.slot = 400_000_000;
        svm.set_sysvar(&clock);

        let vault = Address::find_program_address(&[VAULT_SEED, lb_pair.as_ref()], &dlmm_vault::ID).0;
        let pda = |seed: &[u8]| Address::find_program_address(&[seed, vault.as_ref()], &dlmm_vault::ID).0;
        let admin = Keypair::new();
        let keeper = Keypair::new();
        svm.airdrop(&admin.pubkey(), 100_000_000_000).unwrap();
        svm.airdrop(&keeper.pubkey(), 100_000_000_000).unwrap();
        Self {
            event_authority: Address::find_program_address(&[b"__event_authority"], &DLMM).0,
            share_mint: pda(SHARE_MINT_SEED),
            token_x_vault: pda(TOKEN_X_SEED),
            token_y_vault: pda(TOKEN_Y_SEED),
            locked_shares: pda(LOCKED_SHARES_SEED),
            svm,
            admin,
            keeper,
            lb_pair,
            pair,
            bitmap_extension,
            vault,
            token_accounts: HashMap::new(),
        }
    }

    /// The pool with an initialised vault.
    pub fn new() -> Self {
        let mut env = Self::pool_only();
        let cfg = config(&env.keeper.pubkey());
        env.initialize_vault(cfg).expect("initialize_vault");
        env
    }

    pub fn advance(&mut self, seconds: i64) {
        let mut clock: solana_clock::Clock = self.svm.get_sysvar();
        clock.unix_timestamp += seconds;
        clock.slot += (seconds as u64) * 2 + 1;
        self.svm.set_sysvar(&clock);
        self.svm.expire_blockhash();
    }

    pub fn now(&self) -> i64 {
        self.svm.get_sysvar::<solana_clock::Clock>().unix_timestamp
    }

    // -- accounts ------------------------------------------------------------------------

    pub fn user(&mut self) -> Keypair {
        let k = Keypair::new();
        self.svm.airdrop(&k.pubkey(), 10_000_000_000).unwrap();
        k
    }

    /// Sets `owner`'s token account for `mint` to `amount`, creating it if needed.
    pub fn fund(&mut self, owner: &Pubkey, mint: &Pubkey, amount: u64) -> Pubkey {
        let key = *self
            .token_accounts
            .entry((*owner, *mint))
            .or_insert_with(Address::new_unique);
        self.svm
            .set_account(key, token_account(mint, owner, amount))
            .unwrap();
        key
    }

    pub fn token_account(&mut self, owner: &Pubkey, mint: &Pubkey) -> Pubkey {
        match self.token_accounts.get(&(*owner, *mint)) {
            Some(k) => *k,
            None => self.fund(owner, mint, 0),
        }
    }

    pub fn balance(&self, token_account: &Pubkey) -> u64 {
        let acc = self.svm.get_account(token_account).unwrap();
        u64::from_le_bytes(acc.data[64..72].try_into().unwrap())
    }

    pub fn balance_of(&mut self, owner: &Pubkey, mint: &Pubkey) -> u64 {
        let k = self.token_account(owner, mint);
        self.balance(&k)
    }

    pub fn share_supply(&self) -> u64 {
        let acc = self.svm.get_account(&self.share_mint).unwrap();
        u64::from_le_bytes(acc.data[36..44].try_into().unwrap())
    }

    pub fn vault_state(&self) -> Vault {
        let acc = self.svm.get_account(&self.vault).unwrap();
        Vault::try_deserialize(&mut acc.data.as_slice()).unwrap()
    }

    pub fn pair_now(&self) -> Pair {
        Pair::parse(&self.svm.get_account(&self.lb_pair).unwrap().data).unwrap()
    }

    pub fn bin_array(&self, index: i64) -> Pubkey {
        dlmm::bin_array_address(&self.lb_pair, index)
    }

    pub fn bin_arrays_for(&self, lower: i32, upper: i32) -> Vec<Pubkey> {
        dlmm::bin_array_indexes(lower, upper)
            .into_iter()
            .map(|i| self.bin_array(i))
            .collect()
    }

    /// The vault's current position bin arrays (empty without a position).
    pub fn position_bin_arrays(&self) -> Vec<Pubkey> {
        let v = self.vault_state();
        if v.position == Pubkey::default() {
            return vec![];
        }
        self.bin_arrays_for(v.lower_bin_id, v.upper_bin_id())
    }

    /// Idle tokens plus the position's tokens, computed the way the program does.
    pub fn holdings(&self) -> (u64, u64) {
        let (px, py) = self.position_amounts();
        (
            self.balance(&self.token_x_vault) + px,
            self.balance(&self.token_y_vault) + py,
        )
    }

    pub fn position_amounts(&self) -> (u64, u64) {
        let v = self.vault_state();
        if v.position == Pubkey::default() {
            return (0, 0);
        }
        let pos = Position::parse(&self.svm.get_account(&v.position).unwrap().data).unwrap();
        let arrays: Vec<BinArray> = self
            .position_bin_arrays()
            .iter()
            .map(|k| BinArray::parse(&self.svm.get_account(k).unwrap().data).unwrap())
            .collect();
        dlmm::position_amounts(&pos, &arrays).unwrap()
    }

    // -- transactions --------------------------------------------------------------------

    pub fn send(&mut self, ixs: &[Instruction], payer: &Keypair, signers: &[&Keypair]) -> TransactionResult {
        let mut all = vec![Instruction {
            program_id: COMPUTE_BUDGET,
            accounts: vec![],
            data: [vec![2u8], 1_400_000u32.to_le_bytes().to_vec()].concat(),
        }];
        all.extend_from_slice(ixs);
        let mut keys: Vec<&Keypair> = vec![payer];
        keys.extend(signers.iter().copied().filter(|k| k.pubkey() != payer.pubkey()));
        let tx = Transaction::new_signed_with_payer(
            &all,
            Some(&payer.pubkey()),
            &keys,
            self.svm.latest_blockhash(),
        );
        let res = self.svm.send_transaction(tx);
        self.svm.expire_blockhash();
        res
    }

    pub fn pool_accounts(&self) -> dlmm_vault::accounts::DlmmPool {
        dlmm_vault::accounts::DlmmPool {
            lb_pair: self.lb_pair,
            bin_array_bitmap_extension: self.bitmap_extension,
            reserve_x: self.pair.reserve_x,
            reserve_y: self.pair.reserve_y,
            token_x_mint: self.pair.token_x_mint,
            token_y_mint: self.pair.token_y_mint,
            token_x_program: TOKEN,
            token_y_program: TOKEN,
            memo_program: MEMO,
            event_authority: self.event_authority,
            dlmm_program: DLMM,
        }
    }

    fn ix(&self, accounts: Vec<AccountMeta>, data: Vec<u8>, extra: &[Pubkey]) -> Instruction {
        let mut accounts = accounts;
        accounts.extend(extra.iter().map(|k| AccountMeta::new(*k, false)));
        Instruction {
            program_id: dlmm_vault::ID,
            accounts,
            data,
        }
    }

    fn position_opt(&self) -> Option<Pubkey> {
        let p = self.vault_state().position;
        (p != Pubkey::default()).then_some(p)
    }

    pub fn initialize_vault(&mut self, config: VaultConfig) -> TransactionResult {
        let accounts = dlmm_vault::accounts::InitializeVault {
            admin: self.admin.pubkey(),
            vault: self.vault,
            lb_pair: self.lb_pair,
            token_x_mint: self.pair.token_x_mint,
            token_y_mint: self.pair.token_y_mint,
            token_x_vault: self.token_x_vault,
            token_y_vault: self.token_y_vault,
            share_mint: self.share_mint,
            locked_shares: self.locked_shares,
            token_x_program: TOKEN,
            token_y_program: TOKEN,
            share_token_program: TOKEN,
            system_program: Address::default(),
        };
        let ix = self.ix(
            accounts.to_account_metas(None),
            dlmm_vault::instruction::InitializeVault { config }.data(),
            &[],
        );
        let admin = self.admin.insecure_clone();
        self.send(&[ix], &admin, &[])
    }

    pub fn deposit_ix(&mut self, user: &Pubkey, max_x: u64, max_y: u64, min_shares: u64) -> Instruction {
        let (mx, my) = (self.pair.token_x_mint, self.pair.token_y_mint);
        let accounts = dlmm_vault::accounts::Deposit {
            user: *user,
            vault: self.vault,
            pool: self.pool_accounts(),
            position: self.position_opt(),
            token_x_vault: self.token_x_vault,
            token_y_vault: self.token_y_vault,
            share_mint: self.share_mint,
            locked_shares: self.locked_shares,
            user_token_x: self.token_account(user, &mx),
            user_token_y: self.token_account(user, &my),
            user_shares: self.token_account(user, &self.share_mint.clone()),
            share_token_program: TOKEN,
        };
        let data = dlmm_vault::instruction::Deposit {
            max_x,
            max_y,
            min_shares,
        }
        .data();
        let arrays = self.position_bin_arrays();
        self.ix(accounts.to_account_metas(None), data, &arrays)
    }

    pub fn deposit(&mut self, user: &Keypair, max_x: u64, max_y: u64, min_shares: u64) -> TransactionResult {
        let ix = self.deposit_ix(&user.pubkey(), max_x, max_y, min_shares);
        self.send(&[ix], user, &[])
    }

    pub fn withdraw_ix(&mut self, user: &Pubkey, shares: u64, min_x: u64, min_y: u64) -> Instruction {
        let (mx, my) = (self.pair.token_x_mint, self.pair.token_y_mint);
        let accounts = dlmm_vault::accounts::Withdraw {
            user: *user,
            vault: self.vault,
            pool: self.pool_accounts(),
            position: self.position_opt(),
            token_x_vault: self.token_x_vault,
            token_y_vault: self.token_y_vault,
            share_mint: self.share_mint,
            user_token_x: self.token_account(user, &mx),
            user_token_y: self.token_account(user, &my),
            user_shares: self.token_account(user, &self.share_mint.clone()),
            share_token_program: TOKEN,
        };
        let data = dlmm_vault::instruction::Withdraw { shares, min_x, min_y }.data();
        let arrays = self.position_bin_arrays();
        self.ix(accounts.to_account_metas(None), data, &arrays)
    }

    pub fn withdraw(&mut self, user: &Keypair, shares: u64, min_x: u64, min_y: u64) -> TransactionResult {
        let ix = self.withdraw_ix(&user.pubkey(), shares, min_x, min_y);
        self.send(&[ix], user, &[])
    }

    pub fn harvest(&mut self, payer: &Keypair) -> TransactionResult {
        let accounts = dlmm_vault::accounts::Harvest {
            vault: self.vault,
            pool: self.pool_accounts(),
            position: self.vault_state().position,
            token_x_vault: self.token_x_vault,
            token_y_vault: self.token_y_vault,
        };
        let arrays = self.position_bin_arrays();
        let ix = self.ix(
            accounts.to_account_metas(None),
            dlmm_vault::instruction::Harvest {}.data(),
            &arrays,
        );
        self.send(&[ix], payer, &[])
    }

    pub fn rebalance_as(
        &mut self,
        keeper: &Keypair,
        lower_bin_id: i32,
        width: i32,
        shape: Shape,
    ) -> TransactionResult {
        let old = self.position_bin_arrays();
        let new = self.bin_arrays_for(lower_bin_id, lower_bin_id + width - 1);
        let accounts = dlmm_vault::accounts::Rebalance {
            keeper: keeper.pubkey(),
            vault: self.vault,
            pool: self.pool_accounts(),
            old_position: self.position_opt(),
            new_position: dlmm::position_address(&self.lb_pair, &self.vault, lower_bin_id, width),
            token_x_vault: self.token_x_vault,
            token_y_vault: self.token_y_vault,
            system_program: Address::default(),
            rent: SYSVAR_RENT,
        };
        let data = dlmm_vault::instruction::Rebalance {
            lower_bin_id,
            width,
            shape,
            old_bin_arrays: old.len() as u8,
        }
        .data();
        let extra: Vec<Pubkey> = old.iter().chain(new.iter()).copied().collect();
        let ix = self.ix(accounts.to_account_metas(None), data, &extra);
        self.send(&[ix], keeper, &[])
    }

    pub fn rebalance(&mut self, lower_bin_id: i32, width: i32, shape: Shape) -> TransactionResult {
        let keeper = self.keeper.insecure_clone();
        self.rebalance_as(&keeper, lower_bin_id, width, shape)
    }

    /// Rebalances to `width` bins centred on the active bin.
    pub fn rebalance_centered(&mut self, width: i32) -> TransactionResult {
        let active = self.pair_now().active_id;
        self.rebalance(active - width / 2, width, Shape::Spot)
    }

    pub fn deploy_idle(&mut self, shape: Shape) -> TransactionResult {
        let accounts = dlmm_vault::accounts::DeployIdle {
            keeper: self.keeper.pubkey(),
            vault: self.vault,
            pool: self.pool_accounts(),
            position: self.vault_state().position,
            token_x_vault: self.token_x_vault,
            token_y_vault: self.token_y_vault,
        };
        let arrays = self.position_bin_arrays();
        let ix = self.ix(
            accounts.to_account_metas(None),
            dlmm_vault::instruction::DeployIdle { shape }.data(),
            &arrays,
        );
        let keeper = self.keeper.insecure_clone();
        self.send(&[ix], &keeper, &[])
    }

    pub fn set_config_as(&mut self, admin: &Keypair, config: VaultConfig) -> TransactionResult {
        let accounts = dlmm_vault::accounts::SetConfig {
            admin: admin.pubkey(),
            vault: self.vault,
        };
        let ix = self.ix(
            accounts.to_account_metas(None),
            dlmm_vault::instruction::SetConfig { config }.data(),
            &[],
        );
        self.send(&[ix], admin, &[])
    }

    /// A DLMM swap by `trader` straight against the pool: `x_for_y` sells token X.
    pub fn swap(&mut self, trader: &Keypair, amount_in: u64, x_for_y: bool) -> TransactionResult {
        let (mx, my) = (self.pair.token_x_mint, self.pair.token_y_mint);
        let tx_acc = self.token_account(&trader.pubkey(), &mx);
        let ty_acc = self.token_account(&trader.pubkey(), &my);
        let (user_in, user_out) = if x_for_y {
            (tx_acc, ty_acc)
        } else {
            (ty_acc, tx_acc)
        };
        let mut data = vec![65, 75, 63, 76, 235, 91, 91, 136]; // swap2
        data.extend(amount_in.to_le_bytes());
        data.extend(0u64.to_le_bytes());
        data.extend(0u32.to_le_bytes()); // no transfer-hook slices
        let mut accounts = vec![
            AccountMeta::new(self.lb_pair, false),
            AccountMeta::new(self.bitmap_extension.unwrap_or(DLMM), false),
            AccountMeta::new(self.pair.reserve_x, false),
            AccountMeta::new(self.pair.reserve_y, false),
            AccountMeta::new(user_in, false),
            AccountMeta::new(user_out, false),
            AccountMeta::new_readonly(mx, false),
            AccountMeta::new_readonly(my, false),
            AccountMeta::new(self.pair.oracle, false),
            AccountMeta::new_readonly(DLMM, false), // no host fee account
            AccountMeta::new_readonly(trader.pubkey(), true),
            AccountMeta::new_readonly(TOKEN, false),
            AccountMeta::new_readonly(TOKEN, false),
            AccountMeta::new_readonly(MEMO, false),
            AccountMeta::new_readonly(self.event_authority, false),
            AccountMeta::new_readonly(DLMM, false),
        ];
        // Swaps walk away from the active bin: X sells move it down, Y sells up.
        let active = dlmm::bin_array_index(self.pair_now().active_id);
        let order: Vec<i64> = if x_for_y {
            (active - 2..=active).rev().collect()
        } else {
            (active..=active + 2).collect()
        };
        for i in order
            .into_iter()
            .filter(|i| fixture_bin_array_indexes().contains(i))
        {
            accounts.push(AccountMeta::new(self.bin_array(i), false));
        }
        let ix = Instruction {
            program_id: DLMM,
            accounts,
            data,
        };
        self.send(&[ix], trader, &[])
    }

    /// Swaps until the active bin has moved by at least `bins` (negative: down).
    pub fn push_price(&mut self, trader: &Keypair, bins: i32) {
        let start = self.pair_now().active_id;
        let x_for_y = bins < 0;
        let (mx, my) = (self.pair.token_x_mint, self.pair.token_y_mint);
        self.fund(&trader.pubkey(), &mx, 1_000_000_000_000_000);
        self.fund(&trader.pubkey(), &my, u64::MAX / 4);
        let mut step = if x_for_y {
            50_000_000_000u64
        } else {
            5_000_000_000u64
        };
        for _ in 0..200 {
            if (self.pair_now().active_id - start).abs() >= bins.abs() {
                return;
            }
            self.swap(trader, step, x_for_y).expect("swap");
            step = step.saturating_mul(2);
        }
        panic!("could not move the price by {bins} bins");
    }
}

/// Logs of a failed transaction joined, for assertions on error messages.
pub fn err_logs(res: &TransactionResult) -> String {
    match res {
        Ok(_) => String::from("<ok>"),
        Err(e) => e.meta.logs.join("\n"),
    }
}

pub fn assert_err(res: TransactionResult, needle: &str) {
    let logs = err_logs(&res);
    assert!(
        res.is_err(),
        "expected failure containing {needle:?}, got success"
    );
    assert!(logs.contains(needle), "expected {needle:?} in logs:\n{logs}");
}
