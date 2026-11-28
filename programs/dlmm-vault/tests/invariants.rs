//! Random sequences of deposits, withdrawals, swaps, harvests and rebalances by several actors,
//! with the vault's invariants checked after every step.
mod common;
use common::*;
use dlmm_vault::{
    math,
    state::{Shape, LOCKED_SHARES},
};
use solana_keypair::Keypair;
use solana_signer::Signer;

const RUNS: u64 = 64;
const STEPS: usize = 100;
const SOL: u64 = 1_000_000_000;
const USDC: u64 = 1_000_000;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// Log-uniform in [lo, hi): sizes spanning orders of magnitude.
    fn size(&mut self, lo: u64, hi: u64) -> u64 {
        let (l, h) = ((lo as f64).ln(), (hi as f64).ln());
        (l + (h - l) * (self.below(1 << 20) as f64 / (1 << 20) as f64)).exp() as u64
    }
}

struct World {
    env: Env,
    users: Vec<Keypair>,
    trader: Keypair,
    /// Every token account that exists, for the conservation check.
    totals: (u128, u128),
}

impl World {
    fn new() -> Self {
        let mut env = Env::new();
        let (mx, my) = (env.pair.token_x_mint, env.pair.token_y_mint);
        let users: Vec<Keypair> = (0..3).map(|_| env.user()).collect();
        for u in &users {
            env.fund(&u.pubkey(), &mx, 1_000 * SOL);
            env.fund(&u.pubkey(), &my, 100_000 * USDC);
        }
        let trader = env.user();
        env.fund(&trader.pubkey(), &mx, 1_000_000 * SOL);
        env.fund(&trader.pubkey(), &my, 100_000_000 * USDC);
        let mut w = World {
            env,
            users,
            trader,
            totals: (0, 0),
        };
        w.totals = w.token_totals();
        w
    }

    fn accounts(&self) -> Vec<solana_address::Address> {
        let mut out: Vec<_> = self.env.token_accounts.values().copied().collect();
        out.extend([
            self.env.token_x_vault,
            self.env.token_y_vault,
            self.env.pair.reserve_x,
            self.env.pair.reserve_y,
        ]);
        out
    }

    fn token_totals(&self) -> (u128, u128) {
        let (mx, my) = (self.env.pair.token_x_mint, self.env.pair.token_y_mint);
        let mut t = (0u128, 0u128);
        for k in self.accounts() {
            let d = self.env.svm.get_account(&k).unwrap().data;
            let mint = &d[0..32];
            let amount = u64::from_le_bytes(d[64..72].try_into().unwrap()) as u128;
            if mint == mx.as_ref() {
                t.0 += amount;
            } else if mint == my.as_ref() {
                t.1 += amount;
            }
        }
        t
    }

    fn shares(&mut self, i: usize) -> u64 {
        let pk = self.users[i].pubkey();
        let mint = self.env.share_mint;
        self.env.balance_of(&pk, &mint)
    }

    fn check(&mut self, step: &str, before: Option<((u64, u64), u64)>) {
        let env = &self.env;
        // 1. Tokens are only ever moved between known accounts: nothing appears or vanishes.
        assert_eq!(
            self.token_totals(),
            self.totals,
            "{step}: tokens created or destroyed"
        );
        // 2. The keeper and the admin never receive tokens.
        for who in [env.keeper.pubkey(), env.admin.pubkey()] {
            assert!(
                env.token_accounts.keys().all(|(o, _)| *o != who),
                "{step}: privileged account holds tokens"
            );
        }
        // 3. Locked shares never move, and the supply never drops below them.
        let supply = env.share_supply();
        if supply > 0 {
            assert_eq!(env.balance(&env.locked_shares), LOCKED_SHARES, "{step}");
            assert!(supply >= LOCKED_SHARES, "{step}");
        }
        // 4. Deposits, withdrawals and harvests never lower the tokens per share
        //    (beyond one base unit per bin of DLMM's per-bin rounding).
        if let Some(((hx, hy), s0)) = before {
            let (nx, ny) = env.holdings();
            let s = supply as u128;
            let dust = env.vault_state().width.max(1) as u128;
            if s0 > 0 && s > 0 {
                assert!(
                    (nx as u128 + dust) * s0 as u128 >= hx as u128 * s,
                    "{step}: X per share fell"
                );
                assert!(
                    (ny as u128 + dust) * s0 as u128 >= hy as u128 * s,
                    "{step}: Y per share fell"
                );
            }
        }
    }
}

#[derive(Default, Debug)]
struct Stats {
    deposits: u32,
    withdrawals: u32,
    swaps: u32,
    harvests: u32,
    rebalances: u32,
    refused_rebalances: u32,
    deploys: u32,
}

// Each branch sets the label and whether the step must keep tokens per share; declaring them
// up front reads better than threading both through every branch's value.
#[allow(clippy::needless_late_init)]
fn run(seed: u64, st: &mut Stats) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut w = World::new();
    let (mx, my) = (w.env.pair.token_x_mint, w.env.pair.token_y_mint);
    // Seed the vault so later deposits are pro-rata.
    let first = w.users[0].insecure_clone();
    w.env.deposit(&first, 10 * SOL, 700 * USDC, 0).unwrap();
    w.check("first deposit", None);

    for n in 0..STEPS {
        let snapshot = (w.env.holdings(), w.env.share_supply());
        let action = rng.below(100);
        let label;
        let share_neutral;
        if action < 25 {
            let i = rng.below(3) as usize;
            let u = w.users[i].insecure_clone();
            let (x, y) = (rng.size(1_000_000, 50 * SOL), rng.size(1_000, 5_000 * USDC));
            label = format!("#{n} deposit({i}, {x}, {y})");
            let bal = (
                w.env.balance_of(&u.pubkey(), &mx),
                w.env.balance_of(&u.pubkey(), &my),
            );
            st.deposits += w.env.deposit(&u, x.min(bal.0), y.min(bal.1), 0).is_ok() as u32;
            share_neutral = true;
        } else if action < 45 {
            let i = rng.below(3) as usize;
            let held = w.shares(i);
            let part = if rng.below(4) == 0 {
                held
            } else {
                held / (1 + rng.below(20))
            };
            label = format!("#{n} withdraw({i}, {part})");
            if part > 0 {
                let u = w.users[i].insecure_clone();
                w.env
                    .withdraw(&u, part, 0, 0)
                    .unwrap_or_else(|e| panic!("{label}: {:?}", e.meta.logs));
                st.withdrawals += 1;
            }
            share_neutral = true;
        } else if action < 75 {
            let x_for_y = rng.below(2) == 0;
            let amount = if x_for_y {
                rng.size(SOL / 10, 3_000 * SOL)
            } else {
                rng.size(10 * USDC, 200_000 * USDC)
            };
            label = format!("#{n} swap({amount}, x_for_y={x_for_y})");
            let t = w.trader.insecure_clone();
            st.swaps += w.env.swap(&t, amount, x_for_y).is_ok() as u32;
            w.env.advance(1 + rng.below(30) as i64);
            share_neutral = false;
        } else if action < 85 {
            label = format!("#{n} harvest");
            if w.env.vault_state().has_position() {
                let t = w.trader.insecure_clone();
                w.env
                    .harvest(&t)
                    .unwrap_or_else(|e| panic!("{label}: {:?}", e.meta.logs));
                st.harvests += 1;
            }
            share_neutral = true;
        } else if action < 95 {
            let width = 1 + rng.below(70) as i32;
            label = format!("#{n} rebalance(width {width})");
            w.env.advance(600);
            let v = w.env.vault_state();
            let active = w.env.pair_now().active_id;
            let lower = active - rng.below(width as u64) as i32;
            let shape = [Shape::Spot, Shape::Curve, Shape::BidAsk][rng.below(3) as usize];
            let empty = !v.has_position()
                || !dlmm_vault::dlmm::Position::parse(&w.env.svm.get_account(&v.position).unwrap().data)
                    .unwrap()
                    .has_liquidity();
            let res = w.env.rebalance(lower, width, shape);
            // Allowed when the price left the range, or when there is nothing to churn.
            if !v.in_range(active) || empty {
                res.unwrap_or_else(|e| panic!("{label}: {:?}", e.meta.logs));
                st.rebalances += 1;
            } else {
                assert!(res.is_err(), "{label}: in-range rebalance succeeded");
                st.refused_rebalances += 1;
            }
            share_neutral = false;
        } else {
            label = format!("#{n} deploy_idle");
            st.deploys += w.env.deploy_idle(Shape::Spot).is_ok() as u32;
            share_neutral = false;
        }
        w.check(&label, share_neutral.then_some(snapshot));
    }

    // 5. Everyone can always get out, and only dust for the locked shares stays behind.
    for i in 0..3 {
        let held = w.shares(i);
        if held > 0 {
            let u = w.users[i].insecure_clone();
            w.env
                .withdraw(&u, held, 0, 0)
                .unwrap_or_else(|e| panic!("seed {seed}: final exit {i}: {:?}", e.meta.logs));
        }
    }
    w.check("final exit", None);
    assert_eq!(w.env.share_supply(), LOCKED_SHARES);
    let (hx, hy) = w.env.holdings();
    let (qx, qy) = math::quote_withdraw(LOCKED_SHARES, hx, hy, LOCKED_SHARES).unwrap();
    assert_eq!((qx, qy), (hx, hy));
}

#[test]
fn random_sequences_keep_the_invariants() {
    let seeds: Vec<u64> = match std::env::var("SEEDS") {
        Ok(s) => s.split(',').map(|x| x.parse().unwrap()).collect(),
        Err(_) => (1..=RUNS).collect(),
    };
    let mut st = Stats::default();
    for seed in seeds {
        run(seed, &mut st);
    }
    println!("{st:?}");
    // The sequences must actually exercise every path, not fail their way through.
    assert!(
        st.deposits > 50 && st.withdrawals > 50 && st.swaps > 100 && st.harvests > 20,
        "{st:?}"
    );
    assert!(
        st.rebalances > 20 && st.refused_rebalances > 5 && st.deploys > 5,
        "{st:?}"
    );
}
