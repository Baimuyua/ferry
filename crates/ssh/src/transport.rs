use crate::{Login, SftpSession, TrustRequest, trust::Verifier};
use anyhow::{Context, Result, ensure};
use ferry_core::Profile;
use russh::client;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::time::timeout;
use zeroize::Zeroizing;

pub struct Transport {
    handle: client::Handle<Verifier>,
    pub authenticated_by: String,
    // Keep the outer connection alive while its forwarded channel is in use.
    _via: Option<Arc<Self>>,
}
impl Transport {
    pub async fn connect(
        profile: &Profile,
        secret: Zeroizing<String>,
        pin: Option<String>,
        via: Option<Arc<Self>>,
        prompt: impl FnOnce(TrustRequest) + Send + 'static,
    ) -> Result<Arc<Self>> {
        let mut login = Login::system(secret, |_| {})?;
        Self::connect_with(profile, &mut login, pin, via, prompt).await
    }
    pub async fn connect_with(
        profile: &Profile,
        login: &mut Login,
        pin: Option<String>,
        via: Option<Arc<Self>>,
        prompt: impl FnOnce(TrustRequest) + Send + 'static,
    ) -> Result<Arc<Self>> {
        profile.validate()?;
        ensure!(profile.jump.is_empty() == via.is_none(), "请检查跳板连接");
        let config = Arc::new(client::Config {
            keepalive_interval: Some(Duration::from_secs(20)),
            keepalive_max: 3,
            nodelay: true,
            ..Default::default()
        });
        let verifier = Verifier {
            address: profile.address(),
            pin,
            prompt: Some(Box::new(prompt)),
        };
        let connect = async {
            if let Some(bastion) = &via {
                let channel = bastion
                    .handle
                    .channel_open_direct_tcpip(
                        profile.host.clone(),
                        profile.port.into(),
                        "127.0.0.1",
                        0,
                    )
                    .await?;
                client::connect_stream(config, channel.into_stream(), verifier).await
            } else {
                client::connect(config, (profile.host.as_str(), profile.port), verifier).await
            }
        };
        let mut handle = timeout(Duration::from_secs(100), connect)
            .await
            .context("SSH 连接或主机确认超时")??;
        let authenticated_by = login.authenticate(profile, &mut handle).await?;
        Ok(Arc::new(Self {
            handle,
            authenticated_by,
            _via: via,
        }))
    }
    pub fn online(&self) -> bool {
        !self.handle.is_closed()
    }
}

pub struct Remote {
    pub id: String,
    pub transport: Arc<Transport>,
    pub sftp: SftpSession,
}
impl Remote {
    pub async fn start(id: String, transport: Arc<Transport>) -> Result<Arc<Self>> {
        let sftp = timeout(Duration::from_secs(20), async {
            let channel = transport.handle.channel_open_session().await?;
            channel.request_subsystem(true, "sftp").await?;
            let session = SftpSession::new(channel.into_stream()).await?;
            session.set_timeout(30);
            Ok::<_, anyhow::Error>(session)
        })
        .await
        .context("启动 SFTP 子系统超时")??;
        Ok(Arc::new(Self {
            id,
            transport,
            sftp,
        }))
    }
    pub async fn latency(&self) -> Result<u64> {
        let before = Instant::now();
        self.sftp.canonicalize(".").await?;
        Ok(u64::try_from(before.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
}
