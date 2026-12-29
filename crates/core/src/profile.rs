use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

/// Secrets are deliberately absent. A different endpoint or identity gets a new id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub group: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: String,
    /// A system OpenSSH Host alias for an already selected asset. Never a shell command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bastion_alias: Option<String>,
    /// Custom config imports carry their own settings. Existing profiles use ~/.ssh/config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Box<crate::AuthOptions>>,
    pub jump: String,
    pub home: String,
    pub remember: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: new_id(),
            name: String::new(),
            group: "默认分组".into(),
            host: String::new(),
            port: 22,
            user: std::env::var("USER").unwrap_or_default(),
            key: String::new(),
            bastion_alias: None,
            auth: None,
            jump: String::new(),
            home: ".".into(),
            remember: false,
        }
    }
}

impl Profile {
    pub fn address(&self) -> String {
        format!("[{}]:{}", self.host.to_lowercase(), self.port)
    }
    pub fn label(&self) -> String {
        if let Some(alias) = &self.bastion_alias {
            return format!("堡垒机 · {alias}");
        }
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
    pub fn identity(&self) -> String {
        if let Some(alias) = &self.bastion_alias {
            return format!("{}|openssh|{alias}", self.id);
        }
        format!("{}|{}|{}|{}", self.id, self.label(), self.key, self.jump)
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(alias) = &self.bastion_alias {
            validate_alias(alias)?;
            ensure!(!self.name.trim().is_empty(), "请填写连接名称");
            ensure!(
                self.jump.is_empty()
                    && self.key.is_empty()
                    && self.auth.is_none()
                    && !self.remember,
                "堡垒机模式只复用系统 SSH 会话，请勿同时配置跳板或登录凭据"
            );
            return Ok(());
        }
        ensure!(
            !self.name.trim().is_empty()
                && !self.host.trim().is_empty()
                && !self.user.trim().is_empty(),
            "名称、主机和用户名不能为空"
        );
        ensure!(
            self.port > 0
                && !self.host.contains(['/', '@', ' ', '\0'])
                && !self.host.chars().any(char::is_control),
            "请输入有效的主机和端口"
        );
        ensure!(self.name != self.jump, "不能使用自身作为跳板");
        Ok(())
    }
}

pub fn validate_alias(alias: &str) -> Result<()> {
    ensure!(
        !alias.is_empty()
            && !alias.starts_with('-')
            && alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "请填写 SSH 配置中的 Host 别名，仅支持字母、数字、点、下划线和短横线，不能以短横线开头"
    );
    Ok(())
}

pub fn expand_home(path: &str, home: &str) -> String {
    match path {
        "~" => home.to_string(),
        s if s.starts_with("~/") => format!("{}/{}", home.trim_end_matches('/'), &s[2..]),
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bastion_uses_only_an_alias() {
        let mut p = Profile {
            name: "集群".into(),
            bastion_alias: Some("gpu.jump-01_a".into()),
            ..Profile::default()
        };
        p.validate().unwrap();
        let identity = p.identity();
        p.name = "新名称".into();
        assert_eq!(identity, p.identity());
        p.bastion_alias = Some("other".into());
        assert_ne!(identity, p.identity());
        p.jump = "jump".into();
        assert!(p.validate().is_err());
        p.jump.clear();
        p.remember = true;
        assert!(p.validate().is_err());
        for invalid in [
            "",
            "-V",
            "ssh host",
            "u@host",
            "host\n",
            "a;b",
            "/tmp/host",
            "*",
        ] {
            assert!(validate_alias(invalid).is_err(), "{invalid:?}");
        }
    }
}
