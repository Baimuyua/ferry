use crate::{SftpError, SftpSession, StatusCode};
use anyhow::{Result, anyhow};
use russh_sftp::client::Config;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};

pub(crate) const DIRECT_HINT: &str =
    "请确认服务器允许 SFTP。若登录后需要选择资产，请改用「堡垒机」模式。";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SftpMode {
    Native,
    Bastion,
}

impl SftpMode {
    fn config(self) -> Config {
        match self {
            Self::Native => Config::default(),
            // max_packet_len also limits incoming directory listings. Only
            // change the per-file read window here, not the packet ceiling.
            Self::Bastion => Config {
                max_concurrent_reads: 1,
                ..Config::default()
            },
        }
    }
}

fn interrupted(error: &SftpError) -> bool {
    matches!(error, SftpError::UnexpectedBehavior(reason)
        if matches!(reason.as_str(), "sender dropped" | "session closed")
            || reason.starts_with("SendError:") || reason.starts_with("RecvError:"))
}

fn generic_failure(message: &str) -> bool {
    let message = message.trim();
    message.eq_ignore_ascii_case("general failure") || message.eq_ignore_ascii_case("failure")
}

fn sftp_error<'a>(cause: &'a (dyn std::error::Error + 'static)) -> Option<&'a SftpError> {
    cause.downcast_ref::<SftpError>().or_else(|| {
        cause
            .downcast_ref::<io::Error>()?
            .get_ref()?
            .downcast_ref::<SftpError>()
    })
}

/// Only for read-only operations. russh-sftp 4 returns the status code for
/// OPEN, but only an io::Error containing the server message for a failed READ.
pub fn retryable_read(error: &anyhow::Error) -> bool {
    let cause = error.root_cause();
    match sftp_error(cause) {
        Some(SftpError::Timeout) => true,
        Some(SftpError::Status(s)) => {
            s.status_code == StatusCode::Failure
                && (s.error_message.is_empty() || generic_failure(&s.error_message))
        }
        Some(_) => false,
        None => cause
            .downcast_ref::<io::Error>()
            .is_some_and(|e| match e.kind() {
                io::ErrorKind::TimedOut
                | io::ErrorKind::Interrupted
                | io::ErrorKind::WouldBlock => true,
                io::ErrorKind::Other => generic_failure(&e.to_string()),
                _ => false,
            }),
    }
}

fn reason(cause: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    let denied = "服务器拒绝访问，请检查当前账号的权限。";
    let missing = "远程文件或目录不存在，请刷新后重试。";
    let disconnected = "SFTP 会话已中断，请重新连接后再试。";
    let timeout = "SFTP 请求超时，请检查网络和远程会话。";
    match sftp_error(cause) {
        Some(e) if interrupted(e) => Some(disconnected),
        Some(SftpError::Timeout) => Some(timeout),
        Some(SftpError::Status(s)) => match s.status_code {
            StatusCode::PermissionDenied => Some(denied),
            StatusCode::NoSuchFile => Some(missing),
            StatusCode::NoConnection | StatusCode::ConnectionLost => Some(disconnected),
            StatusCode::Failure
                if s.error_message.is_empty() || generic_failure(&s.error_message) =>
            {
                Some("服务器未说明具体原因（SFTP 状态码 4）。")
            }
            _ => None,
        },
        None => {
            let error = cause.downcast_ref::<io::Error>()?;
            if error.kind() != io::ErrorKind::Other {
                return None;
            }
            let text = error.to_string();
            if generic_failure(&text) {
                Some("服务器未说明具体原因（General failure）。")
            } else if text.eq_ignore_ascii_case("permission denied") {
                Some(denied)
            } else if text.eq_ignore_ascii_case("no such file") {
                Some(missing)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Translate internal errors without losing the operation, path or retry count.
pub fn describe_error(error: &anyhow::Error) -> String {
    for (depth, cause) in error.chain().enumerate() {
        let Some(message) = reason(cause) else {
            continue;
        };
        let mut parts: Vec<_> = error.chain().take(depth).map(ToString::to_string).collect();
        parts.push(message.to_owned());
        return parts.join(" · ");
    }
    format!("{error:#}")
}

pub(crate) async fn initialize(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    mode: SftpMode,
    hint: &str,
) -> Result<SftpSession> {
    let start = SftpSession::new_with_config(stream, mode.config());
    let session = match timeout(Duration::from_secs(20), start).await {
        Ok(Ok(session)) => session,
        Err(_) | Ok(Err(SftpError::Timeout)) => return Err(anyhow!("SFTP 初始化超时。{hint}")),
        Ok(Err(e)) if interrupted(&e) => return Err(anyhow!("SFTP 初始化时通道已中断。{hint}")),
        Ok(Err(e)) => return Err(anyhow!("SFTP 初始化失败 · {e}。{hint}")),
    };
    session.set_timeout(30);
    Ok(session)
}

#[cfg(test)]
mod tests;
