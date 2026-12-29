//! Attach one SFTP subsystem to an existing OpenSSH master. The terminal owns
//! the master, authentication and asset selection throughout its lifetime.
use crate::{SftpSession, sftp};
use anyhow::{Context, Result, bail};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io,
    process::{Child, Command},
    sync::oneshot,
    time::timeout,
};

pub(crate) struct Session {
    pub alias: String,
    _lifetime: oneshot::Sender<()>,
}

impl Session {
    fn supervise(alias: &str, mut child: Child) -> Self {
        // Dropping SftpSession closes the slave's stdin. Give ssh time to
        // finish normally, reaping only our own child even if it gets stuck.
        let (lifetime, dropped) = oneshot::channel();
        tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {}
                _ = dropped => {
                    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
                        let _ = child.kill().await;
                    }
                }
            }
        });
        Self {
            alias: alias.to_owned(),
            _lifetime: lifetime,
        }
    }
}

struct OpenSsh<'a> {
    alias: &'a str,
    config: Option<&'a Path>,
}

impl OpenSsh<'_> {
    fn command(&self) -> Command {
        let mut ssh = Command::new("/usr/bin/ssh");
        if let Some(config) = self.config {
            ssh.arg("-F").arg(config);
        }
        ssh.args([
            "-T",
            "-oBatchMode=yes",
            "-oControlMaster=no",
            "-oControlPersist=no",
            "-oClearAllForwardings=yes",
            "-oForwardAgent=no",
            "-oForwardX11=no",
            "-oPermitLocalCommand=no",
            "-oRemoteCommand=none",
            "-oStrictHostKeyChecking=yes",
            "-oUpdateHostKeys=no",
            // Without this guard, a missing socket (including a race after
            // -O check) would make ssh silently create a new connection.
            "-oProxyCommand=/usr/bin/false",
        ])
        .env("LC_ALL", "C")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .kill_on_drop(true);
        ssh
    }

    async fn check(&self) -> Result<()> {
        let alias = self.alias;
        let output = timeout(
            Duration::from_secs(5),
            self.command()
                .args(["-O", "check", "--", alias])
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .context("检查系统 SSH 会话超时，请确认终端中的堡垒机连接仍然可用")?
        .context("无法运行系统 SSH，请检查 /usr/bin/ssh")?;
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr);
            if reason.contains("No ControlPath") {
                bail!(
                    "SSH 别名「{alias}」未配置 ControlPath。请在 ~/.ssh/config 为此别名设置 ControlMaster 和 ControlPath，再执行 ssh {alias} 选择资产。"
                );
            }
            if reason.contains("Control socket") || reason.contains("mux_client") {
                bail!(
                    "未找到「{alias}」的可用 SSH 会话。请在终端执行 ssh {alias}，选好目标资产并保持窗口打开，再重试。"
                );
            }
            bail!(
                "无法检查「{alias}」的 SSH 会话。请在终端执行 ssh -O check {alias}，检查 SSH 配置和复用权限。"
            );
        }
        Ok(())
    }

    fn subsystem(&self) -> Result<Child> {
        self.command()
            .args(["-s", "--", self.alias, "sftp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("无法通过系统 SSH 启动 SFTP")
    }

    async fn open(&self) -> Result<(SftpSession, Session)> {
        self.check().await?;
        let mut child = self.subsystem()?;
        let reader = child.stdout.take().context("无法读取 SSH 输出")?;
        let writer = child.stdin.take().context("无法写入 SSH 输入")?;
        let hint = format!(
            "请确认终端 ssh {} 仍已连接、已选好资产，且该资产允许 SFTP。",
            self.alias
        );
        let sftp =
            sftp::initialize(io::join(reader, writer), sftp::SftpMode::Bastion, &hint).await?;
        Ok((sftp, Session::supervise(self.alias, child)))
    }
}

pub(crate) async fn connect(alias: &str) -> Result<(SftpSession, Session)> {
    OpenSsh {
        alias,
        config: None,
    }
    .open()
    .await
}

#[cfg(all(test, unix))]
mod tests;
