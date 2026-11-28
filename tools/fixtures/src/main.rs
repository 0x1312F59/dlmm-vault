//! Downloads the mainnet state the integration tests run against.
//!
//! ```text
//! cargo run -p fixtures -- [--rpc URL] [--pool LB_PAIR] [--out tests/fixtures] [--program-only]
//! ```
//!
//! `--program-only` downloads just the DLMM binary and keeps the committed accounts, so the
//! tests run against the same pool state for everyone.
//!
//! It writes:
//! - `<out>/accounts/<name>.json`: the pool, its reserves, mints, oracle and the bin arrays
//!   around the active bin, exactly as they are on chain (public data, committed);
//! - `<out>/lb_clmm.so`: the Meteora DLMM program binary (not committed: the program has
//!   no published licence, so every user downloads it from the chain themselves);
//! - `idls/lb_clmm.json`: the program's Anchor IDL, read from its on-chain IDL account.

use std::{fs, io::Read, path::PathBuf, str::FromStr};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Serialize;
use serde_json::{json, Value};
use solana_pubkey::Pubkey;

const DLMM: &str = "LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo";
/// SOL-USDC, the most liquid DLMM pool.
const DEFAULT_POOL: &str = "5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6";
const BIN_ARRAY_SIZE: i64 = 70;
/// Bin arrays fetched on each side of the one holding the active bin.
const BIN_ARRAYS_EACH_SIDE: i64 = 2;

// Byte offsets inside the LbPair account (8-byte discriminator included), from the IDL.
const LB_PAIR_ACTIVE_ID: usize = 76;
const LB_PAIR_MINT_X: usize = 88;
const LB_PAIR_ORACLE: usize = 88 + 32 * 4 + 16 + 32 + 2 * 144;

#[derive(Serialize)]
struct FixtureAccount {
    pubkey: String,
    lamports: u64,
    owner: String,
    executable: bool,
    rent_epoch: u64,
    data: String,
}

/// An account's RPC metadata and its decoded data.
type Fetched = (Value, Vec<u8>);

struct Rpc {
    url: String,
}

impl Rpc {
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let resp: Value = ureq::post(&self.url)
            .header("User-Agent", "dlmm-vault-fixtures")
            .send_json(body)?
            .body_mut()
            .read_json()?;
        if let Some(err) = resp.get("error") {
            bail!("{method}: {err}");
        }
        Ok(resp["result"].clone())
    }

    /// Returns `None` for accounts that do not exist.
    fn accounts(&self, keys: &[Pubkey]) -> Result<Vec<Option<Fetched>>> {
        let mut out = Vec::with_capacity(keys.len());
        for chunk in keys.chunks(100) {
            let list: Vec<String> = chunk.iter().map(|k| k.to_string()).collect();
            let res = self.call(
                "getMultipleAccounts",
                json!([list, {"encoding": "base64", "commitment": "confirmed"}]),
            )?;
            for v in res["value"].as_array().context("value")? {
                if v.is_null() {
                    out.push(None);
                } else {
                    let data = B64.decode(v["data"][0].as_str().context("data")?)?;
                    out.push(Some((v.clone(), data)));
                }
            }
        }
        Ok(out)
    }
}

fn pk(data: &[u8], at: usize) -> Pubkey {
    Pubkey::new_from_array(data[at..at + 32].try_into().unwrap())
}

fn bin_array_pda(pool: &Pubkey, index: i64, program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"bin_array", pool.as_ref(), &index.to_le_bytes()], program).0
}

fn main() -> Result<()> {
    let mut rpc_url = "https://api.mainnet-beta.solana.com".to_string();
    let mut pool = DEFAULT_POOL.to_string();
    let mut out = PathBuf::from("tests/fixtures");
    let mut program_only = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rpc" => rpc_url = args.next().context("--rpc URL")?,
            "--pool" => pool = args.next().context("--pool ADDRESS")?,
            "--out" => out = args.next().context("--out DIR")?.into(),
            "--program-only" => program_only = true,
            _ => bail!("unknown argument {a}"),
        }
    }
    let rpc = Rpc { url: rpc_url };
    let program = Pubkey::from_str(DLMM)?;
    let pool = Pubkey::from_str(&pool)?;

    if program_only {
        return download_program(&rpc, &program, &out);
    }
    let (_, pair) = rpc.accounts(&[pool])?.remove(0).context("pool not found")?;
    let active_id = i32::from_le_bytes(pair[LB_PAIR_ACTIVE_ID..LB_PAIR_ACTIVE_ID + 4].try_into()?);
    let mint_x = pk(&pair, LB_PAIR_MINT_X);
    let mint_y = pk(&pair, LB_PAIR_MINT_X + 32);
    let reserve_x = pk(&pair, LB_PAIR_MINT_X + 64);
    let reserve_y = pk(&pair, LB_PAIR_MINT_X + 96);
    let oracle = pk(&pair, LB_PAIR_ORACLE);
    let active_array = (active_id as i64).div_euclid(BIN_ARRAY_SIZE);
    println!("pool {pool}: active bin {active_id} (bin array {active_array})");

    let mut named: Vec<(String, Pubkey)> = vec![
        ("lb_pair".into(), pool),
        ("reserve_x".into(), reserve_x),
        ("reserve_y".into(), reserve_y),
        ("mint_x".into(), mint_x),
        ("mint_y".into(), mint_y),
        ("oracle".into(), oracle),
        (
            "bitmap_extension".into(),
            Pubkey::find_program_address(&[b"bitmap", pool.as_ref()], &program).0,
        ),
    ];
    for i in active_array - BIN_ARRAYS_EACH_SIDE..=active_array + BIN_ARRAYS_EACH_SIDE {
        named.push((format!("bin_array_{i}"), bin_array_pda(&pool, i, &program)));
    }

    let dir = out.join("accounts");
    fs::create_dir_all(&dir)?;
    for old in fs::read_dir(&dir)? {
        fs::remove_file(old?.path())?;
    }
    let keys: Vec<Pubkey> = named.iter().map(|(_, k)| *k).collect();
    for ((name, key), acc) in named.iter().zip(rpc.accounts(&keys)?) {
        let Some((meta, data)) = acc else {
            println!("  {name:<18} {key} (does not exist, skipped)");
            continue;
        };
        let fixture = FixtureAccount {
            pubkey: key.to_string(),
            lamports: meta["lamports"].as_u64().context("lamports")?,
            owner: meta["owner"].as_str().context("owner")?.to_string(),
            executable: meta["executable"].as_bool().unwrap_or(false),
            rent_epoch: 0,
            data: B64.encode(&data),
        };
        fs::write(
            dir.join(format!("{name}.json")),
            serde_json::to_string_pretty(&fixture)?,
        )?;
        println!("  {name:<18} {key} ({} bytes)", data.len());
    }
    let meta = json!({
        "pool": pool.to_string(),
        "active_id": active_id,
        "slot": rpc.call("getSlot", json!([{"commitment": "confirmed"}]))?,
    });
    fs::write(out.join("pool.json"), serde_json::to_string_pretty(&meta)?)?;

    download_program(&rpc, &program, &out)?;

    // Anchor IDL account: create_with_seed(find_program_address([], program), "anchor:idl").
    let base = Pubkey::find_program_address(&[], &program).0;
    let idl_key = Pubkey::create_with_seed(&base, "anchor:idl", &program)?;
    match rpc.accounts(&[idl_key])?.remove(0) {
        Some((_, data)) => {
            let len = u32::from_le_bytes(data[40..44].try_into()?) as usize;
            let mut json = String::new();
            flate2::read::ZlibDecoder::new(&data[44..44 + len]).read_to_string(&mut json)?;
            let idl: Value = serde_json::from_str(&json)?;
            fs::create_dir_all("idls")?;
            fs::write("idls/lb_clmm.json", serde_json::to_string_pretty(&idl)? + "\n")?;
            println!("idl {idl_key}: version {}", idl["metadata"]["version"]);
        }
        None => println!("idl {idl_key}: no on-chain IDL account, idls/lb_clmm.json left as is"),
    }
    Ok(())
}

fn download_program(rpc: &Rpc, program: &Pubkey, out: &std::path::Path) -> Result<()> {
    // Program binary: the upgradeable program account points at its ProgramData account,
    // whose data is a 45-byte header followed by the ELF.
    let (_, prog) = rpc.accounts(&[*program])?.remove(0).context("program")?;
    let program_data = pk(&prog, 4);
    let (_, pd) = rpc.accounts(&[program_data])?.remove(0).context("program data")?;
    let elf = &pd[45..];
    // The account is padded with zeros up to its allocated size; the ELF ends with its
    // section header table (e_shoff + e_shnum * e_shentsize).
    let u16_at = |at: usize| u16::from_le_bytes([elf[at], elf[at + 1]]) as usize;
    let shoff = u64::from_le_bytes(elf[0x28..0x30].try_into()?) as usize;
    let end = shoff + u16_at(0x3c) * u16_at(0x3a);
    if &elf[..4] != b"\x7fELF" || end > elf.len() {
        bail!("program data does not hold an ELF");
    }
    fs::create_dir_all(out)?;
    fs::write(out.join("lb_clmm.so"), &elf[..end])?;
    println!("program {program}: {} bytes", end);
    Ok(())
}
