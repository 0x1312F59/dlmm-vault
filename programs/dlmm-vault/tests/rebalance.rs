//! What the keeper can and cannot do.
mod common;
use common::*;
use dlmm_vault::state::{Shape, VaultConfig};
use solana_signer::Signer;

const SOL: u64 = 1_000_000_000;
const USDC: u64 = 1_000_000;

fn vault_with_position(width: i32) -> Env {
    let mut env = Env::new();
    let alice = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&alice.pubkey(), &mx, 100 * SOL);
    env.fund(&alice.pubkey(), &my, 7_000 * USDC);
    env.deposit(&alice, 100 * SOL, 7_000 * USDC, 0).unwrap();
    env.rebalance_centered(width).unwrap();
    env
}

#[test]
fn only_the_keeper_can_rebalance() {
    let mut env = Env::new();
    let mallory = env.user();
    let active = env.pair_now().active_id;
    assert_err(
        env.rebalance_as(&mallory, active - 5, 11, Shape::Spot),
        "NotKeeper",
    );
    let admin = env.admin.insecure_clone();
    assert_err(env.rebalance_as(&admin, active - 5, 11, Shape::Spot), "NotKeeper");
}

#[test]
fn the_new_range_must_contain_the_active_bin() {
    let mut env = Env::new();
    let active = env.pair_now().active_id;
    assert_err(
        env.rebalance(active + 1, 10, Shape::Spot),
        "ActiveBinOutsideRange",
    );
    assert_err(
        env.rebalance(active - 10, 10, Shape::Spot),
        "ActiveBinOutsideRange",
    );
    // Edges are inside.
    env.rebalance(active, 10, Shape::Spot).unwrap();
}

#[test]
fn width_is_bounded_by_the_config() {
    let mut env = Env::new();
    let active = env.pair_now().active_id;
    assert_err(env.rebalance(active, 0, Shape::Spot), "InvalidWidth");
    assert_err(env.rebalance(active - 35, 71, Shape::Spot), "InvalidWidth");
    let admin = env.admin.insecure_clone();
    let keeper = env.keeper.pubkey();
    env.set_config_as(
        &admin,
        VaultConfig {
            max_width: 20,
            ..config(&keeper)
        },
    )
    .unwrap();
    assert_err(env.rebalance(active - 10, 21, Shape::Spot), "InvalidWidth");
    env.rebalance(active - 10, 20, Shape::Spot).unwrap();
}

#[test]
fn an_in_range_position_cannot_be_churned() {
    let mut env = vault_with_position(21);
    env.advance(3600);
    let active = env.pair_now().active_id;
    assert_err(env.rebalance(active - 3, 7, Shape::Spot), "PositionInRange");
}

#[test]
fn rebalance_waits_for_the_cooldown() {
    let mut env = vault_with_position(5);
    let trader = env.user();
    env.push_price(&trader, -4);
    let active = env.pair_now().active_id;
    assert!(!env.vault_state().in_range(active));
    env.advance(599 - (env.now() - env.vault_state().last_rebalance_at));
    assert_err(env.rebalance(active - 2, 5, Shape::Spot), "Cooldown");
    env.advance(1);
    env.rebalance(active - 2, 5, Shape::Spot).unwrap();
}

#[test]
fn out_of_range_position_is_moved_with_all_funds_and_rent_refunded() {
    let mut env = vault_with_position(11);
    let old = env.vault_state();
    let trader = env.user();
    env.push_price(&trader, 8);
    let active = env.pair_now().active_id;
    assert!(!old.in_range(active), "price did not leave the range");
    // The price rose through the range, so the position sold all its X for Y.
    let (px, py) = env.position_amounts();
    assert_eq!(px, 0, "position above price should hold only Y");
    assert!(py > 0);

    env.advance(600);
    let keeper_lamports = env.svm.get_account(&env.keeper.pubkey()).unwrap().lamports;
    let (hx, hy) = env.holdings();
    let res = env.rebalance(active - 5, 11, Shape::Curve).unwrap();
    println!("rebalance with exit: {} CU", res.compute_units_consumed);

    let v = env.vault_state();
    assert_ne!(v.position, old.position);
    assert!(
        env.svm.get_account(&old.position).is_none_or(|a| a.lamports == 0),
        "old position not closed"
    );
    assert!(v.in_range(active));
    assert_eq!(v.last_rebalance_at, env.now());
    // Everything went back in; idle is rounding dust only.
    assert!(env.balance(&env.token_x_vault) < 100 && env.balance(&env.token_y_vault) < 100);
    // The active bin takes both tokens at its own composition, so DLMM swaps part of the Y
    // into X inside that bin. Value at the active price is what must hold.
    let (nx, ny) = env.holdings();
    let p = env.pair_now();
    let price = (1.0 + p.bin_step as f64 / 10_000.0).powi(p.active_id);
    let (before, after) = (hx as f64 * price + hy as f64, nx as f64 * price + ny as f64);
    println!("holdings ({hx}, {hy}) -> ({nx}, {ny}); value {before:.0} -> {after:.0}");
    assert!(
        (after - before).abs() / before < 0.001,
        "value drift {}",
        (after - before) / before
    );
    // The keeper paid rent for the new position and got the old one back: net about zero.
    let now_lamports = env.svm.get_account(&env.keeper.pubkey()).unwrap().lamports;
    assert!(
        keeper_lamports - now_lamports < 100_000,
        "keeper paid {}",
        keeper_lamports - now_lamports
    );
}

#[test]
fn an_empty_position_can_be_moved_even_in_range() {
    let mut env = Env::new();
    let active = env.pair_now().active_id;
    env.rebalance(active - 2, 5, Shape::Spot).unwrap();
    env.advance(600);
    env.rebalance(active - 3, 7, Shape::Spot).unwrap();
}

#[test]
fn deploy_idle_needs_the_keeper_and_an_in_range_position() {
    let mut env = vault_with_position(5);
    let trader = env.user();
    env.push_price(&trader, -4);
    assert_err(env.deploy_idle(Shape::Spot), "ActiveBinOutsideRange");
}

#[test]
fn admin_can_only_set_bounded_config() {
    let mut env = Env::new();
    let admin = env.admin.insecure_clone();
    let keeper = env.keeper.pubkey();
    let base = config(&keeper);
    for bad in [
        VaultConfig { max_width: 0, ..base },
        VaultConfig {
            max_width: 71,
            ..base
        },
        VaultConfig {
            rebalance_cooldown: -1,
            ..base
        },
        VaultConfig {
            rebalance_cooldown: 7 * 24 * 3600 + 1,
            ..base
        },
        VaultConfig {
            max_active_bin_slippage: 21,
            ..base
        },
    ] {
        assert_err(env.set_config_as(&admin, bad), "InvalidConfig");
    }
    let mallory = env.user();
    assert_err(env.set_config_as(&mallory, base), "NotAdmin");

    let new_keeper = env.user();
    env.set_config_as(
        &admin,
        VaultConfig {
            keeper: new_keeper.pubkey(),
            ..base
        },
    )
    .unwrap();
    assert_eq!(env.vault_state().keeper, new_keeper.pubkey());
}
