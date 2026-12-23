use crate::Endpoint;
use anyhow::Result;
use ferry_ssh::{FileAttributes, OpenFlags, RemoteFile};
use std::{future::Future, io::SeekFrom, pin::Pin};
use tokio::{
    fs,
    io::{AsyncRead, AsyncSeek, AsyncSeekExt, AsyncWrite, AsyncWriteExt},
};

pub(crate) trait Stream: AsyncRead + AsyncWrite + AsyncSeek + Unpin + Send {
    fn finish(&mut self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>>;
}
impl Stream for fs::File {
    fn finish(&mut self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.flush().await?;
            self.sync_all().await?;
            Ok(())
        })
    }
}
impl Stream for RemoteFile {
    fn finish(&mut self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.flush().await?;
            self.sync_all().await?;
            self.shutdown().await?;
            Ok(())
        })
    }
}

impl Endpoint {
    pub(crate) async fn reader(&self, path: &str) -> Result<Box<dyn Stream>> {
        Ok(match self {
            Self::Local => Box::new(fs::File::open(path).await?),
            Self::Remote(r) => Box::new(r.sftp.open(path).await?),
        })
    }
    pub(crate) async fn writer(&self, path: &str, resume: Option<u64>) -> Result<Box<dyn Stream>> {
        let mut writer: Box<dyn Stream> = match self {
            Self::Local => {
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(resume.is_none());
                #[cfg(unix)]
                options.mode(0o600);
                Box::new(options.open(path).await?)
            }
            Self::Remote(r) => {
                let mut flags = OpenFlags::WRITE;
                let mut attrs = FileAttributes::empty();
                if resume.is_none() {
                    flags |= OpenFlags::CREATE | OpenFlags::EXCLUDE;
                    attrs.permissions = Some(0o600);
                }
                Box::new(
                    r.sftp
                        .open_with_flags_and_attributes(path, flags, attrs)
                        .await?,
                )
            }
        };
        if let Some(offset) = resume {
            writer.seek(SeekFrom::Start(offset)).await?;
        }
        Ok(writer)
    }
}
