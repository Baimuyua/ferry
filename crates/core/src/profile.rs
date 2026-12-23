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
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
    pub fn identity(&self) -> String {
        format!("{}|{}|{}|{}", self.id, self.label(), self.key, self.jump)
    }
    pub fn validate(&self) -> Result<()> {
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

pub fn expand_home(path: &str, home: &str) -> String {
    match path {
        "~" => home.to_string(),
        s if s.starts_with("~/") => format!("{}/{}", home.trim_end_matches('/'), &s[2..]),
        _ => path.to_string(),
    }
}
