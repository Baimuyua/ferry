//! Retry only idempotent reads on the selected asset. Never reconnect, restart
//! the job or replay a write when the outcome on the other end is unknown.
use crate::{Endpoint, stream::Stream};
use anyhow::{Context, Result, ensure};
use ferry_core::Stamp;
use ferry_ssh::{SftpMode, retryable_read};
use std::{
    io::SeekFrom,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};

const BACKOFF_MS: [u64; 2] = [150, 350];

pub(crate) struct Source<'a> {
    endpoint: &'a Endpoint,
    path: &'a str,
    stamp: Stamp,
    bastion: bool,
}

impl<'a> Source<'a> {
    pub fn new(endpoint: &'a Endpoint, path: &'a str, stamp: Stamp) -> Self {
        Self {
            endpoint,
            path,
            stamp,
            bastion: matches!(endpoint, Endpoint::Remote(r) if r.mode() == SftpMode::Bastion),
        }
    }

    pub fn block_size(&self) -> usize {
        if self.bastion { 32 * 1024 } else { 256 * 1024 }
    }

    pub async fn open(&self, pause: &AtomicBool) -> Result<Option<Box<dyn Stream>>> {
        let mut retries = 0;
        loop {
            match self.endpoint.reader(self.path).await {
                Ok(file) => return Ok(Some(file)),
                Err(error) => {
                    if !self.prepare_retry(error, None, retries, pause).await? {
                        return Ok(None);
                    }
                    retries += 1;
                }
            }
        }
    }

    /// The caller writes only complete blocks. read_exact can advance the file
    /// before returning an error, so always rewind to the last committed offset.
    pub async fn read(
        &self,
        file: &mut (impl AsyncRead + AsyncSeek + Unpin + Send + ?Sized),
        offset: u64,
        data: &mut [u8],
        pause: &AtomicBool,
    ) -> Result<bool> {
        let mut retries = 0;
        while let Err(error) = file.read_exact(data).await {
            if !self
                .prepare_retry(error.into(), Some(offset), retries, pause)
                .await?
            {
                return Ok(false);
            }
            file.seek(SeekFrom::Start(offset))
                .await
                .with_context(|| format!("无法重新定位「{}」到偏移 {offset} 字节", self.path))?;
            retries += 1;
        }
        Ok(true)
    }

    /// Ok(false) means the user paused while waiting for a retry.
    async fn prepare_retry(
        &self,
        error: anyhow::Error,
        offset: Option<u64>,
        retries: usize,
        pause: &AtomicBool,
    ) -> Result<bool> {
        let mut message = match offset {
            Some(n) => format!("读取文件「{}」失败，当前块起始偏移 {n} 字节", self.path),
            None => format!("打开文件「{}」失败", self.path),
        };
        if !self.bastion {
            return Err(error.context(message));
        }
        message.insert_str(0, "堡垒机");
        if retries > 0 {
            message.push_str(&format!("，已自动重试 {retries} 次"));
        }
        if !retryable_read(&error) {
            return Err(error.context(message));
        }
        if pause.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let Some(delay) = BACKOFF_MS.get(retries) else {
            message.push_str("。请确认终端仍连接到原资产，检查读取权限后再点「继续 / 重试」");
            return Err(error.context(message));
        };
        tokio::time::sleep(Duration::from_millis(*delay)).await;
        if pause.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let current = self
            .endpoint
            .stat(self.path)
            .await
            .with_context(|| format!("{message}。重试前无法核对文件信息"))?;
        ensure!(
            current == Some(self.stamp),
            "{message}。文件已变化或不存在，已停止重试，请重新创建传输"
        );
        Ok(!pause.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests;
