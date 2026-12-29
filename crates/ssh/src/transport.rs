use crate::{Login, SftpSession, TrustRequest, bastion, sftp, trust::Verifier};
use anyhow::{Context, Result, ensure};
use ferry_core::Profile;
use russh::{ChannelMsg, client};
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
        ensure!(
            profile.bastion_alias.is_none(),
            "堡垒机连接仅支持复用系统 SSH 会话，不能作为普通跳板"
        );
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

enum Link {
    Native(Arc<Transport>),
    Bastion(bastion::Session),
}

pub struct Remote {
    pub id: String,
    pub sftp: SftpSession,
    link: Link,
}

impl Remote {
    pub async fn start(id: String, transport: Arc<Transport>) -> Result<Arc<Self>> {
        // request_subsystem queues the request. Check its reply before switching
        // to byte-stream mode, which discards SSH success and failure messages.
        let stream = timeout(Duration::from_secs(20), async {
            let mut channel = transport
                .handle
                .channel_open_session()
                .await
                .context("SSH 认证已通过，但无法打开文件传输通道")?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .context("无法发送 SFTP 启动请求")?;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => return Ok(channel.into_stream()),
                    Some(ChannelMsg::Failure) => {
                        anyhow::bail!("服务器拒绝启动 SFTP。{}", sftp::DIRECT_HINT)
                    }
                    Some(ChannelMsg::Data { .. }) => {
                        anyhow::bail!("服务器没有返回预期的 SFTP 响应。{}", sftp::DIRECT_HINT)
                    }
                    None
                    | Some(
                        ChannelMsg::Eof
                        | ChannelMsg::Close
                        | ChannelMsg::ExitStatus { .. }
                        | ChannelMsg::ExitSignal { .. },
                    ) => anyhow::bail!("启动 SFTP 时通道已中断。{}", sftp::DIRECT_HINT),
                    _ => {}
                }
            }
        })
        .await
        .with_context(|| format!("等待服务器确认 SFTP 请求超时。{}", sftp::DIRECT_HINT))??;
        let sftp = sftp::initialize(stream, sftp::SftpMode::Native, sftp::DIRECT_HINT).await?;
        Ok(Arc::new(Self {
            id,
            sftp,
            link: Link::Native(transport),
        }))
    }

    pub async fn reuse(profile: &Profile) -> Result<Arc<Self>> {
        profile.validate()?;
        let alias = profile
            .bastion_alias
            .as_deref()
            .context("请填写堡垒机的 SSH 别名")?;
        let (sftp, session) = bastion::connect(alias).await?;
        Ok(Arc::new(Self {
            id: profile.id.clone(),
            sftp,
            link: Link::Bastion(session),
        }))
    }

    pub fn mode(&self) -> sftp::SftpMode {
        match &self.link {
            Link::Native(_) => sftp::SftpMode::Native,
            Link::Bastion(_) => sftp::SftpMode::Bastion,
        }
    }

    pub fn transport(&self) -> Option<&Arc<Transport>> {
        match &self.link {
            Link::Native(t) => Some(t),
            Link::Bastion(_) => None,
        }
    }

    pub fn authenticated_by(&self) -> &str {
        match &self.link {
            Link::Native(t) => &t.authenticated_by,
            Link::Bastion(_) => "堡垒机 · 已复用系统 SSH 会话",
        }
    }

    pub async fn latency(&self) -> Result<u64> {
        let before = Instant::now();
        if let Err(error) = self.sftp.canonicalize(".").await {
            let reason = sftp::describe_error(&error.into());
            match &self.link {
                Link::Bastion(session) => anyhow::bail!(
                    "无法查询远程目录 · {reason} 请在终端检查 ssh {} 并确认已选好资产。",
                    session.alias
                ),
                Link::Native(_) => anyhow::bail!("无法查询远程目录 · {reason}"),
            }
        }
        Ok(u64::try_from(before.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
}
