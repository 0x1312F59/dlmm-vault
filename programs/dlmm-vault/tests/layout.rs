//! The byte offsets in `dlmm.rs` read real mainnet accounts correctly.
mod common;
use common::*;
use dlmm_vault::dlmm::{self, BinArray, Pair, Position};
use solana_signer::Signer;

#[test]
fn lb_pair_fields_match_the_accounts_it_points_to() {
    let (key, pair_acc) = read_fixture("lb_pair");
    let pair = Pair::parse(&pair_acc.data).unwrap();
    assert_eq!(pair.token_x_mint, read_fixture("mint_x").0);
    assert_eq!(pair.token_y_mint, read_fixture("mint_y").0);
    assert_eq!(pair.reserve_x, read_fixture("reserve_x").0);
    assert_eq!(pair.reserve_y, read_fixture("reserve_y").0);
    assert_eq!(pair.oracle, read_fixture("oracle").0);
    assert!(pair.bin_step > 0);
    // The reserves are token accounts of the pair's mints, owned by the pool.
    for (name, mint) in [("reserve_x", pair.token_x_mint), ("reserve_y", pair.token_y_mint)] {
        let data = read_fixture(name).1.data;
        assert_eq!(&data[0..32], mint.as_ref());
        assert_eq!(&data[32..64], key.as_ref());
    }
}

#[test]
fn bin_arrays_parse_with_their_pool_and_index() {
    let pool = read_fixture("lb_pair").0;
    let pair = Pair::parse(&read_fixture("lb_pair").1.data).unwrap();
    let mut active_bin_seen = false;
    for i in fixture_bin_array_indexes() {
        let (key, acc) = read_fixture(&format!("bin_array_{i}"));
        assert_eq!(key, dlmm::bin_array_address(&pool, i));
        let array = BinArray::parse(&acc.data).unwrap();
        assert_eq!(array.index, i);
        assert_eq!(array.lb_pair, pool);
        if array.index == dlmm::bin_array_index(pair.active_id) {
            let bin = array.bins[(pair.active_id - array.lower_bin_id()) as usize];
            // The active bin is the only one that may hold both tokens.
            assert!(bin.liquidity_supply > 0 && (bin.amount_x > 0 || bin.amount_y > 0));
            active_bin_seen = true;
        }
        for (j, bin) in array.bins.iter().enumerate() {
            let id = array.lower_bin_id() + j as i32;
            if id < pair.active_id {
                assert_eq!(bin.amount_x, 0, "bin {id} below the active bin holds X");
            }
            if id > pair.active_id {
                assert_eq!(bin.amount_y, 0, "bin {id} above the active bin holds Y");
            }
        }
    }
    assert!(active_bin_seen);
}

#[test]
fn position_fields_match_what_the_vault_opened() {
    let mut env = Env::new();
    let alice = env.user();
    let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
    env.fund(&alice.pubkey(), &mx, 10_000_000_000);
    env.fund(&alice.pubkey(), &my, 1_000_000_000);
    env.deposit(&alice, 10_000_000_000, 1_000_000_000, 0).unwrap();
    let active = env.pair_now().active_id;
    env.rebalance(active - 30, 61, dlmm_vault::state::Shape::Spot)
        .unwrap();

    let v = env.vault_state();
    let pos = Position::parse(&env.svm.get_account(&v.position).unwrap().data).unwrap();
    assert_eq!(pos.lb_pair, env.lb_pair);
    assert_eq!(pos.owner, env.vault);
    assert_eq!((pos.lower_bin_id, pos.upper_bin_id), (active - 30, active + 30));
    assert_eq!(pos.shares.len(), 61);
    // Spot puts liquidity in every bin of the range.
    assert!(pos.shares.iter().all(|s| *s > 0));
}
