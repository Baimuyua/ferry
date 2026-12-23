use crate::Endpoint;
use anyhow::{Context, Result, ensure};
use ferry_core::{Kind, Stamp, join, new_id, parent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const LIMIT: u64 = 2 * 1024 * 1024;
#[derive(Clone)]
pub struct Document {
    pub path: String,
    pub text: String,
    pub endpoint: Endpoint,
    stamp: Stamp,
}
impl Document {
    pub async fn read(endpoint: Endpoint, path: String) -> Result<Self> {
        let stamp = endpoint.stat(&path).await?.context("文件已不存在")?;
        ensure!(
            stamp.kind == Kind::File && stamp.size <= LIMIT,
            "只能编辑 2 MiB 以内的普通文本"
        );
        let mut text = String::new();
        endpoint
            .reader(&path)
            .await?
            .take(LIMIT + 1)
            .read_to_string(&mut text)
            .await
            .context("文件不是 UTF-8 文本")?;
        ensure!(
            text.len() as u64 <= LIMIT && !text.contains('\0'),
            "文件太大或包含二进制内容"
        );
        Ok(Self {
            path,
            text,
            endpoint,
            stamp,
        })
    }
    pub async fn save(&self, text: &str) -> Result<()> {
        ensure!(text.len() as u64 <= LIMIT, "内容超过 2 MiB");
        let temp = join(&parent(&self.path), &format!(".ferry-{}.part", new_id()))?;
        let ep = &self.endpoint;
        let mut file = ep.writer(&temp, None).await?;
        let result = async {
            file.write_all(text.as_bytes()).await?;
            file.finish().await?;
            if let Some(mode) = self.stamp.mode {
                ep.chmod(&temp, mode & 0o777).await?;
            }
            let now = Self::read(ep.clone(), self.path.clone()).await?;
            ensure!(
                now.text == self.text,
                "远程文件已变化，已保留原文件，请复制修改后重新打开"
            );
            ep.commit(&temp, &self.path, Some(self.stamp)).await
        }
        .await;
        if result.is_err() {
            let _ = ep.remove(&temp, false).await;
        }
        result
    }
}
