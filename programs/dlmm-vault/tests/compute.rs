//! Compute units per instruction at different position widths, kept under Solana's 1.4M limit
//! with room to spare. `cargo test --release --test compute -- --nocapture` prints the table.
mod common;
use common::*;
use dlmm_vault::state::Shape;
use solana_signer::Signer;

const SOL: u64 = 1_000_000_000;
const USDC: u64 = 1_000_000;
const BUDGET: u64 = 1_000_000;

#[test]
fn every_instruction_fits_the_compute_budget() {
    println!("width | rebalance (open) | deposit | withdraw 10% | rebalance (exit + open) | withdraw all");
    for width in [1, 11, 41, 70] {
        let mut env = Env::new();
        let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
        let alice = env.user();
        env.fund(&alice.pubkey(), &mx, 100 * SOL);
        env.fund(&alice.pubkey(), &my, 10_000 * USDC);
        env.deposit(&alice, 50 * SOL, 3_500 * USDC, 0).unwrap();
        let active = env.pair_now().active_id;
        let open = env
            .rebalance(active - (width - 1) / 2, width, Shape::Spot)
            .unwrap()
            .compute_units_consumed;
        let deposit = env
            .deposit(&alice, 10 * SOL, 10_000 * USDC, 0)
            .unwrap()
            .compute_units_consumed;
        let shares = env.balance_of(&alice.pubkey(), &env.share_mint.clone());
        let partial = env
            .withdraw(&alice, shares / 10, 0, 0)
            .unwrap()
            .compute_units_consumed;
        let trader = env.user();
        env.push_price(&trader, -(width / 2 + 2));
        env.advance(600);
        let active = env.pair_now().active_id;
        let exit = env
            .rebalance(active - (width - 1) / 2, width, Shape::Spot)
            .unwrap()
            .compute_units_consumed;
        let shares = env.balance_of(&alice.pubkey(), &env.share_mint.clone());
        let all = env.withdraw(&alice, shares, 0, 0).unwrap().compute_units_consumed;
        println!("{width:>5} | {open:>16} | {deposit:>7} | {partial:>12} | {exit:>23} | {all:>12}");
        for cu in [open, deposit, partial, exit, all] {
            assert!(cu < BUDGET, "width {width}: {cu} CU");
        }
    }
}
