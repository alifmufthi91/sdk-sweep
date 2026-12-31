//! Makes the key for updates, and signs installers with it. `installer/build.ps1` runs this.
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use ed25519_dalek::{Signer, SigningKey};
use sweep_update::{KEY, Release, Version, hex, unhex};

const HELP: &str = "\
sign new-key FILE                          makes a private key and shows the public one
sign release KEY VERSION INSTALLER OUTPUT  writes the signed text about an installer
Keep the private key secret and have a copy of it. Without it nobody gets updates any more.";

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["new-key", file] => {
            let mut seed = [0; 32];
            getrandom::fill(&mut seed)?;
            // Never replaces a key.
            let mut file = OpenOptions::new().write(true).create_new(true).open(file)?;
            writeln!(file, "{}", hex(&seed))?;
            file.sync_all()?;
            println!("{}", hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()));
        }
        ["release", key, version, installer, output] => {
            let seed = unhex(std::fs::read_to_string(key)?.trim()).ok_or("This is not a key.")?;
            let key = SigningKey::from_bytes(&seed);
            let public = key.verifying_key().to_bytes();
            // A test may sign with a key of its own.
            if public != KEY && std::env::var_os("SWEEP_TEST_KEY").is_none() {
                return Err("SDK Sweep doesn't know this key, so nobody could install the update.".into());
            }
            let version = Version::parse(version).ok_or("The version has to look like 1.2.3.")?;
            let text = Release::describe(version, Path::new(installer))?;
            let text = format!("{text}signature: {}\n", hex(&key.sign(text.as_bytes()).to_bytes()));
            Release::read(&text, &public)?;
            std::fs::write(output, text)?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
