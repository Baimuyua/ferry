use super::*;
use ferry_ssh::{SftpError, describe_error};
use std::{
    io::{self, Cursor},
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::ReadBuf;

/// Fail after returning some bytes from the middle of a block. Record the
/// actual restart positions so an extra seek or a skipped prefix is visible.
struct Faults {
    file: Cursor<Vec<u8>>,
    at: u64,
    failures: Vec<io::Error>,
    seeks: Vec<u64>,
}

impl AsyncRead for Faults {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let pos = self.file.position();
        if pos == self.at
            && let Some(error) = self.failures.pop()
        {
            return Poll::Ready(Err(error));
        }
        let bytes = &self.file.get_ref()[pos as usize..];
        let mut len = bytes.len().min(buf.remaining());
        if pos < self.at {
            len = len.min((self.at - pos) as usize);
        }
        buf.put_slice(&bytes[..len]);
        self.file.set_position(pos + len as u64);
        Poll::Ready(Ok(()))
    }
}

impl AsyncSeek for Faults {
    fn start_seek(mut self: Pin<&mut Self>, pos: SeekFrom) -> io::Result<()> {
        let offset = io::Seek::seek(&mut self.file, pos)?;
        self.seeks.push(offset);
        Ok(())
    }

    fn poll_complete(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<u64>> {
        Poll::Ready(Ok(self.file.position()))
    }
}

const OFFSET: u64 = 32 * 1024;

async fn fixture(path: &str, failures: Vec<io::Error>) -> Result<(Source<'_>, Faults)> {
    let bytes = (0..89_225).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    std::fs::write(path, &bytes)?;
    let stamp = Endpoint::Local.stat(path).await?.unwrap();
    // Local metadata lets the test change the source during a retry.
    let mut source = Source::new(&Endpoint::Local, path, stamp);
    source.bastion = true;
    let mut file = Cursor::new(bytes);
    file.set_position(OFFSET);
    Ok((
        source,
        Faults {
            file,
            at: 64_512,
            failures,
            seeks: vec![],
        },
    ))
}

fn failure() -> io::Error {
    io::Error::other("General failure")
}

#[tokio::test]
async fn partial_read_restarts_the_block_without_replaying_the_prefix() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("payload");
    let (source, mut file) = fixture(
        path.to_str().unwrap(),
        vec![SftpError::Timeout.into(), failure()],
    )
    .await?;
    assert_eq!(source.block_size(), 32 * 1024);
    let mut output = file.file.get_ref()[..OFFSET as usize].to_vec();
    let pause = AtomicBool::new(false);
    let mut buf = vec![0; source.block_size()];
    while output.len() < source.stamp.size as usize {
        let len = buf.len().min(source.stamp.size as usize - output.len());
        assert!(
            source
                .read(&mut file, output.len() as u64, &mut buf[..len], &pause)
                .await?
        );
        output.extend_from_slice(&buf[..len]);
    }
    assert_eq!(file.seeks, [OFFSET, OFFSET]);
    assert_eq!(output, *file.file.get_ref());
    Ok(())
}

#[tokio::test]
async fn persistent_failure_reports_path_offset_and_retry_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fail.json");
    let (source, mut file) = fixture(
        path.to_str().unwrap(),
        vec![failure(), failure(), failure()],
    )
    .await?;
    let mut buf = vec![0; source.block_size()];
    let error = source
        .read(&mut file, OFFSET, &mut buf, &AtomicBool::new(false))
        .await
        .unwrap_err();
    let message = describe_error(&error);
    for word in [
        "读取文件",
        "fail.json",
        "32768",
        "已自动重试 2 次",
        "General failure",
    ] {
        assert!(message.contains(word), "{message}");
    }
    assert_eq!(file.seeks, [OFFSET, OFFSET]);
    Ok(())
}

#[tokio::test]
async fn changed_file_or_pause_prevents_the_next_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("changed");
    let (source, mut file) = fixture(path.to_str().unwrap(), vec![failure()]).await?;
    let pause = AtomicBool::new(false);
    let mut buf = vec![0; source.block_size()];
    std::fs::write(&path, "different")?;
    let error = source
        .read(&mut file, OFFSET, &mut buf, &pause)
        .await
        .unwrap_err();
    assert!(describe_error(&error).contains("文件已变化"));
    assert!(file.seeks.is_empty());

    let (source, mut file) = fixture(path.to_str().unwrap(), vec![failure()]).await?;
    let (result, ()) = tokio::join!(source.read(&mut file, OFFSET, &mut buf, &pause), async {
        tokio::task::yield_now().await;
        pause.store(true, Ordering::Relaxed);
    },);
    assert!(!result?);
    assert!(file.seeks.is_empty());
    Ok(())
}

#[tokio::test]
async fn permanent_failures_and_standard_reads_never_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("denied");
    for (bastion, error, hint) in [
        (true, io::Error::other("Permission denied"), "权限"),
        (true, io::Error::other("No such file"), "不存在"),
        (
            true,
            SftpError::UnexpectedBehavior("sender dropped".into()).into(),
            "重新连接",
        ),
        (false, failure(), "General failure"),
    ] {
        let (mut source, mut file) = fixture(path.to_str().unwrap(), vec![error]).await?;
        if !bastion {
            source = Source::new(&Endpoint::Local, source.path, source.stamp);
            assert_eq!(source.block_size(), 256 * 1024);
        }
        let mut buf = vec![0; 32 * 1024];
        let error = source
            .read(&mut file, OFFSET, &mut buf, &AtomicBool::new(false))
            .await
            .unwrap_err();
        let message = describe_error(&error);
        assert!(
            message.contains(hint) && !message.contains("自动重试"),
            "{message}"
        );
        assert!(file.seeks.is_empty());
    }
    Ok(())
}
