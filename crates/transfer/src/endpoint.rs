use anyhow::{Context, Result, ensure};
use ferry_core::{Entry, Kind, Site, Stamp, join, valid_name};
use ferry_ssh::{FileAttributes, Remote, SftpError, StatusCode};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{fs::Metadata, io::ErrorKind, sync::Arc, time::UNIX_EPOCH};
use tokio::fs;

mod directory_error;

#[derive(Clone)]
pub enum Endpoint {
    Local,
    Remote(Arc<Remote>),
}
impl Endpoint {
    pub fn site(&self) -> Site {
        match self {
            Self::Local => Site::Local,
            Self::Remote(r) => Site::Server(r.id.clone()),
        }
    }

    pub async fn canonical(&self, path: &str) -> Result<String> {
        let p = match self {
            Self::Local => fs::canonicalize(path)
                .await?
                .into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("路径不是 UTF-8"))?,
            Self::Remote(r) => r
                .sftp
                .canonicalize(path)
                .await
                .with_context(|| format!("解析远程路径「{path}」失败"))?,
        };
        ensure!(
            p.starts_with('/') && !p.split('/').any(|s| s == ".." || s == "."),
            "需要绝对路径"
        );
        Ok(p)
    }
    pub async fn stat(&self, path: &str) -> Result<Option<Stamp>> {
        match self {
            Self::Local => match fs::symlink_metadata(path).await {
                Ok(m) => Ok(Some(local_stat(&m))),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).with_context(|| format!("查询本地文件信息「{path}」失败")),
            },
            Self::Remote(r) => match r.sftp.symlink_metadata(path).await {
                Ok(m) => Ok(Some(remote_stat(&m))),
                Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
                Err(e) => Err(e).with_context(|| format!("查询远程文件信息「{path}」失败")),
            },
        }
    }
    /// Resolve a user's navigation target and read the same canonical location.
    pub async fn read_directory(&self, path: &str) -> Result<(String, Vec<Entry>)> {
        let path = self.canonical(path).await?;
        let entries = self.list(&path).await?;
        Ok((path, entries))
    }

    pub async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        let mut entries = vec![];
        match self {
            Self::Local => {
                let mut items = fs::read_dir(path).await?;
                while let Some(item) = items.next_entry().await? {
                    let Ok(name) = item.file_name().into_string() else {
                        continue;
                    };
                    if valid_name(&name).is_err() {
                        continue;
                    }
                    match item.metadata().await {
                        Ok(m) => entries.push(Entry {
                            name,
                            stat: local_stat(&m),
                        }),
                        Err(e) if e.kind() == ErrorKind::NotFound => continue,
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            Self::Remote(r) => {
                let items = match r.sftp.read_dir(path).await {
                    Ok(items) => items,
                    Err(error) => return Err(directory_error::explain(r, path, error).await),
                };
                for item in items {
                    let name = item.file_name();
                    valid_name(&name)?;
                    entries.push(Entry {
                        name,
                        stat: remote_stat(&item.metadata()),
                    });
                }
            }
        }
        entries.sort_by_cached_key(|e| (!e.folder(), e.name.to_lowercase()));
        Ok(entries)
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        match self {
            Self::Local => fs::create_dir(path).await?,
            Self::Remote(r) => r.sftp.create_dir(path).await?,
        }
        Ok(())
    }

    /// Each ancestor below the selected directory must be a real directory.
    /// Two concurrent tasks may both attempt to create the same ancestor.
    pub(crate) async fn ensure_dirs(&self, root: &str, dir: &str) -> Result<()> {
        ensure!(self.canonical(root).await? == root, "目标根目录已变化");
        if dir == root {
            return Ok(());
        }
        let suffix = dir
            .strip_prefix(&format!("{}/", root.trim_end_matches('/')))
            .context("目标路径超出所选目录")?;
        let mut path = root.to_string();
        for name in suffix.split('/') {
            path = join(&path, name)?;
            if self.stat(&path).await?.is_none()
                && let Err(error) = self.mkdir(&path).await
                && self.stat(&path).await?.is_none()
            {
                return Err(error);
            }
            ensure!(
                self.stat(&path).await?.is_some_and(|s| s.kind == Kind::Dir),
                "目标不是普通目录：{path}"
            );
        }
        Ok(())
    }
    pub async fn remove(&self, path: &str, directory: bool) -> Result<()> {
        ensure!(!path.trim_matches('/').is_empty(), "禁止删除根目录");
        match (self, directory) {
            (Self::Local, true) => fs::remove_dir(path).await?,
            (Self::Local, false) => fs::remove_file(path).await?,
            (Self::Remote(r), true) => r.sftp.remove_dir(path).await?,
            (Self::Remote(r), false) => r.sftp.remove_file(path).await?,
        }
        Ok(())
    }
    pub async fn chmod(&self, path: &str, mode: u32) -> Result<()> {
        ensure!(mode <= 0o7777, "权限超出范围");
        ensure!(
            matches!(
                self.stat(path).await?.map(|s| s.kind),
                Some(Kind::Dir | Kind::File)
            ),
            "只能修改普通文件和目录的权限"
        );
        match self {
            #[cfg(unix)]
            Self::Local => fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await?,
            #[cfg(not(unix))]
            Self::Local => anyhow::bail!("当前平台不支持 Unix 权限"),
            Self::Remote(r) => {
                let mut attrs = FileAttributes::empty();
                attrs.permissions = Some(mode);
                r.sftp.set_metadata(path, attrs).await?;
            }
        }
        Ok(())
    }
    pub async fn rename(&self, old: &str, new: &str) -> Result<()> {
        ensure!(self.stat(new).await?.is_none(), "已存在同名文件");
        match self {
            Self::Local => fs::rename(old, new).await?,
            Self::Remote(r) => r.sftp.rename(old, new).await?,
        }
        Ok(())
    }
    pub(crate) async fn commit(
        &self,
        temp: &str,
        path: &str,
        expected: Option<Stamp>,
    ) -> Result<()> {
        ensure!(
            self.stat(path).await? == expected,
            "目标文件已被其他进程修改，停止覆盖"
        );
        match (self, expected) {
            (Self::Local, None) => {
                fs::hard_link(temp, path).await?;
                fs::remove_file(temp).await?;
            }
            (Self::Local, Some(_)) => fs::rename(temp, path).await?,
            (Self::Remote(r), None) => r.sftp.rename(temp, path).await?,
            (Self::Remote(r), Some(_)) => {
                ensure!(
                    r.sftp.posix_rename(temp, path).await?,
                    "服务器不支持原子替换，原文件已保留，请改名后重试"
                );
            }
        }
        Ok(())
    }
}

fn local_stat(m: &Metadata) -> Stamp {
    let kind = if m.is_dir() {
        Kind::Dir
    } else if m.is_file() {
        Kind::File
    } else if m.is_symlink() {
        Kind::Symlink
    } else {
        Kind::Other
    };
    #[cfg(unix)]
    let mode = Some(m.permissions().mode() & 0o7777);
    #[cfg(not(unix))]
    let mode = None;
    Stamp {
        kind,
        size: m.len(),
        mode,
        modified: m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| u64::try_from(d.as_nanos()).ok()),
    }
}
fn remote_stat(m: &FileAttributes) -> Stamp {
    let t = m.file_type();
    let kind = if t.is_dir() {
        Kind::Dir
    } else if t.is_file() {
        Kind::File
    } else if t.is_symlink() {
        Kind::Symlink
    } else {
        Kind::Other
    };
    Stamp {
        kind,
        size: m.len(),
        modified: m.mtime.map(|s| u64::from(s) * 1_000_000_000),
        mode: m.permissions.map(|m| m & 0o7777),
    }
}
