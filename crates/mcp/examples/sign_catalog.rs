//! Signs `registry/mcp-servers.json` with the MCP catalog key.
//!
//! ```text
//! cargo run -p buro-mcp --example sign_catalog -- <secret-key-file> [--generate]
//! ```
//!
//! `--generate` creates a new key pair: the secret key goes to the given
//! file (keep it out of the repository) and the public key is printed, to
//! be pasted into `CATALOG_PUBLIC_KEY`.

use std::io::Cursor;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let key_path = PathBuf::from(
        args.next()
            .ok_or("usage: sign_catalog <secret-key-file> [--generate]")?,
    );
    let generate = args.next().as_deref() == Some("--generate");
    let sk = if generate {
        if key_path.exists() {
            return Err("the key file already exists; refusing to overwrite it".into());
        }
        let kp = minisign::KeyPair::generate_unencrypted_keypair()?;
        if let Some(dir) = key_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&key_path, kp.sk.to_box(None)?.to_string())?;
        println!("public key: {}", kp.pk.to_base64());
        kp.sk
    } else {
        let text = std::fs::read_to_string(&key_path)?;
        minisign::SecretKeyBox::from_string(&text)?.into_unencrypted_secret_key()?
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../registry");
    let body = std::fs::read(root.join("mcp-servers.json"))?;
    let sig = minisign::sign(None, &sk, Cursor::new(body), Some("BURO MCP catalog"), None)?;
    std::fs::write(root.join("mcp-servers.json.minisig"), sig.into_string())?;
    println!("signed registry/mcp-servers.json");
    Ok(())
}
