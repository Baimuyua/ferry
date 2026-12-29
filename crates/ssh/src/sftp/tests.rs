use super::*;
use russh_sftp::{
    protocol::{Data, FileAttributes, Handle, OpenFlags, SftpHandle, SftpString, Status},
    server::{self, StatusReply},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::io::AsyncReadExt;

#[test]
fn connection_errors_are_actionable_in_nested_file_operations() {
    for reason in [
        "sender dropped",
        "session closed",
        "SendError: channel closed",
    ] {
        let e = SftpError::UnexpectedBehavior(reason.into());
        let io: std::io::Error = e.into();
        let error = anyhow::Error::new(io).context("读取 /a，已重试 1 次");
        let message = describe_error(&error);
        assert!(message.contains("重新连接") && message.contains("读取 /a，已重试 1 次"));
        assert!(!message.contains(reason));
    }
    let timeout: std::io::Error = SftpError::Timeout.into();
    let error = anyhow::Error::new(timeout)
        .context("偏移 32768 字节")
        .context("读取 /b");
    let message = describe_error(&error);
    assert!(message.contains("/b") && message.contains("32768") && message.contains("超时"));
    let other = anyhow!("permission denied").context("读取文件");
    assert_eq!(describe_error(&other), "读取文件: permission denied");
}

#[test]
fn only_bastion_limits_the_read_window() {
    let default = Config::default();
    let native = SftpMode::Native.config();
    assert_eq!(native.max_concurrent_reads, default.max_concurrent_reads);
    assert!(native.max_concurrent_reads > 1);
    assert_eq!(SftpMode::Bastion.config().max_concurrent_reads, 1);
    for cfg in [native, SftpMode::Bastion.config()] {
        assert_eq!(cfg.max_packet_len, default.max_packet_len);
        assert_eq!(cfg.max_concurrent_writes, default.max_concurrent_writes);
        assert_eq!(cfg.max_write_packet_len, default.max_write_packet_len);
    }
}

struct Asset(Arc<AtomicUsize>);

impl server::Handler for Asset {
    type Error = StatusReply;

    fn unimplemented(&self) -> StatusReply {
        StatusCode::OpUnsupported.into()
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        _: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusReply> {
        match filename.as_str() {
            "busy" => Err(StatusCode::Failure.with_message("General failure")),
            "private" => Err(StatusCode::PermissionDenied.with_message("General failure")),
            _ => Ok(Handle {
                id,
                handle: filename.into(),
            }),
        }
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusReply> {
        self.0.fetch_add(1, Ordering::SeqCst);
        if handle.as_bytes() == b"fail" {
            return Err(StatusCode::Failure.with_message("General failure"));
        }
        if offset >= 89_225 {
            return Err(StatusCode::Eof.into());
        }
        let size = (89_225 - offset).min(u64::from(len)).min(64_512);
        Ok(Data {
            id,
            data: vec![b'x'; size as usize],
        })
    }

    async fn close(&mut self, _: u32, _: SftpHandle) -> Result<Status, StatusReply> {
        Err(StatusCode::Ok.into())
    }
}

async fn session(mode: SftpMode) -> Result<(SftpSession, Arc<AtomicUsize>)> {
    let (client, server) = tokio::io::duplex(256 * 1024);
    let reads = Arc::new(AtomicUsize::new(0));
    server::run(server, Asset(reads.clone())).await;
    Ok((initialize(client, mode, "test").await?, reads))
}

#[tokio::test]
async fn only_bastion_stops_prefetching_past_the_last_block() -> Result<()> {
    for (mode, expected) in [
        (SftpMode::Native, 1 + Config::default().max_concurrent_reads),
        (SftpMode::Bastion, 2),
    ] {
        let (session, reads) = session(mode).await?;
        let mut file = session.open("data").await?;
        let mut bytes = vec![0; 89_225];
        file.read_exact(&mut bytes).await?;
        // CLOSE follows all the already queued READs on this ordered stream.
        file.close().await?;
        assert!(bytes.iter().all(|&b| b == b'x'));
        assert_eq!(reads.load(Ordering::SeqCst), expected);
    }
    Ok(())
}

#[tokio::test]
async fn distinguishes_status_codes_and_plain_read_errors() -> Result<()> {
    let (session, _) = session(SftpMode::Bastion).await?;
    let busy = session.open("busy").await.err().unwrap();
    assert!(retryable_read(&busy.into()));
    let denied = session.open("private").await.err().unwrap().into();
    assert!(!retryable_read(&denied));
    assert!(describe_error(&denied).contains("权限"));
    let mut file = session.open("fail").await?;
    let failed = file.read_exact(&mut [0; 4]).await.unwrap_err().into();
    assert!(retryable_read(&failed));
    assert!(describe_error(&failed).contains("General failure"));
    Ok(())
}
