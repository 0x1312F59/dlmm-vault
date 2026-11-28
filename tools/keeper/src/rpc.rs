//! A minimal JSON-RPC client: the handful of calls the keeper makes.

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use solana_address::Address;
use solana_hash::Hash;
use std::str::FromStr;

pub struct Rpc {
    url: String,
}

pub struct RawAccount {
    pub owner: Address,
    pub lamports: u64,
    pub data: Vec<u8>,
}

impl Rpc {
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }

    fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let resp: Value = ureq::post(&self.url)
            .header("User-Agent", "dlmm-vault-keeper")
            .send_json(body)?
            .body_mut()
            .read_json()?;
        if let Some(err) = resp.get("error") {
            bail!("{method}: {err}");
        }
        Ok(resp["result"].clone())
    }

    pub fn accounts(&self, keys: &[Address]) -> Result<Vec<Option<RawAccount>>> {
        let list: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        let res = self.call(
            "getMultipleAccounts",
            json!([list, {"encoding": "base64", "commitment": "confirmed"}]),
        )?;
        res["value"]
            .as_array()
            .context("value")?
            .iter()
            .map(|v| {
                if v.is_null() {
                    return Ok(None);
                }
                Ok(Some(RawAccount {
                    owner: Address::from_str(v["owner"].as_str().context("owner")?)?,
                    lamports: v["lamports"].as_u64().context("lamports")?,
                    data: B64.decode(v["data"][0].as_str().context("data")?)?,
                }))
            })
            .collect()
    }

    pub fn account(&self, key: &Address) -> Result<RawAccount> {
        self.accounts(&[*key])?
            .remove(0)
            .with_context(|| format!("account {key} not found"))
    }

    pub fn latest_blockhash(&self) -> Result<Hash> {
        let res = self.call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))?;
        Ok(Hash::from_str(
            res["value"]["blockhash"].as_str().context("blockhash")?,
        )?)
    }

    /// The cluster's clock: the block time of the latest confirmed slot.
    pub fn now(&self) -> Result<i64> {
        let slot = self.call("getSlot", json!([{"commitment": "confirmed"}]))?;
        self.call("getBlockTime", json!([slot]))?
            .as_i64()
            .context("block time")
    }

    /// Simulates a signed transaction; returns its logs, or an error with them.
    pub fn simulate(&self, tx_base64: &str) -> Result<Vec<String>> {
        let res = self.call(
            "simulateTransaction",
            json!([tx_base64, {"encoding": "base64", "commitment": "confirmed", "sigVerify": true}]),
        )?;
        let logs: Vec<String> = res["value"]["logs"]
            .as_array()
            .map(|a| a.iter().filter_map(|l| l.as_str().map(String::from)).collect())
            .unwrap_or_default();
        if !res["value"]["err"].is_null() {
            bail!("simulation failed: {}\n{}", res["value"]["err"], logs.join("\n"));
        }
        Ok(logs)
    }

    pub fn send(&self, tx_base64: &str) -> Result<String> {
        let res = self.call(
            "sendTransaction",
            json!([tx_base64, {"encoding": "base64", "preflightCommitment": "confirmed", "maxRetries": 5}]),
        )?;
        Ok(res.as_str().context("signature")?.to_string())
    }

    pub fn confirmed(&self, signature: &str) -> Result<Option<Result<(), String>>> {
        let res = self.call("getSignatureStatuses", json!([[signature]]))?;
        let st = &res["value"][0];
        if st.is_null() {
            return Ok(None);
        }
        match st["confirmationStatus"].as_str() {
            Some("confirmed") | Some("finalized") => Ok(Some(if st["err"].is_null() {
                Ok(())
            } else {
                Err(st["err"].to_string())
            })),
            _ => Ok(None),
        }
    }
}
