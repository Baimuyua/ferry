use anyhow::Result;
use ferry_core::Profile;
use keyring::{Entry, Error};
use zeroize::Zeroizing;

fn entry(profile: &Profile) -> Result<Entry> {
    Ok(Entry::new("app.ferry.sftp", &profile.identity())?)
}
pub fn read(profile: &Profile) -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(entry(profile)?.get_password()?))
}
pub fn write(profile: &Profile, secret: &str) -> Result<()> {
    Ok(entry(profile)?.set_password(secret)?)
}
pub fn forget(profile: &Profile) -> Result<()> {
    match entry(profile)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "creates a single disposable macOS Keychain entry"]
    fn native_credential_round_trip() -> Result<()> {
        let profile = Profile {
            user: "ferry-test".into(),
            host: "loopback.invalid".into(),
            ..Profile::default()
        };
        let value = Zeroizing::new(ferry_core::new_id());
        write(&profile, &value)?;
        let matches = read(&profile).is_ok_and(|v| v == value);
        forget(&profile)?;
        assert!(matches);
        assert!(matches!(
            entry(&profile)?.get_password(),
            Err(Error::NoEntry)
        ));
        Ok(())
    }
}
