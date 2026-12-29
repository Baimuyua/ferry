use ferry_ssh::{Remote, SftpError, SftpMode, StatusCode};
use std::time::Duration;

/// Some gateways report only SSH_FX_FAILURE for OPENDIR. Ask for mode bits
/// once, only on failure, and keep the original error if LSTAT also fails.
pub(super) async fn explain(remote: &Remote, path: &str, error: SftpError) -> anyhow::Error {
    let mut message = format!("列出远程目录「{path}」失败");
    if let SftpError::Status(status) = &error
        && matches!(
            status.status_code,
            StatusCode::Failure | StatusCode::PermissionDenied
        )
    {
        let attrs =
            tokio::time::timeout(Duration::from_secs(2), remote.sftp.symlink_metadata(path)).await;
        let mode = attrs.ok().and_then(Result::ok).and_then(|m| m.permissions);
        message.push_str(&hint(mode, remote.mode()));
    }
    anyhow::Error::new(error).context(message)
}

fn hint(mode: Option<u32>, connection: SftpMode) -> String {
    let mut message = match mode.map(|m| m & 0o7777) {
        Some(0o700) => "。目录权限为 0700，通常仅所有者可访问".to_owned(),
        Some(bits) => format!("。目录权限为 {bits:04o}"),
        None => String::new(),
    };
    message.push_str(match connection {
        SftpMode::Bastion => {
            "。请检查所选资产账号是否有读取和进入目录的权限，以及堡垒机的 SFTP 访问策略"
        }
        SftpMode::Native => "。请检查登录账号是否有读取和进入目录的权限",
    });
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_reported_permissions_without_guessing_the_cause() {
        let private = hint(Some(0o040700), SftpMode::Bastion);
        assert!(private.contains("0700") && private.contains("所有者") && private.contains("资产"));
        let public = hint(Some(0o040755), SftpMode::Native);
        assert!(
            public.contains("0755") && !public.contains("堡垒机") && !public.contains("所有者")
        );
        let unknown = hint(None, SftpMode::Bastion);
        assert!(unknown.contains("SFTP") && !unknown.contains("0700") && !unknown.contains("拒绝"));
    }
}
