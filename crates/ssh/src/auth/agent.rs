use super::{
    Flow, Method,
    identity::{Identity, fingerprint},
};
use anyhow::{Context, Result};
use ferry_core::expand_home;
use russh::keys::agent::{AgentIdentity, client::AgentClient};
use std::collections::HashSet;
use std::{path::PathBuf, time::Duration};
use tokio::{net::UnixStream, time::timeout};

struct Agent {
    pub client: AgentClient<UnixStream>,
    pub identities: Vec<AgentIdentity>,
}

impl Flow<'_> {
    async fn socket(&self) -> Option<PathBuf> {
        match self.options.agent.as_deref() {
            Some(s) if s.eq_ignore_ascii_case("none") => None,
            Some("SSH_AUTH_SOCK" | "$SSH_AUTH_SOCK" | "${SSH_AUTH_SOCK}") | None => {
                #[cfg(target_os = "macos")]
                if self.login.use_system_agent && self.login.agent.is_none() {
                    // A Finder launch may not have inherited a shell's agent variable.
                    let output = timeout(
                        Duration::from_secs(2),
                        tokio::process::Command::new("/bin/launchctl")
                            .args(["getenv", "SSH_AUTH_SOCK"])
                            .kill_on_drop(true)
                            .output(),
                    )
                    .await
                    .ok()?
                    .ok()?;
                    let socket = PathBuf::from(std::str::from_utf8(&output.stdout).ok()?.trim());
                    return (output.status.success() && socket.is_absolute()).then_some(socket);
                }
                self.login.agent.clone()
            }
            Some(path) => {
                let path = expand_home(path, &self.login.home.to_string_lossy());
                let path = PathBuf::from(path);
                path.is_absolute().then_some(path)
            }
        }
    }

    async fn agent(&mut self) -> Option<Agent> {
        let path = self.socket().await?;
        let open = async {
            let mut client = AgentClient::connect_uds(path).await?;
            if let Some(binding) = self.client.agent_session_binding() {
                // Older and third-party agents may not implement this extension.
                // Never forward the agent or request that a restriction be removed.
                let _ = client.bind_session(binding, false).await;
            }
            let identities = client.request_identities().await?;
            Ok::<_, russh::keys::Error>(Agent { client, identities })
        };
        match timeout(Duration::from_secs(4), open).await {
            Ok(Ok(agent)) => Some(agent),
            _ => {
                self.notes.push("SSH Agent 不可用");
                None
            }
        }
    }
    pub(super) async fn try_agent(
        &mut self,
        files: &mut Vec<Identity>,
        tried: &mut HashSet<String>,
    ) -> Result<()> {
        let Some(mut agent) = self.agent().await else {
            return Ok(());
        };
        if agent.identities.is_empty() {
            return Ok(());
        }
        let mut candidates = std::mem::take(files);
        *files = tokio::task::spawn_blocking(move || {
            for file in &mut candidates {
                file.match_agent();
            }
            candidates
        })
        .await?;
        let rank = |id: &AgentIdentity| {
            files.iter().position(|file| {
                file.public
                    .as_ref()
                    .is_some_and(|pk| pk.key_data() == id.public_key().key_data())
            })
        };
        // A manually selected key restricts agent use to the matching identity.
        let only = self.options.identities_only
            || (!self.profile.key.is_empty() && !self.options.files.contains(&self.profile.key));
        if only {
            agent.identities.retain(|id| rank(id).is_some());
        }
        agent
            .identities
            .sort_by_key(|id| rank(id).unwrap_or(usize::MAX));
        for identity in agent.identities {
            let fp = fingerprint(&identity.public_key());
            let certificate = matches!(identity, AgentIdentity::Certificate { .. });
            if !certificate && tried.contains(&fp) {
                continue;
            }
            let hash = self.rsa(&identity.public_key()).await?;
            let sign = async {
                match identity {
                    AgentIdentity::PublicKey { key, .. } => {
                        self.client
                            .authenticate_publickey_with(
                                &self.profile.user,
                                key,
                                hash,
                                &mut agent.client,
                            )
                            .await
                    }
                    AgentIdentity::Certificate { certificate, .. } => {
                        self.client
                            .authenticate_certificate_with(
                                &self.profile.user,
                                certificate,
                                hash,
                                &mut agent.client,
                            )
                            .await
                    }
                }
            };
            let response = timeout(Duration::from_secs(90), sign)
                .await
                .context("等待 SSH Agent 确认超时")?;
            match response {
                Ok(r) => {
                    if !certificate {
                        tried.insert(fp);
                    }
                    if self.result(r, "SSH Agent") || !self.remaining.contains(&Method::PublicKey) {
                        break;
                    }
                }
                Err(_) => {
                    if !self.notes.contains(&"SSH Agent 签名失败") {
                        self.notes.push("SSH Agent 签名失败");
                    }
                }
            }
        }
        Ok(())
    }
}
