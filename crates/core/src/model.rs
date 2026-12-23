use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash, Default)]
pub enum Site {
    #[default]
    Local,
    Server(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub struct Location {
    pub site: Site,
    pub path: String,
}

pub fn valid_name(name: &str) -> Result<()> {
    ensure!(
        !matches!(name, "" | "." | "..")
            && !name.contains(['/', '\\', '\0'])
            && !name.chars().any(char::is_control),
        "无效的文件名或路径分隔符"
    );
    Ok(())
}
pub fn join(dir: &str, name: &str) -> Result<String> {
    valid_name(name)?;
    Ok(format!("{}/{}", dir.trim_end_matches('/'), name))
}
pub fn parent(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .filter(|dir| !dir.is_empty())
        .unwrap_or("/")
        .into()
}
pub fn leaf(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

pub fn mode(input: &str) -> Result<u32> {
    let s = input.trim();
    ensure!(
        (3..=4).contains(&s.len()) && s.chars().all(|c| c.is_digit(8)),
        "使用三位或四位八进制权限，例如 644"
    );
    Ok(u32::from_str_radix(s, 8)?)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub kind: Kind,
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub stat: Stamp,
}
impl Entry {
    pub fn folder(&self) -> bool {
        self.stat.kind == Kind::Dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_boundaries() {
        assert_eq!(join("/", "doc").unwrap(), "/doc");
        assert_eq!(parent("/doc/"), "/");
        assert_eq!(parent("/"), "/");
        for n in ["..", ".", "a/b", "/etc", "x\\y", "x\0", ""] {
            assert!(join("/tmp", n).is_err());
        }
    }
    #[test]
    fn octal_mode() {
        assert_eq!(mode("0755").unwrap(), 0o755);
        assert!(mode("888").is_err());
    }
}
