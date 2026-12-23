mod agent;
mod identity;
mod prompt;

use crate::trust::Verifier;
use anyhow::{Context, Result, bail, ensure};
use ferry_core::{AuthOptions, Profile};
use russh::{
    MethodKind as Method, MethodSet,
    client::{AuthResult, Handle, KeyboardInteractiveAuthResponse as Reply},
};
use std::{path::PathBuf, time::Duration};
use tokio::time::timeout;
use zeroize::Zeroizing;

pub use prompt::{AuthRequest, Cancelled, Challenge, Prompt};

type Secret = Zeroizing<String>;
type Client = Handle<Verifier>;
type Lookup = Box<dyn FnOnce() -> Result<Secret> + Send + Sync>;
const NETWORK: Duration = Duration::from_secs(30);

/// One login per SSH connection, including each hop. No secrets live on Transport.
pub struct Login {
    home: PathBuf,
    agent: Option<PathBuf>,
    use_system_agent: bool,
    from_keychain: bool,
    target: String,
    supplied: Secret,
    lookup: Option<Lookup>,
    prompt: Box<dyn Fn(AuthRequest) + Send + Sync>,
    verified: Option<Secret>,
}

impl Login {
    pub fn new(
        home: PathBuf,
        agent: Option<PathBuf>,
        secret: Secret,
        prompt: impl Fn(AuthRequest) + Send + Sync + 'static,
    ) -> Self {
        Self {
            home,
            agent,
            use_system_agent: false,
            from_keychain: false,
            target: String::new(),
            supplied: secret,
            lookup: None,
            prompt: Box::new(prompt),
            verified: None,
        }
    }

    pub fn system(
        secret: Secret,
        prompt: impl Fn(AuthRequest) + Send + Sync + 'static,
    ) -> Result<Self> {
        let home = std::env::var_os("HOME").context("未找到用户目录")?;
        let agent = std::env::var_os("SSH_AUTH_SOCK")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let mut login = Self::new(home.into(), agent, secret, prompt);
        login.use_system_agent = true;
        Ok(login)
    }

    /// Delay keychain access until the verified host actually needs this credential.
    pub fn use_saved(&mut self, read: impl FnOnce() -> Result<Secret> + Send + Sync + 'static) {
        self.lookup = Some(Box::new(read));
    }

    /// Only newly entered, successfully authenticated secrets need to be stored.
    pub fn take_verified(&mut self) -> Option<Secret> {
        self.verified.take().filter(|_| !self.from_keychain)
    }

    async fn credential(&mut self) -> Result<Option<Secret>> {
        if !self.supplied.is_empty() {
            return Ok(Some(std::mem::take(&mut self.supplied)));
        }
        if let Some(read) = self.lookup.take() {
            let saved = tokio::task::spawn_blocking(read)
                .await?
                .ok()
                .filter(|s| !s.is_empty());
            self.from_keychain = saved.is_some();
            return Ok(saved);
        }
        Ok(None)
    }

    async fn options(&self, profile: &Profile) -> Result<AuthOptions> {
        if let Some(opts) = profile.auth.as_deref() {
            return Ok(opts.clone());
        }
        let path = self.home.join(".ssh/config");
        let text = match tokio::fs::read_to_string(path).await {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AuthOptions::default()),
            Err(e) => return Err(e).context("读取 ~/.ssh/config 失败"),
        };
        Ok(ferry_core::auth_options(
            &text,
            profile,
            &self.home.to_string_lossy(),
        ))
    }

    pub(crate) async fn authenticate(
        &mut self,
        profile: &Profile,
        client: &mut Client,
    ) -> Result<String> {
        ensure!(self.target.is_empty(), "请为每次连接创建独立的认证请求");
        self.target = profile.label();
        let options = self.options(profile).await?;
        let supplied_password = profile.key.is_empty() && !self.supplied.is_empty();
        let saved_password = profile.key.is_empty() && self.lookup.is_some();
        let order = methods(&options, supplied_password, saved_password);
        let first = timeout(NETWORK, client.authenticate_none(&profile.user))
            .await
            .context("获取 SSH 认证方式超时")??;
        let AuthResult::Failure {
            remaining_methods, ..
        } = first
        else {
            return Ok("无需认证".into());
        };
        let mut flow = Flow {
            login: self,
            profile,
            options,
            client,
            remaining: remaining_methods,
            accepted: vec![],
            notes: vec![],
            done: false,
            candidate: None,
        };
        // A method may become available only after a different factor has succeeded.
        let mut attempted = Vec::new();
        while let Some(&method) = order
            .iter()
            .find(|m| !attempted.contains(*m) && flow.remaining.contains(*m))
        {
            attempted.push(method);
            match method {
                Method::PublicKey => flow.public_keys().await?,
                Method::KeyboardInteractive => flow.interactive().await?,
                Method::Password => flow.password().await?,
                _ => continue,
            }
            if flow.done {
                flow.login.verified = flow.candidate.take();
                return Ok(flow.accepted.join(" + "));
            }
        }
        let remaining = flow
            .remaining
            .iter()
            .map(<&str>::from)
            .collect::<Vec<_>>()
            .join("、");
        if !flow.accepted.is_empty() {
            flow.notes.push("首步已通过，仍需额外认证");
        }
        if flow.notes.is_empty() {
            flow.notes.push("本地配置与服务器允许的认证方式不匹配");
        }
        let hint = if remaining.is_empty() {
            "没有可继续的认证方式".into()
        } else {
            format!("服务器允许 {remaining}")
        };
        bail!("SSH 认证失败 · {} · {hint}", flow.notes.join("，"))
    }
}

fn methods(options: &AuthOptions, supplied_password: bool, saved_password: bool) -> Vec<Method> {
    let default = if supplied_password {
        "password,publickey,keyboard-interactive"
    } else if saved_password {
        "publickey,password,keyboard-interactive"
    } else {
        "publickey,keyboard-interactive,password"
    };
    options
        .preferred
        .as_deref()
        .unwrap_or(default)
        .split(',')
        .map(str::trim)
        .filter(|s| !options.disabled.iter().any(|v| v == s))
        .filter(|s| !options.batch || *s == "publickey")
        .filter_map(|s| s.parse().ok())
        .collect()
}

struct Flow<'a> {
    login: &'a mut Login,
    profile: &'a Profile,
    options: AuthOptions,
    client: &'a mut Client,
    remaining: MethodSet,
    accepted: Vec<&'static str>,
    notes: Vec<&'static str>,
    done: bool,
    candidate: Option<Secret>,
}

impl Flow<'_> {
    /// Partial success counts as a factor, never as a completed login.
    fn result(&mut self, result: AuthResult, kind: &'static str) -> bool {
        match result {
            AuthResult::Success => self.done = true,
            AuthResult::Failure {
                remaining_methods,
                partial_success,
            } => {
                self.remaining = remaining_methods;
                if !partial_success {
                    return false;
                }
            }
        }
        self.accepted.push(kind);
        true
    }

    async fn password(&mut self) -> Result<()> {
        // The connection form's secret belongs to the explicit private key when set.
        // A passphrase must never become a password or keyboard-interactive response.
        let reusable = self.profile.key.is_empty();
        let given = if reusable {
            self.login.credential().await?
        } else {
            None
        };
        let password = if let Some(secret) = given {
            secret
        } else {
            self.login
                .ask_one(
                    Challenge::Password,
                    "请输入此账户的服务器登录密码。".into(),
                    "SSH 登录密码",
                )
                .await?
        };
        ensure!(!password.is_empty(), "未输入 SSH 登录密码");
        let result = timeout(
            NETWORK,
            self.client
                .authenticate_password(&self.profile.user, password.as_str()),
        )
        .await
        .context("等待密码认证超时")??;
        if self.result(result, "密码") {
            if reusable {
                self.candidate = Some(password);
            }
        } else {
            self.notes.push("服务器未接受登录密码");
        }
        Ok(())
    }

    async fn interactive(&mut self) -> Result<()> {
        let mut reply = timeout(
            NETWORK,
            self.client
                .authenticate_keyboard_interactive_start(&self.profile.user, None),
        )
        .await
        .context("启动交互式认证超时")??;
        let mut round = 0;
        loop {
            match reply {
                Reply::Success => {
                    self.result(AuthResult::Success, "交互认证");
                    return Ok(());
                }
                Reply::Failure {
                    remaining_methods,
                    partial_success,
                } => {
                    if !self.result(
                        AuthResult::Failure {
                            remaining_methods,
                            partial_success,
                        },
                        "交互认证",
                    ) {
                        self.notes.push("交互认证未通过");
                    }
                    return Ok(());
                }
                Reply::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => {
                    round += 1;
                    ensure!(round <= 16, "服务器请求的交互认证轮次过多");
                    let message = format!("{name}\n{instructions}").trim().to_owned();
                    let responses = if prompts.is_empty() {
                        vec![]
                    } else {
                        self.login
                            .ask(Challenge::Interactive, message, prompts)
                            .await?
                            .into_iter()
                            .map(|mut v| std::mem::take(&mut *v))
                            .collect()
                    };
                    reply = timeout(
                        NETWORK,
                        self.client
                            .authenticate_keyboard_interactive_respond(responses),
                    )
                    .await
                    .context("等待服务器验证交互响应超时")??;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_and_policy() {
        let mut opts = AuthOptions::default();
        assert_eq!(
            methods(&opts, false, false),
            [
                Method::PublicKey,
                Method::KeyboardInteractive,
                Method::Password
            ]
        );
        assert_eq!(methods(&opts, true, false)[0], Method::Password);
        opts.preferred = Some("keyboard-interactive,password,publickey".into());
        opts.disabled.push("password".into());
        assert_eq!(
            methods(&opts, true, false),
            [Method::KeyboardInteractive, Method::PublicKey]
        );
        opts.batch = true;
        assert_eq!(methods(&opts, true, false), [Method::PublicKey]);
    }
}
