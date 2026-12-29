use crate::Endpoint;
use anyhow::{Context, Result, ensure};
use ferry_core::{Job, Kind, Location, Stamp, join};
use tokio::io::AsyncReadExt;

#[derive(Clone)]
pub struct Selection {
    pub endpoint: Endpoint,
    pub directory: String,
    pub names: Vec<String>,
}

#[derive(Default)]
pub struct Plan {
    pub jobs: Vec<Job>,
    pub skipped: usize,
    pub errors: Vec<String>,
}

impl Plan {
    /// The preview never writes files. A failed destination does not hide results from others.
    pub async fn build(
        source: Selection,
        targets: Vec<(String, Endpoint, String)>,
        sync: bool,
    ) -> Self {
        let mut plan = Self::default();
        for (label, endpoint, path) in targets {
            match Self::compare(&source, &endpoint, &path, sync).await {
                Ok(part) => {
                    plan.jobs.extend(part.jobs);
                    plan.skipped += part.skipped;
                }
                Err(error) => plan
                    .errors
                    .push(format!("{label} · {}", ferry_ssh::describe_error(&error))),
            }
        }
        plan
    }

    async fn compare(source: &Selection, dest: &Endpoint, path: &str, sync: bool) -> Result<Self> {
        let mut result = Self::default();
        let src = &source.endpoint;
        let source_root = src.canonical(&source.directory).await?;
        let root = dest.canonical(path).await?;
        ensure!(
            dest.stat(&root).await?.is_some_and(|s| s.kind == Kind::Dir),
            "目标目录不存在"
        );
        let names = if sync {
            src.list(&source_root)
                .await?
                .into_iter()
                .map(|e| e.name)
                .collect()
        } else {
            source.names.clone()
        };
        let mut pending = Vec::new();
        for name in names {
            pending.push((join(&source_root, &name)?, join(&root, &name)?, 0u32));
        }
        while let Some((from, to, depth)) = pending.pop() {
            ensure!(depth < 128, "目录层级过深");
            let src_stat = src
                .stat(&from)
                .await?
                .with_context(|| format!("源文件已消失：{from}"))?;
            if !matches!(src_stat.kind, Kind::File | Kind::Dir)
                || (from
                    .rsplit('/')
                    .next()
                    .is_some_and(|n| n.starts_with(".ferry-") && n.ends_with(".part")))
            {
                result.skipped += 1;
                continue;
            }
            let previous = dest.stat(&to).await?;
            ensure!(
                previous.is_none_or(|p| p.kind == src_stat.kind),
                "目标类型不同或为符号链接：{to}"
            );
            if src_stat.kind == Kind::Dir {
                for item in src.list(&from).await? {
                    pending.push((join(&from, &item.name)?, join(&to, &item.name)?, depth + 1));
                }
                if previous.is_some() {
                    continue;
                }
            } else if sync
                && previous.is_some_and(|p| p.size == src_stat.size)
                && identical(src, &from, dest, &to, src_stat).await?
            {
                result.skipped += 1;
                continue;
            }
            result.jobs.push(Job::new(
                Location {
                    site: src.site(),
                    path: from,
                },
                Location {
                    site: dest.site(),
                    path: to,
                },
                root.clone(),
                src_stat,
                previous,
            ));
        }
        Ok(result)
    }
}

/// A size or timestamp comparison alone would miss an edit with the same byte count.
async fn identical(
    a: &Endpoint,
    left: &str,
    b: &Endpoint,
    right: &str,
    stat: Stamp,
) -> Result<bool> {
    let (mut x, mut y) = tokio::try_join!(a.reader(left), b.reader(right))?;
    let mut xbuf = vec![0u8; 128 * 1024];
    let mut ybuf = vec![0u8; xbuf.len()];
    let mut left = stat.size;
    while left > 0 {
        let len = usize::try_from(left.min(xbuf.len() as u64))?;
        tokio::try_join!(
            x.read_exact(&mut xbuf[..len]),
            y.read_exact(&mut ybuf[..len])
        )?;
        if xbuf[..len] != ybuf[..len] {
            return Ok(false);
        }
        left -= len as u64;
    }
    Ok(true)
}
