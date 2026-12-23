use anyhow::{Context, Result, ensure};
use russh::{
    client,
    keys::{HashAlg, PublicKeyOrCertificate},
};
use tokio::sync::oneshot;

pub struct TrustRequest {
    pub address: String,
    pub fingerprint: String,
    pub answer: oneshot::Sender<bool>,
}
pub(crate) struct Verifier {
    pub address: String,
    pub pin: Option<String>,
    pub prompt: Option<Box<dyn FnOnce(TrustRequest) + Send>>,
}

impl client::Handler for Verifier {
    type Error = anyhow::Error;
    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        if let Some(expected) = &self.pin {
            ensure!(
                expected == &fingerprint,
                "{} 主机指纹已变化，已拒绝连接。当前指纹 {}",
                self.address,
                fingerprint
            );
            return Ok(true);
        }
        let (answer, reply) = oneshot::channel();
        let prompt = self.prompt.take().context("缺少主机指纹确认")?;
        prompt(TrustRequest {
            address: self.address.clone(),
            fingerprint: fingerprint.clone(),
            answer,
        });
        ensure!(reply.await.unwrap_or(false), "未信任此主机");
        self.pin = Some(fingerprint);
        Ok(true)
    }
}
