//! little-alexey-sigcheck <file> <file.sig> <key.pub>
//! The .sig and .pub are what the Tauri CLI writes (base64 of the minisign text); verification is
//! the one tauri-plugin-updater performs before it installs anything. Exit code 0 only if valid.
use base64::Engine;

fn decode(text: &str, what: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|error| format!("{what}: not base64 ({error})"))?;
    String::from_utf8(bytes).map_err(|_| format!("{what}: not text"))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 4 {
        return Err("usage: little-alexey-sigcheck <file> <file.sig> <key.pub>".into());
    }
    let data = std::fs::read(&args[1]).map_err(|error| format!("{}: {error}", args[1]))?;
    let signature = std::fs::read_to_string(&args[2]).map_err(|error| format!("{}: {error}", args[2]))?;
    let key = std::fs::read_to_string(&args[3]).map_err(|error| format!("{}: {error}", args[3]))?;
    let key = minisign_verify::PublicKey::decode(&decode(&key, "public key")?).map_err(|error| format!("public key: {error}"))?;
    let signature = minisign_verify::Signature::decode(&decode(&signature, "signature")?).map_err(|error| format!("signature: {error}"))?;
    key.verify(&data, &signature, true).map_err(|error| format!("signature does not match: {error}"))
}

fn main() {
    match run() {
        Ok(()) => println!("VALID"),
        Err(error) => {
            println!("INVALID: {error}");
            std::process::exit(1);
        }
    }
}
