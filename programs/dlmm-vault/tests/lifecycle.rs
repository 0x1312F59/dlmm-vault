//! Deposits, fees and withdrawals against the real DLMM program.
mod common;
use common::*;
use dlmm_vault::{
    math,
    state::{Shape, LOCKED_SHARES},
};
use solana_signer::Signer;

const SOL: u64 = 1_000_000_000;
const USDC: u64 = 1_000_000;

/// Value of (x, y) in USDC units at the pool's active price, from a quote of a small swap.
fn value_in_y(x: u64, y: u64, price: f64) -> f64 {
    x as f64 * price + y as f64
}

/// Price of one X base unit in Y base units, from the active bin.
fn active_price(env: &Env) -> f64 {
    let p = env.pair_now();
    (1.0 + p.bin_step as f64 / 10_000.0).powi(p.active_id)
}

fn funded_vault() -> (Env, solana_keypair::Keypair) {
    let mut env = Env::new();
    let alice = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&alice.pubkey(), &mx, 100 * SOL);
    env.fund(&alice.pubkey(), &my, 10_000 * USDC);
    env.deposit(&alice, 100 * SOL, 7_000 * USDC, 0).unwrap();
    env.rebalance_centered(41).unwrap();
    (env, alice)
}

#[test]
fn first_deposit_locks_shares_and_takes_both_amounts() {
    let mut env = Env::new();
    let alice = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&alice.pubkey(), &mx, 3 * SOL);
    env.fund(&alice.pubkey(), &my, 200 * USDC);
    env.deposit(&alice, 3 * SOL, 200 * USDC, 0).unwrap();

    let shares = env.balance_of(&alice.pubkey(), &env.share_mint.clone());
    // Literal 1,000 rather than the constant, so a change to the constant fails here.
    assert_eq!(shares, 3 * SOL + 200 * USDC - 1_000);
    assert_eq!(env.balance(&env.locked_shares), 1_000);
    assert_eq!(env.balance(&env.token_x_vault), 3 * SOL);
    assert_eq!(env.balance(&env.token_y_vault), 200 * USDC);
    assert_eq!(env.balance_of(&alice.pubkey(), &mx), 0);
}

#[test]
fn rebalance_puts_everything_in_the_position_at_unchanged_value() {
    let mut env = Env::new();
    let alice = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&alice.pubkey(), &mx, 100 * SOL);
    env.fund(&alice.pubkey(), &my, 7_000 * USDC);
    env.deposit(&alice, 100 * SOL, 7_000 * USDC, 0).unwrap();
    let price = active_price(&env);
    let before = value_in_y(100 * SOL, 7_000 * USDC, price);

    let res = env.rebalance_centered(41).unwrap();
    println!("rebalance: {} CU", res.compute_units_consumed);
    let (px, py) = env.position_amounts();
    let (ix, iy) = (env.balance(&env.token_x_vault), env.balance(&env.token_y_vault));
    // Only per-bin rounding dust stays idle.
    assert!(ix < 100 && iy < 100, "idle after rebalance: {ix} {iy}");
    let after = value_in_y(px + ix, py + iy, price);
    // The active bin takes both tokens at its own composition, so the split between X and Y
    // moves, but the value does not (within a fraction of a bin's price step).
    let drift = (after - before).abs() / before;
    assert!(drift < 0.0005, "value drift {drift}");
}

#[test]
fn second_deposit_is_pro_rata_and_rounds_against_the_depositor() {
    let (mut env, _alice) = funded_vault();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, 10 * SOL);
    env.fund(&bob.pubkey(), &my, 10_000 * USDC);

    let (tx, ty) = env.holdings();
    let supply = env.share_supply();
    let quote = math::quote_deposit(10 * SOL, 10_000 * USDC, tx, ty, supply).unwrap();
    env.deposit(&bob, 10 * SOL, 10_000 * USDC, quote.shares).unwrap();

    let got = env.balance_of(&bob.pubkey(), &env.share_mint.clone());
    assert_eq!(got, quote.shares);
    let spent_x = 10 * SOL - env.balance_of(&bob.pubkey(), &mx);
    let spent_y = 10_000 * USDC - env.balance_of(&bob.pubkey(), &my);
    assert_eq!((spent_x, spent_y), (quote.amount_x, quote.amount_y));
    // Bob paid at least a full share of each token: amount * supply >= shares * total.
    assert!(spent_x as u128 * supply as u128 >= got as u128 * tx as u128);
    assert!(spent_y as u128 * supply as u128 >= got as u128 * ty as u128);
    // X is the scarce side, so all of the offered X is spent.
    assert_eq!(spent_x, 10 * SOL);
}

#[test]
fn min_shares_protects_the_depositor() {
    let (mut env, _alice) = funded_vault();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, SOL);
    env.fund(&bob.pubkey(), &my, 1_000 * USDC);
    let (tx, ty) = env.holdings();
    let quote = math::quote_deposit(SOL, 1_000 * USDC, tx, ty, env.share_supply()).unwrap();
    assert_err(
        env.deposit(&bob, SOL, 1_000 * USDC, quote.shares + 1),
        "SharesBelowMinimum",
    );
}

#[test]
fn swap_fees_accrue_to_holders_and_withdrawals_pay_them_out() {
    let (mut env, alice) = funded_vault();
    let trader = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&trader.pubkey(), &mx, 10_000 * SOL);
    env.fund(&trader.pubkey(), &my, 1_000_000 * USDC);
    let price = active_price(&env);
    let (hx, hy) = env.holdings();
    let before = value_in_y(hx, hy, price);

    // Round trips that stay inside the vault's range.
    for _ in 0..10 {
        env.swap(&trader, 200 * SOL, true).unwrap();
        env.advance(5);
        env.swap(&trader, 14_000 * USDC, false).unwrap();
        env.advance(5);
    }
    let v = env.vault_state();
    assert!(v.in_range(env.pair_now().active_id), "swaps left the range");

    let idle_before = (env.balance(&env.token_x_vault), env.balance(&env.token_y_vault));
    env.harvest(&trader).unwrap();
    let idle_after = (env.balance(&env.token_x_vault), env.balance(&env.token_y_vault));
    let fees = (idle_after.0 - idle_before.0, idle_after.1 - idle_before.1);
    assert!(fees.0 > 0 && fees.1 > 0, "no fees claimed: {fees:?}");

    let (hx, hy) = env.holdings();
    let after = value_in_y(hx, hy, active_price(&env));
    assert!(after > before, "vault value did not grow: {before} -> {after}");

    // Alice redeems all her shares: she gets what the off-chain quote says, fees included.
    let shares = env.balance_of(&alice.pubkey(), &env.share_mint.clone());
    let (qx, qy) = math::quote_withdraw(shares, hx, hy, env.share_supply()).unwrap();
    let x0 = env.balance_of(&alice.pubkey(), &mx);
    let y0 = env.balance_of(&alice.pubkey(), &my);
    let res = env.withdraw(&alice, shares, qx, qy).unwrap();
    println!("withdraw all: {} CU", res.compute_units_consumed);
    assert_eq!(env.balance_of(&alice.pubkey(), &mx) - x0, qx);
    assert_eq!(env.balance_of(&alice.pubkey(), &my) - y0, qy);
    assert_eq!(env.share_supply(), LOCKED_SHARES);
    // What is left backs the locked shares and nothing else.
    let (lx, ly) = env.holdings();
    assert!(
        lx < 10_000_000 && ly < 10_000_000,
        "left after full exit: {lx} {ly}"
    );
}

#[test]
fn partial_withdrawal_takes_from_idle_first_then_the_position() {
    let (mut env, alice) = funded_vault();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    let shares = env.balance_of(&alice.pubkey(), &env.share_mint.clone());

    for fraction in [1000u64, 37, 3] {
        let part = shares / fraction;
        let (hx, hy) = env.holdings();
        let (qx, qy) = math::quote_withdraw(part, hx, hy, env.share_supply()).unwrap();
        let x0 = env.balance_of(&alice.pubkey(), &mx);
        let y0 = env.balance_of(&alice.pubkey(), &my);
        env.withdraw(&alice, part, qx, qy).unwrap();
        assert_eq!(env.balance_of(&alice.pubkey(), &mx) - x0, qx, "1/{fraction}");
        assert_eq!(env.balance_of(&alice.pubkey(), &my) - y0, qy, "1/{fraction}");
        // The share value of the remaining holders does not drop. Holdings are measured with
        // DLMM's per-bin floor, so a removal can lower the measurement by up to one base unit
        // per bin; that dust stays in the pool's bins rather than leaving the vault.
        let (nx, ny) = env.holdings();
        let s = env.share_supply() as u128;
        let s0 = s + part as u128;
        let dust = env.vault_state().width as u128;
        assert!((nx as u128 + dust) * s0 >= hx as u128 * s, "X per share fell");
        assert!((ny as u128 + dust) * s0 >= hy as u128 * s, "Y per share fell");
    }
}

#[test]
fn withdrawal_below_minimum_fails_and_moves_nothing() {
    let (mut env, alice) = funded_vault();
    let shares = env.balance_of(&alice.pubkey(), &env.share_mint.clone());
    let (hx, hy) = env.holdings();
    let (qx, qy) = math::quote_withdraw(shares / 2, hx, hy, env.share_supply()).unwrap();
    assert_err(env.withdraw(&alice, shares / 2, qx + 1, qy), "AmountBelowMinimum");
    assert_eq!(env.balance_of(&alice.pubkey(), &env.share_mint.clone()), shares);
}

#[test]
fn deploy_idle_moves_new_deposits_into_the_position() {
    let (mut env, _alice) = funded_vault();
    let bob = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&bob.pubkey(), &mx, 10 * SOL);
    env.fund(&bob.pubkey(), &my, 10_000 * USDC);
    env.deposit(&bob, 10 * SOL, 10_000 * USDC, 0).unwrap();
    let idle = (env.balance(&env.token_x_vault), env.balance(&env.token_y_vault));
    assert!(idle.0 > SOL);
    let (hx, hy) = env.holdings();
    let price = active_price(&env);

    env.deploy_idle(Shape::Spot).unwrap();
    let idle = (env.balance(&env.token_x_vault), env.balance(&env.token_y_vault));
    assert!(idle.0 < 1_000 && idle.1 < 1_000, "idle after deploy: {idle:?}");
    let (nx, ny) = env.holdings();
    let drift = (value_in_y(nx, ny, price) - value_in_y(hx, hy, price)).abs() / value_in_y(hx, hy, price);
    assert!(drift < 0.0005, "value drift {drift}");
}

#[test]
fn anyone_can_harvest_but_fees_only_go_to_the_vault() {
    let (mut env, _alice) = funded_vault();
    let trader = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&trader.pubkey(), &mx, 1_000 * SOL);
    env.swap(&trader, 100 * SOL, true).unwrap();
    let stranger = env.user();
    let x0 = env.balance(&env.token_x_vault);
    env.harvest(&stranger).unwrap();
    assert!(env.balance(&env.token_x_vault) > x0);
    assert_eq!(env.balance_of(&stranger.pubkey(), &mx), 0);
    assert_eq!(env.balance_of(&stranger.pubkey(), &my), 0);
}

#[test]
fn fees_earned_before_a_deposit_stay_with_earlier_holders() {
    let (mut env, _alice) = funded_vault();
    let trader = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&trader.pubkey(), &mx, 10_000 * SOL);
    env.fund(&trader.pubkey(), &my, 1_000_000 * USDC);
    for _ in 0..10 {
        env.swap(&trader, 300 * SOL, true).unwrap();
        env.swap(&trader, 21_000 * USDC, false).unwrap();
    }
    // Fees are sitting unclaimed in the position. Bob deposits, then leaves at once.
    let bob = env.user();
    env.fund(&bob.pubkey(), &mx, 100 * SOL);
    env.fund(&bob.pubkey(), &my, 10_000 * USDC);
    env.deposit(&bob, 100 * SOL, 10_000 * USDC, 0).unwrap();
    let shares = env.balance_of(&bob.pubkey(), &env.share_mint.clone());
    env.withdraw(&bob, shares, 0, 0).unwrap();
    let price = active_price(&env);
    let spent = value_in_y(100 * SOL, 10_000 * USDC, price);
    let back = value_in_y(
        env.balance_of(&bob.pubkey(), &mx),
        env.balance_of(&bob.pubkey(), &my),
        price,
    );
    assert!(
        back <= spent,
        "bob took fees earned before the deposit: {spent} -> {back}"
    );
}
