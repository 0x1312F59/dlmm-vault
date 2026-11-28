//! Builds the vault's Anchor IDL the way `anchor build` does (compiling the program with the
//! `idl-build` feature and collecting what it prints), without needing the Anchor CLI.
//!
//! ```text
//! cargo run -p idl     # writes idls/dlmm_vault.json and app/src/idl/dlmm_vault.json
//! ```

use anchor_lang_idl::build::IdlBuilder;
use anyhow::Result;
use std::path::PathBuf;

fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let idl = IdlBuilder::new()
        .program_path(root.join("programs/dlmm-vault"))
        .skip_lint(false)
        .build()?;
    let json = serde_json::to_string_pretty(&idl)? + "\n";
    for out in ["idls/dlmm_vault.json", "app/src/idl/dlmm_vault.json"] {
        std::fs::write(root.join(out), &json)?;
        println!("wrote {out}");
    }
    Ok(())
}
