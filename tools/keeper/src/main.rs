//! Keeps a dlmm-vault position around the active bin.
//!
//! ```text
//! keeper --pool <LB_PAIR> --keypair keeper.json [--rpc URL] [--width 21] [--shape spot]
//!        [--min-idle-x N] [--min-idle-y N] [--interval 15] [--priority-fee 0] [--once] [--dry-run]
//! ```

use std::{str::FromStr, thread::sleep, time::Duration};

use anchor_lang::AccountDeserialize;
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use dlmm_vault::{
    dlmm::{self, Pair, Position},
    state::{Shape, Vault},
};
use keeper::{compute_budget, plan, rpc::Rpc, Action, Builder, Policy, Snapshot};
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;

struct Args {
    rpc: String,
    keypair: String,
    pool: Address,
    policy: Policy,
    interval: u64,
    priority_fee: u64,
    once: bool,
    dry_run: bool,
}

fn parse_args() -> Result<Args> {
    let mut a = Args {
        rpc: "http://127.0.0.1:8899".into(),
        keypair: String::new(),
        pool: Address::default(),
        // Defaults suit SOL-USDC: deploy once 0.01 SOL or 1 USDC sits idle, not for rounding dust.
        policy: Policy {
            width: 21,
            shape: Shape::Spot,
            min_idle_x: 10_000_000,
            min_idle_y: 1_000_000,
        },
        interval: 15,
        priority_fee: 0,
        once: false,
        dry_run: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().with_context(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--rpc" => a.rpc = val()?,
            "--keypair" => a.keypair = val()?,
            "--pool" => a.pool = Address::from_str(&val()?)?,
            "--width" => a.policy.width = val()?.parse()?,
            "--shape" => {
                a.policy.shape = match val()?.as_str() {
                    "spot" => Shape::Spot,
                    "curve" => Shape::Curve,
                    "bidask" => Shape::BidAsk,
                    s => bail!("unknown shape {s}"),
                }
            }
            "--min-idle-x" => a.policy.min_idle_x = val()?.parse()?,
            "--min-idle-y" => a.policy.min_idle_y = val()?.parse()?,
            "--interval" => a.interval = val()?.parse()?,
            "--priority-fee" => a.priority_fee = val()?.parse()?,
            "--once" => a.once = true,
            "--dry-run" => a.dry_run = true,
            _ => bail!("unknown argument {flag}"),
        }
    }
    if a.keypair.is_empty() || a.pool == Address::default() {
        bail!("usage: keeper --pool <LB_PAIR> --keypair <FILE> [--rpc URL] [--width N] [--once] [--dry-run]");
    }
    Ok(a)
}

fn read_keypair(path: &str) -> Result<Keypair> {
    let bytes: Vec<u8> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    Keypair::try_from(bytes.as_slice()).map_err(|e| anyhow::anyhow!("{path}: {e}"))
}

fn token_amount(data: &[u8]) -> u64 {
    u64::from_le_bytes(data[64..72].try_into().unwrap())
}

/// Reads everything the decision needs in one round trip.
fn snapshot(rpc: &Rpc, pool: &Address) -> Result<(Snapshot, Builder)> {
    let vault_key = Builder::vault_address(pool);
    let bitmap = Address::find_program_address(&[b"bitmap", pool.as_ref()], &dlmm_vault::lb_clmm::ID).0;
    let accs = rpc.accounts(&[vault_key, *pool, bitmap])?;
    let vault_acc = accs[0].as_ref().context("no vault for this pool")?;
    let state = Vault::try_deserialize(&mut vault_acc.data.as_slice())?;
    let pair = Pair::parse(&accs[1].as_ref().context("pool not found")?.data)?;
    let bitmap_extension = accs[2].as_ref().map(|_| bitmap);

    let mut keys = vec![
        state.token_x_vault,
        state.token_y_vault,
        pair.token_x_mint,
        pair.token_y_mint,
    ];
    if state.has_position() {
        keys.push(state.position);
    }
    let more = rpc.accounts(&keys)?;
    let get = |i: usize| {
        more[i]
            .as_ref()
            .with_context(|| format!("account {} missing", keys[i]))
    };
    let position_has_liquidity = if state.has_position() {
        Position::parse(&get(4)?.data)?.has_liquidity()
    } else {
        false
    };
    let snap = Snapshot {
        active_id: pair.active_id,
        now: rpc.now()?,
        idle_x: token_amount(&get(0)?.data),
        idle_y: token_amount(&get(1)?.data),
        position_has_liquidity,
        vault: state.clone(),
    };
    let builder = Builder {
        vault: vault_key,
        token_x_program: get(2)?.owner,
        token_y_program: get(3)?.owner,
        state,
        pair,
        bitmap_extension,
    };
    Ok((snap, builder))
}

fn submit(rpc: &Rpc, keeper: &Keypair, ixs: Vec<Instruction>, args: &Args) -> Result<()> {
    let mut all = compute_budget(1_400_000, args.priority_fee);
    all.extend(ixs);
    let tx =
        Transaction::new_signed_with_payer(&all, Some(&keeper.pubkey()), &[keeper], rpc.latest_blockhash()?);
    let wire = B64.encode(bincode::serialize(&tx)?);
    if args.dry_run {
        let logs = rpc.simulate(&wire)?;
        println!("  dry run ok ({} log lines)", logs.len());
        return Ok(());
    }
    let sig = rpc.send(&wire)?;
    println!("  sent {sig}");
    for _ in 0..60 {
        sleep(Duration::from_millis(500));
        match rpc.confirmed(&sig)? {
            Some(Ok(())) => {
                println!("  confirmed");
                return Ok(());
            }
            Some(Err(e)) => bail!("transaction failed: {e}"),
            None => {}
        }
    }
    bail!("not confirmed after 30 s")
}

fn tick(rpc: &Rpc, keeper: &Keypair, args: &Args) -> Result<()> {
    let (snap, builder) = snapshot(rpc, &args.pool)?;
    if snap.vault.keeper != keeper.pubkey() {
        bail!(
            "{} is not this vault's keeper ({})",
            keeper.pubkey(),
            snap.vault.keeper
        );
    }
    let action = plan(&snap, &args.policy);
    let range = if snap.vault.has_position() {
        format!("[{}, {}]", snap.vault.lower_bin_id, snap.vault.upper_bin_id())
    } else {
        "none".into()
    };
    println!(
        "active {} | range {range} | idle {} / {} -> {:?}",
        snap.active_id, snap.idle_x, snap.idle_y, action
    );
    match action {
        Action::Wait(_) => Ok(()),
        Action::DeployIdle => submit(
            rpc,
            keeper,
            vec![builder.deploy_idle(&keeper.pubkey(), args.policy.shape)],
            args,
        ),
        Action::Rebalance { lower_bin_id, width } => {
            // The new range may need bin arrays nobody has created yet.
            let indexes = dlmm::bin_array_indexes(lower_bin_id, lower_bin_id + width - 1);
            let keys: Vec<Address> = builder.bin_arrays(lower_bin_id, lower_bin_id + width - 1);
            let mut ixs = vec![];
            for (index, acc) in indexes.iter().zip(rpc.accounts(&keys)?) {
                if acc.is_none() {
                    println!("  creating bin array {index}");
                    ixs.push(builder.init_bin_array(&keeper.pubkey(), *index));
                }
            }
            ixs.push(builder.rebalance(&keeper.pubkey(), lower_bin_id, width, args.policy.shape));
            submit(rpc, keeper, ixs, args)
        }
    }
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let keeper = read_keypair(&args.keypair)?;
    let rpc = Rpc::new(&args.rpc);
    println!(
        "keeper {} on pool {} via {}",
        keeper.pubkey(),
        args.pool,
        args.rpc
    );
    loop {
        if let Err(e) = tick(&rpc, &keeper, &args) {
            eprintln!("error: {e:#}");
            if args.once {
                return Err(e);
            }
        }
        if args.once {
            return Ok(());
        }
        sleep(Duration::from_secs(args.interval));
    }
}
