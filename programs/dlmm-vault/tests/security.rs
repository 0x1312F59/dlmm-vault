//! Accounts that try to lie about the vault's holdings, and the first-depositor attack.
mod common;
use common::*;
use solana_address::Address;
use solana_instruction::AccountMeta;
use solana_signer::Signer;

const SOL: u64 = 1_000_000_000;
const USDC: u64 = 1_000_000;

fn vault_with_position() -> Env {
    let mut env = Env::new();
    let alice = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&alice.pubkey(), &mx, 100 * SOL);
    env.fund(&alice.pubkey(), &my, 7_000 * USDC);
    env.deposit(&alice, 100 * SOL, 7_000 * USDC, 0).unwrap();
    env.rebalance_centered(21).unwrap();
    env
}

/// A copy of the position's first bin array at a fresh address, with every bin's reserves
/// multiplied by 1000: if the vault believed it, deposits would mint far too few shares and
/// withdrawals would pay out far too much.
fn inflated_copy(env: &mut Env, owner: Address, lb_pair: Address) -> Address {
    let real = env.position_bin_arrays()[0];
    let mut acc = env.svm.get_account(&real).unwrap();
    acc.data[24..56].copy_from_slice(lb_pair.as_ref());
    for i in 0..70 {
        let at = 56 + i * 144;
        for field in [at, at + 8] {
            let v = u64::from_le_bytes(acc.data[field..field + 8].try_into().unwrap());
            acc.data[field..field + 8].copy_from_slice(&v.saturating_mul(1000).to_le_bytes());
        }
    }
    acc.owner = owner;
    let key = Address::new_unique();
    env.svm.set_account(key, acc).unwrap();
    key
}

/// Replaces the bin array metas (after the fixed accounts) of a vault instruction.
fn swap_bin_arrays(ix: &mut solana_instruction::Instruction, fake: Address) {
    let real = ix.accounts.len() - 1;
    ix.accounts[real] = AccountMeta::new(fake, false);
}

#[test]
fn bin_arrays_from_another_program_are_rejected() {
    let mut env = vault_with_position();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, SOL);
    env.fund(&bob.pubkey(), &my, 100 * USDC);
    let lb_pair = env.lb_pair;
    let fake = inflated_copy(&mut env, Address::new_unique(), lb_pair);
    let mut ix = env.deposit_ix(&bob.pubkey(), SOL, 100 * USDC, 0);
    assert_eq!(env.position_bin_arrays().len(), 1, "test assumes one bin array");
    swap_bin_arrays(&mut ix, fake);
    let bob2 = bob.insecure_clone();
    assert!(env.send(&[ix], &bob2, &[]).is_err());
}

#[test]
fn bin_arrays_of_another_pool_are_rejected() {
    let mut env = vault_with_position();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, SOL);
    env.fund(&bob.pubkey(), &my, 100 * USDC);
    let fake = inflated_copy(&mut env, DLMM, Address::new_unique());
    let mut ix = env.deposit_ix(&bob.pubkey(), SOL, 100 * USDC, 0);
    swap_bin_arrays(&mut ix, fake);
    let bob2 = bob.insecure_clone();
    let res = env.send(&[ix], &bob2, &[]);
    assert!(res.is_err());
}

#[test]
fn a_bin_array_outside_its_pda_is_rejected() {
    // Same pool, owned by DLMM, at an address that is not the bin array PDA. Such an account
    // cannot exist on mainnet (only DLMM writes DLMM-owned accounts), and DLMM's claim_fee
    // accepts it anyway; the vault rejects it by checking the PDA itself.
    let mut env = vault_with_position();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, SOL);
    env.fund(&bob.pubkey(), &my, 100 * USDC);
    let lb_pair = env.lb_pair;
    let fake = inflated_copy(&mut env, DLMM, lb_pair);
    let mut ix = env.deposit_ix(&bob.pubkey(), SOL, 100 * USDC, 0);
    swap_bin_arrays(&mut ix, fake);
    let bob2 = bob.insecure_clone();
    assert_err(env.send(&[ix], &bob2, &[]), "NotABinArray");
    // The withdrawal path makes the same check.
    let mut ix = env.withdraw_ix(&bob.pubkey(), 1, 0, 0);
    swap_bin_arrays(&mut ix, fake);
    let bob3 = bob.insecure_clone();
    assert!(env.send(&[ix], &bob3, &[]).is_err());
}

#[test]
fn a_missing_bin_array_is_rejected() {
    let mut env = vault_with_position();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, SOL);
    env.fund(&bob.pubkey(), &my, 100 * USDC);
    let mut ix = env.deposit_ix(&bob.pubkey(), SOL, 100 * USDC, 0);
    ix.accounts.pop();
    let bob2 = bob.insecure_clone();
    assert!(env.send(&[ix], &bob2, &[]).is_err());
}

#[test]
fn deposit_without_the_position_account_is_rejected() {
    let mut env = vault_with_position();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, SOL);
    env.fund(&bob.pubkey(), &my, 100 * USDC);
    let mut ix = env.deposit_ix(&bob.pubkey(), SOL, 100 * USDC, 0);
    let pos = env.vault_state().position;
    let slot = ix.accounts.iter().position(|m| m.pubkey == pos).unwrap();
    ix.accounts[slot] = AccountMeta::new_readonly(dlmm_vault::ID, false);
    let bob2 = bob.insecure_clone();
    assert_err(env.send(&[ix], &bob2, &[]), "AccountMismatch");
}

#[test]
fn someone_elses_tokens_cannot_be_deposited() {
    let mut env = vault_with_position();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    let victim = env.user();
    env.fund(&victim.pubkey(), &mx, 10 * SOL);
    env.fund(&victim.pubkey(), &my, 1_000 * USDC);
    let mallory = env.user();
    env.fund(&mallory.pubkey(), &mx, 0);
    let mut ix = env.deposit_ix(&mallory.pubkey(), 10 * SOL, 1_000 * USDC, 0);
    let vx = env.token_account(&victim.pubkey(), &mx);
    let vy = env.token_account(&victim.pubkey(), &my);
    let mx_acc = env.token_account(&mallory.pubkey(), &mx);
    let my_acc = env.token_account(&mallory.pubkey(), &my);
    for m in ix.accounts.iter_mut() {
        if m.pubkey == mx_acc {
            m.pubkey = vx;
        } else if m.pubkey == my_acc {
            m.pubkey = vy;
        }
    }
    let m2 = mallory.insecure_clone();
    assert!(env.send(&[ix], &m2, &[]).is_err());
    assert_eq!(env.balance_of(&victim.pubkey(), &mx), 10 * SOL);
}

#[test]
fn first_depositor_cannot_inflate_the_share_price_against_the_next() {
    let mut env = Env::new();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    let attacker = env.user();
    // Smallest allowed first deposit, then a large donation straight into the vault.
    env.fund(&attacker.pubkey(), &mx, 10_000);
    env.fund(&attacker.pubkey(), &my, 0);
    assert_err(env.deposit(&attacker, 9_999, 0, 0), "FirstDepositTooSmall");
    env.deposit(&attacker, 10_000, 0, 0).unwrap();
    let donation = 1_000 * SOL;
    let vx = env.token_x_vault;
    let mut acc = env.svm.get_account(&vx).unwrap();
    let amount = u64::from_le_bytes(acc.data[64..72].try_into().unwrap()) + donation;
    acc.data[64..72].copy_from_slice(&amount.to_le_bytes());
    acc.lamports += donation;
    env.svm.set_account(vx, acc).unwrap();

    // The victim deposits 10 SOL and asks for at least what an honest quote promises.
    let victim = env.user();
    env.fund(&victim.pubkey(), &mx, 10 * SOL);
    env.fund(&victim.pubkey(), &my, 0);
    let (hx, hy) = env.holdings();
    let q = dlmm_vault::math::quote_deposit(10 * SOL, 0, hx, hy, env.share_supply()).unwrap();
    env.deposit(&victim, 10 * SOL, 0, q.shares).unwrap();

    // The victim's loss to rounding is under one share's worth, and a share is worth at most
    // (1000 SOL / 10000 shares) here: the locked shares make the attacker pay for 1/10 of the
    // donation themselves, and the rest of it is a gift to the victim's shares too.
    let shares = env.balance_of(&victim.pubkey(), &env.share_mint.clone());
    let (hx, hy) = env.holdings();
    let (rx, _) = dlmm_vault::math::quote_withdraw(shares, hx, hy, env.share_supply()).unwrap();
    let paid = 10 * SOL - env.balance_of(&victim.pubkey(), &mx);
    let per_share = hx / env.share_supply();
    assert!(
        paid - rx <= per_share + 1,
        "victim lost {} with share worth {per_share}",
        paid - rx
    );
    // And the attacker lost more than they could have taken.
    let a_shares = env.balance_of(&attacker.pubkey(), &env.share_mint.clone());
    let (ax, _) = dlmm_vault::math::quote_withdraw(a_shares, hx, hy, env.share_supply()).unwrap();
    assert!(ax < 10_000 + donation, "attacker profited");
}

#[test]
fn vault_cannot_be_initialised_twice_or_for_a_fake_pool() {
    let mut env = Env::new();
    let keeper = env.keeper.pubkey();
    assert!(env.initialize_vault(config(&keeper)).is_err());

    // An account with LbPair bytes not owned by DLMM.
    let mut env = Env::pool_only();
    let mut acc = env.svm.get_account(&env.lb_pair).unwrap();
    acc.owner = Address::new_unique();
    env.svm.set_account(env.lb_pair, acc).unwrap();
    let keeper = env.keeper.pubkey();
    assert!(env.initialize_vault(config(&keeper)).is_err());
}
