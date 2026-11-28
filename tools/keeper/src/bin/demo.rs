//! Local validator only: creates the vault, seeds it, and trades against the pool so the keeper
//! has something to do. Keys come from target/localnet/ (see scripts/localnet.sh).
//!
//! ```text
//! demo setup                 # create the vault, first deposit, first position
//! demo trade [--every 20]    # random swaps that walk the price around, forever
//! ```

use std::{str::FromStr, thread::sleep, time::Duration};

use anchor_lang::{AccountDeserialize, InstructionData, ToAccountMetas};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use dlmm_vault::{
    dlmm::{self, Pair},
    state::{Vault, VaultConfig, LOCKED_SHARES_SEED, SHARE_MINT_SEED, TOKEN_X_SEED, TOKEN_Y_SEED},
};
use keeper::{compute_budget, rpc::Rpc, Builder, MEMO, SYSTEM, TOKEN};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;

const RPC: &str = "http://127.0.0.1:8899";
const POOL: &str = "5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6";
const ATA_PROGRAM: Address = Address::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const NATIVE_MINT: Address = Address::from_str_const("So11111111111111111111111111111111111111112");

fn key(name: &str) -> Result<Keypair> {
    let path = format!("target/localnet/{name}.json");
    let bytes: Vec<u8> = serde_json::from_str(
        &std::fs::read_to_string(&path).with_context(|| format!("{path}: run scripts/localnet.sh first"))?,
    )?;
    Keypair::try_from(bytes.as_slice()).map_err(|e| anyhow::anyhow!("{path}: {e}"))
}

fn ata(owner: &Address, mint: &Address) -> Address {
    Address::find_program_address(&[owner.as_ref(), TOKEN.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}

fn create_ata(payer: &Address, owner: &Address, mint: &Address) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(ata(owner, mint), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM, false),
            AccountMeta::new_readonly(TOKEN, false),
        ],
        data: vec![1], // CreateIdempotent
    }
}

/// Wraps `lamports` of SOL into the owner's WSOL account.
fn wrap(owner: &Address, lamports: u64) -> Vec<Instruction> {
    let wsol = ata(owner, &NATIVE_MINT);
    let mut transfer = vec![2, 0, 0, 0];
    transfer.extend(lamports.to_le_bytes());
    vec![
        Instruction {
            program_id: SYSTEM,
            accounts: vec![AccountMeta::new(*owner, true), AccountMeta::new(wsol, false)],
            data: transfer,
        },
        Instruction {
            program_id: TOKEN,
            accounts: vec![AccountMeta::new(wsol, false)],
            data: vec![17],
        }, // SyncNative
    ]
}

fn mint_to(mint: &Address, to: &Address, authority: &Address, amount: u64) -> Instruction {
    let mut data = vec![7];
    data.extend(amount.to_le_bytes());
    Instruction {
        program_id: TOKEN,
        accounts: vec![
            AccountMeta::new(*mint, false),
            AccountMeta::new(*to, false),
            AccountMeta::new_readonly(*authority, true),
        ],
        data,
    }
}

fn send(rpc: &Rpc, payer: &Keypair, signers: &[&Keypair], ixs: Vec<Instruction>) -> Result<()> {
    let mut all = compute_budget(1_400_000, 0);
    all.extend(ixs);
    let mut keys: Vec<&Keypair> = vec![payer];
    keys.extend(signers.iter().copied().filter(|k| k.pubkey() != payer.pubkey()));
    let tx = Transaction::new_signed_with_payer(&all, Some(&payer.pubkey()), &keys, rpc.latest_blockhash()?);
    let sig = rpc.send(&B64.encode(bincode::serialize(&tx)?))?;
    for _ in 0..60 {
        sleep(Duration::from_millis(500));
        match rpc.confirmed(&sig)? {
            Some(Ok(())) => return Ok(()),
            Some(Err(e)) => bail!("{sig} failed: {e}"),
            None => {}
        }
    }
    bail!("{sig} not confirmed")
}

fn airdrop(rpc: &Rpc, to: &Address, sol: u64) -> Result<()> {
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"requestAirdrop","params":[to.to_string(), sol * 1_000_000_000]});
    ureq::post(RPC).send_json(body)?;
    for _ in 0..40 {
        sleep(Duration::from_millis(500));
        if rpc.accounts(&[*to])?[0]
            .as_ref()
            .is_some_and(|a| a.lamports >= sol * 1_000_000_000)
        {
            return Ok(());
        }
    }
    bail!("airdrop to {to} did not land")
}

fn setup(rpc: &Rpc, pool: &Address) -> Result<()> {
    let (admin, keeper, faucet) = (key("admin")?, key("keeper")?, key("faucet")?);
    for k in [&admin, &keeper, &faucet] {
        airdrop(rpc, &k.pubkey(), 100)?;
    }
    let pair = Pair::parse(&rpc.account(pool)?.data)?;
    let vault = Builder::vault_address(pool);
    let pda = |seed: &[u8]| Address::find_program_address(&[seed, vault.as_ref()], &dlmm_vault::ID).0;
    let share_mint = pda(SHARE_MINT_SEED);

    if rpc.accounts(&[vault])?[0].is_none() {
        let accounts = dlmm_vault::accounts::InitializeVault {
            admin: admin.pubkey(),
            vault,
            lb_pair: *pool,
            token_x_mint: pair.token_x_mint,
            token_y_mint: pair.token_y_mint,
            token_x_vault: pda(TOKEN_X_SEED),
            token_y_vault: pda(TOKEN_Y_SEED),
            share_mint,
            locked_shares: pda(LOCKED_SHARES_SEED),
            token_x_program: TOKEN,
            token_y_program: TOKEN,
            share_token_program: TOKEN,
            system_program: SYSTEM,
        };
        let config = VaultConfig {
            keeper: keeper.pubkey(),
            max_width: 70,
            rebalance_cooldown: 60,
            max_active_bin_slippage: 5,
        };
        let ix = Instruction {
            program_id: dlmm_vault::ID,
            accounts: accounts.to_account_metas(None),
            data: dlmm_vault::instruction::InitializeVault { config }.data(),
        };
        send(rpc, &admin, &[], vec![ix])?;
        println!("vault {vault} created; keeper {}", keeper.pubkey());
    }

    // The admin seeds the vault with 20 SOL and the matching USDC at the pool price.
    let (wsol, usdc, shares) = (
        ata(&admin.pubkey(), &NATIVE_MINT),
        ata(&admin.pubkey(), &pair.token_y_mint),
        ata(&admin.pubkey(), &share_mint),
    );
    let price = (1.0 + pair.bin_step as f64 / 10_000.0).powi(pair.active_id) * 1e3; // USDC per SOL
    let x = 20_000_000_000u64;
    let y = (20.0 * price * 1e6) as u64;
    let mut ixs = vec![
        create_ata(&admin.pubkey(), &admin.pubkey(), &NATIVE_MINT),
        create_ata(&admin.pubkey(), &admin.pubkey(), &pair.token_y_mint),
        create_ata(&admin.pubkey(), &admin.pubkey(), &share_mint),
        mint_to(&pair.token_y_mint, &usdc, &faucet.pubkey(), y),
    ];
    ixs.extend(wrap(&admin.pubkey(), x));
    send(rpc, &admin, &[&faucet], ixs)?;
    let state = Vault::try_deserialize(&mut rpc.account(&vault)?.data.as_slice())?;
    if state.has_position() {
        println!("vault already has a position; skipping the first deposit");
        return Ok(());
    }
    let accounts = dlmm_vault::accounts::Deposit {
        user: admin.pubkey(),
        vault,
        pool: pool_accounts(&pair, pool),
        position: None,
        token_x_vault: pda(TOKEN_X_SEED),
        token_y_vault: pda(TOKEN_Y_SEED),
        share_mint,
        locked_shares: pda(LOCKED_SHARES_SEED),
        user_token_x: wsol,
        user_token_y: usdc,
        user_shares: shares,
        share_token_program: TOKEN,
    };
    let ix = Instruction {
        program_id: dlmm_vault::ID,
        accounts: accounts.to_account_metas(None),
        data: dlmm_vault::instruction::Deposit {
            max_x: x,
            max_y: y,
            min_shares: 0,
        }
        .data(),
    };
    send(rpc, &admin, &[], vec![ix])?;
    println!(
        "deposited 20 SOL and {:.2} USDC; start the keeper to open the position",
        y as f64 / 1e6
    );
    Ok(())
}

fn pool_accounts(pair: &Pair, pool: &Address) -> dlmm_vault::accounts::DlmmPool {
    let bitmap = Address::find_program_address(&[b"bitmap", pool.as_ref()], &dlmm_vault::lb_clmm::ID).0;
    dlmm_vault::accounts::DlmmPool {
        lb_pair: *pool,
        bin_array_bitmap_extension: Some(bitmap),
        reserve_x: pair.reserve_x,
        reserve_y: pair.reserve_y,
        token_x_mint: pair.token_x_mint,
        token_y_mint: pair.token_y_mint,
        token_x_program: TOKEN,
        token_y_program: TOKEN,
        memo_program: MEMO,
        event_authority: Address::find_program_address(&[b"__event_authority"], &dlmm_vault::lb_clmm::ID).0,
        dlmm_program: dlmm_vault::lb_clmm::ID,
    }
}

fn swap_ix(pair: &Pair, pool: &Address, trader: &Address, amount_in: u64, x_for_y: bool) -> Instruction {
    let (ux, uy) = (ata(trader, &pair.token_x_mint), ata(trader, &pair.token_y_mint));
    let (user_in, user_out) = if x_for_y { (ux, uy) } else { (uy, ux) };
    let p = pool_accounts(pair, pool);
    let mut data = vec![65, 75, 63, 76, 235, 91, 91, 136]; // swap2
    data.extend(amount_in.to_le_bytes());
    data.extend(0u64.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new(*pool, false),
        AccountMeta::new(p.bin_array_bitmap_extension.unwrap(), false),
        AccountMeta::new(pair.reserve_x, false),
        AccountMeta::new(pair.reserve_y, false),
        AccountMeta::new(user_in, false),
        AccountMeta::new(user_out, false),
        AccountMeta::new_readonly(pair.token_x_mint, false),
        AccountMeta::new_readonly(pair.token_y_mint, false),
        AccountMeta::new(pair.oracle, false),
        AccountMeta::new_readonly(dlmm_vault::lb_clmm::ID, false),
        AccountMeta::new_readonly(*trader, true),
        AccountMeta::new_readonly(TOKEN, false),
        AccountMeta::new_readonly(TOKEN, false),
        AccountMeta::new_readonly(MEMO, false),
        AccountMeta::new_readonly(p.event_authority, false),
        AccountMeta::new_readonly(dlmm_vault::lb_clmm::ID, false),
    ];
    let active = dlmm::bin_array_index(pair.active_id);
    let order: Vec<i64> = if x_for_y {
        vec![active, active - 1]
    } else {
        vec![active, active + 1]
    };
    for i in order {
        accounts.push(AccountMeta::new(dlmm::bin_array_address(pool, i), false));
    }
    Instruction {
        program_id: dlmm_vault::lb_clmm::ID,
        accounts,
        data,
    }
}

fn trade(rpc: &Rpc, pool: &Address, every: u64) -> Result<()> {
    let (trader, faucet) = (
        key("trader").or_else(|_| {
            let k = Keypair::new();
            std::fs::write(
                "target/localnet/trader.json",
                serde_json::to_string(&k.to_bytes().to_vec())?,
            )?;
            Ok::<_, anyhow::Error>(k)
        })?,
        key("faucet")?,
    );
    airdrop(rpc, &trader.pubkey(), 50_000)?;
    let pair = Pair::parse(&rpc.account(pool)?.data)?;
    let mut ixs = vec![
        create_ata(&trader.pubkey(), &trader.pubkey(), &pair.token_x_mint),
        create_ata(&trader.pubkey(), &trader.pubkey(), &pair.token_y_mint),
        mint_to(
            &pair.token_y_mint,
            &ata(&trader.pubkey(), &pair.token_y_mint),
            &faucet.pubkey(),
            5_000_000_000_000,
        ),
    ];
    ixs.extend(wrap(&trader.pubkey(), 40_000_000_000_000));
    send(rpc, &trader, &[&faucet], ixs)?;
    // A random walk: each step sells one side, sized so the price moves a few bins.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    loop {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let pair = Pair::parse(&rpc.account(pool)?.data)?;
        let x_for_y = seed.is_multiple_of(2);
        let amount = if x_for_y {
            200_000_000_000 + seed % 600_000_000_000
        } else {
            15_000_000_000 + seed % 45_000_000_000
        };
        match send(
            rpc,
            &trader,
            &[],
            vec![swap_ix(&pair, pool, &trader.pubkey(), amount, x_for_y)],
        ) {
            Ok(()) => println!(
                "swap {} {} -> active bin {}",
                if x_for_y { "SOL" } else { "USDC" },
                amount,
                Pair::parse(&rpc.account(pool)?.data)?.active_id
            ),
            Err(e) => eprintln!("swap failed: {e:#}"),
        }
        sleep(Duration::from_secs(every));
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rpc = Rpc::new(RPC);
    let pool = Address::from_str(POOL)?;
    match args.first().map(String::as_str) {
        Some("setup") => setup(&rpc, &pool),
        Some("trade") => {
            let every = args
                .iter()
                .position(|a| a == "--every")
                .and_then(|i| args.get(i + 1))
                .map_or(Ok(20), |s| s.parse())?;
            trade(&rpc, &pool, every)
        }
        _ => bail!("usage: demo setup | demo trade [--every SECONDS]"),
    }
}
