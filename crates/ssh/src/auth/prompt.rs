use super::{Login, Secret};
use anyhow::{Context, Result, ensure};
use std::{fmt, time::Duration};
use tokio::{sync::oneshot, time::timeout};

pub use russh::client::Prompt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Challenge {
    Password,
    Passphrase,
    Interactive,
}

pub struct AuthRequest {
    pub target: String,
    pub kind: Challenge,
    pub message: String,
    pub prompts: Vec<Prompt>,
    pub answer: oneshot::Sender<Vec<Secret>>,
}

#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("已取消 SSH 认证")
    }
}
impl std::error::Error for Cancelled {}

impl Login {
    pub(super) async fn ask(
        &self,
        kind: Challenge,
        message: String,
        prompts: Vec<Prompt>,
    ) -> Result<Vec<Secret>> {
        let count = prompts.len();
        ensure!(count <= 32, "服务器请求的认证输入项过多");
        let (answer, reply) = oneshot::channel();
        (self.prompt)(AuthRequest {
            target: self.target.clone(),
            kind,
            message,
            prompts,
            answer,
        });
        let values = timeout(Duration::from_secs(180), reply)
            .await
            .context("等待 SSH 认证输入超时")?
            .map_err(|_| Cancelled)?;
        ensure!(values.len() == count, "认证输入项数量不匹配");
        Ok(values)
    }

    pub(super) async fn ask_one(
        &self,
        kind: Challenge,
        message: String,
        label: &str,
    ) -> Result<Secret> {
        let mut values = self
            .ask(
                kind,
                message,
                vec![Prompt {
                    prompt: label.into(),
                    echo: false,
                }],
            )
            .await?;
        values.pop().context("缺少认证输入")
    }
}
