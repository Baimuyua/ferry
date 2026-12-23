use anyhow::{Result, ensure};
use russh::keys;
use std::{path::Path, process::Command};

pub fn make_key(path: &Path) -> Result<keys::PrivateKey> {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()?;
    ensure!(status.success(), "ssh-keygen failed");
    Ok(keys::load_secret_key(path, None)?)
}
