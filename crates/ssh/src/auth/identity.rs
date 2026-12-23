use super::{Challenge, Flow, Method, NETWORK, Secret};
use anyhow::{Context, Result};
use ferry_core::{AuthOptions, expand_home};
use russh::keys::{self, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::time::timeout;
use zeroize::Zeroizing;

// OpenSSH's standard filenames, not a directory scan. Hardware keys are usable via an agent.
const DEFAULTS: &[&str] = &[
    "id_rsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ecdsa384_sk",
    "id_ed25519",
    "id_ed25519_sk",
    "id_mldsa44_ed25519",
    "id_mldsa87_p384",
];

fn paths(opts: &AuthOptions, key: &str, home: &Path) -> Vec<PathBuf> {
    let mut files = opts
        .files
        .iter()
        .filter(|s| !s.eq_ignore_ascii_case("none"))
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if !key.is_empty() {
        let explicit = PathBuf::from(expand_home(key, &home.to_string_lossy()));
        if files.first() != Some(&explicit) {
            return vec![explicit];
        }
    }
    if opts.files.is_empty() {
        files = DEFAULTS
            .iter()
            .map(|file| home.join(".ssh").join(file))
            .collect();
    }
    files
}

pub(super) struct Identity {
    path: PathBuf,
    pub(super) public: Option<PublicKey>,
    present: bool,
}

fn private_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return false;
        }
    }
    true
}

impl Identity {
    fn find(path: PathBuf) -> Option<Self> {
        let present = path.is_file();
        let mut companion = path.as_os_str().to_owned();
        companion.push(".pub");
        let companion = PathBuf::from(companion);
        let public = if path.extension().is_some_and(|s| s == "pub") && present {
            keys::load_public_key(&path).ok()
        } else if companion.is_file() {
            keys::load_public_key(companion).ok()
        } else {
            None
        };
        (present || public.is_some()).then_some(Self {
            path,
            public,
            present,
        })
    }

    // OpenSSH private-key envelopes contain a public key even before decryption.
    pub(super) fn match_agent(&mut self) {
        if self.public.is_none()
            && private_file(&self.path)
            && let Ok(data) = fs::read_to_string(&self.path)
        {
            let data = Zeroizing::new(data);
            self.public = PrivateKey::from_openssh(data.as_str())
                .ok()
                .map(|k| k.public_key().clone());
        }
    }
}

pub(super) fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

impl Flow<'_> {
    pub(super) async fn rsa(&self, key: &PublicKey) -> Result<Option<HashAlg>> {
        if !key.algorithm().is_rsa() {
            return Ok(None);
        }
        Ok(Some(
            self.client
                .best_supported_rsa_hash()
                .await?
                .flatten()
                .unwrap_or(HashAlg::Sha256),
        ))
    }

    async fn read_key(&mut self, file: &Identity) -> Result<Option<(PrivateKey, Option<Secret>)>> {
        let path = file.path.clone();
        let first = tokio::task::spawn_blocking(move || {
            if !private_file(&path) {
                return Err(keys::Error::CouldNotReadKey);
            }
            keys::load_secret_key(path, None)
        })
        .await?;
        match first {
            Ok(key) => return Ok(Some((key, None))),
            Err(keys::Error::KeyIsEncrypted) => {}
            Err(_) => {
                self.notes.push("私钥不可读，请检查格式和文件权限");
                return Ok(None);
            }
        }
        let explicit = !self.profile.key.is_empty()
            && file.path
                == Path::new(&expand_home(
                    &self.profile.key,
                    &self.login.home.to_string_lossy(),
                ));
        let supplied = if explicit {
            self.login.credential().await?
        } else {
            None
        };
        let pass = match supplied {
            Some(s) => s,
            None if self.options.batch => return Ok(None),
            None => {
                self.login
                    .ask_one(
                        Challenge::Passphrase,
                        format!(
                            "{}\n仅在本机解锁该私钥。留空可跳过此密钥。",
                            file.path.display()
                        ),
                        "私钥口令",
                    )
                    .await?
            }
        };
        if pass.is_empty() {
            return Ok(None);
        }
        let path = file.path.clone();
        let (loaded, pass) = tokio::task::spawn_blocking(move || {
            let key = keys::load_secret_key(path, Some(pass.as_str()));
            (key, pass)
        })
        .await?;
        match loaded {
            Ok(key) => Ok(Some((key, explicit.then_some(pass)))),
            Err(_) => {
                self.notes.push("未能解锁私钥，请检查口令");
                Ok(None)
            }
        }
    }

    pub(super) async fn public_keys(&mut self) -> Result<()> {
        let paths = paths(&self.options, &self.profile.key, &self.login.home);
        let mut files = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .filter_map(Identity::find)
                .collect::<Vec<_>>()
        })
        .await?;
        let mut tried = HashSet::new();
        let before = self.accepted.len();
        self.try_agent(&mut files, &mut tried).await?;
        if self.accepted.len() != before {
            return Ok(());
        }
        for file in files {
            if !self.remaining.contains(&Method::PublicKey) {
                break;
            }
            if !file.present
                || file
                    .public
                    .as_ref()
                    .is_some_and(|k| tried.contains(&fingerprint(k)))
            {
                continue;
            }
            let Some((key, credential)) = self.read_key(&file).await? else {
                continue;
            };
            if !tried.insert(fingerprint(key.public_key())) {
                continue;
            }
            let hash = self.rsa(key.public_key()).await?;
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            let outcome = timeout(
                NETWORK,
                self.client.authenticate_publickey(&self.profile.user, key),
            )
            .await
            .context("等待公钥认证超时")??;
            if self.result(outcome, "私钥") {
                if credential.is_some() {
                    self.candidate = credential;
                }
                return Ok(());
            }
        }
        if tried.is_empty() {
            self.notes.push("没有可用的私钥或 Agent 身份");
        } else {
            self.notes.push("服务器未接受公钥");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_or_configured_files_only() {
        let home = Path::new("/home/demo");
        let mut opts = AuthOptions::default();
        let default = paths(&opts, "", home);
        assert!(default.contains(&home.join(".ssh/id_ed25519")));
        assert!(default.contains(&home.join(".ssh/id_rsa")));
        opts.files = vec!["none".into()];
        assert!(paths(&opts, "", home).is_empty());
        assert_eq!(paths(&opts, "~/key", home), [home.join("key")]);
        opts.files = vec!["/first".into(), "/second".into()];
        assert_eq!(paths(&opts, "/first", home).len(), 2);
        assert_eq!(
            paths(&opts, "/different", home),
            [PathBuf::from("/different")]
        );
    }
}
