use crate::{Endpoint, reader::Source, stream::Stream};
use anyhow::{Context, Result, ensure};
use ferry_core::{Job, Kind, parent};
use std::{
    io::SeekFrom,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

pub struct Progress {
    pub bytes: u64,
    pub speed: u64,
}

/// Returns false on a cooperative pause. Only completed writes are published.
pub async fn run(
    job: &Job,
    src: &Endpoint,
    dst: &Endpoint,
    pause: &AtomicBool,
    mut progress: impl FnMut(Progress) + Send,
) -> Result<bool> {
    tracing::debug!(job_id=%job.id,"开始文件传输");
    ensure!(
        src.site() == job.from.site && dst.site() == job.to.site && job.from != job.to,
        "传输端点不匹配"
    );
    let from = &job.from.path;
    let to = &job.to.path;
    if pause.load(Ordering::Relaxed) {
        return Ok(false);
    }
    ensure!(
        src.stat(from).await? == Some(job.source),
        "源文件「{from}」发生变化，请重新创建传输"
    );
    if job.source.kind == Kind::Dir {
        dst.ensure_dirs(&job.root, to).await?;
        return Ok(true);
    }
    ensure!(job.source.kind == Kind::File, "仅支持普通文件");
    dst.ensure_dirs(&job.root, &parent(to)).await?;
    ensure!(
        dst.stat(to).await? == job.previous,
        "目标文件「{to}」发生变化，请重新创建传输"
    );
    let partial = job.partial()?;
    let source = Source::new(src, from, job.source);
    let Some(mut reader) = source.open(pause).await? else {
        return Ok(false);
    };
    let offset = match dst.stat(&partial).await? {
        Some(info) => {
            ensure!(
                info.kind == Kind::File && info.size <= job.total(),
                "「{to}」的临时文件类型或大小不正确"
            );
            if info.size > 0 {
                let temp = Source::new(dst, &partial, info);
                if !verify_edges(&source, reader.as_mut(), &temp, info.size, pause)
                    .await
                    .with_context(|| format!("校验「{to}」的续传内容失败"))?
                {
                    return Ok(false);
                }
            }
            Some(info.size)
        }
        None => None,
    };
    let mut written = offset.unwrap_or(0);
    let mut writer = dst
        .writer(&partial, offset)
        .await
        .with_context(|| format!("无法为「{to}」打开临时文件，请检查目标目录的写入权限"))?;
    progress(Progress {
        bytes: written,
        speed: 0,
    });
    let mut data = vec![0u8; source.block_size()];
    let mut started = Instant::now();
    let mut last = written;
    while written < job.total() {
        let len = usize::try_from((job.total() - written).min(data.len() as u64))?;
        if pause.load(Ordering::Relaxed)
            || !source
                .read(reader.as_mut(), written, &mut data[..len], pause)
                .await?
        {
            writer
                .finish()
                .await
                .with_context(|| format!("暂停时保存「{to}」的临时文件失败"))?;
            progress(Progress {
                bytes: written,
                speed: 0,
            });
            return Ok(false);
        }
        writer.write_all(&data[..len]).await.with_context(|| {
            format!("写入「{to}」失败，当前块起始偏移 {written} 字节，请检查目标空间及写入权限")
        })?;
        written += len as u64;
        let elapsed = started.elapsed();
        if last == offset.unwrap_or(0) || elapsed >= Duration::from_millis(180) {
            let speed = if elapsed < Duration::from_millis(20) {
                0
            } else {
                (written - last) * 1000 / u64::try_from(elapsed.as_millis())?
            };
            progress(Progress {
                bytes: written,
                speed,
            });
            started = Instant::now();
            last = written;
        }
    }
    writer
        .finish()
        .await
        .with_context(|| format!("无法确认「{to}」的临时文件已写入，请检查目标空间及连接"))?;
    drop(writer);
    ensure!(
        src.stat(from).await? == Some(job.source),
        "传输期间源文件「{from}」发生变化，已停止提交"
    );
    ensure!(
        dst.stat(&partial)
            .await?
            .is_some_and(|s| s.kind == Kind::File && s.size == job.total()),
        "「{to}」的临时文件大小校验失败"
    );
    if let Some(mode) = job.previous.unwrap_or(job.source).mode {
        dst.chmod(&partial, mode & 0o777)
            .await
            .with_context(|| format!("设置「{to}」的临时文件权限失败"))?;
    }
    dst.commit(&partial, to, job.previous)
        .await
        .with_context(|| format!("提交目标文件「{to}」失败"))?;
    progress(Progress {
        bytes: written,
        speed: 0,
    });
    Ok(true)
}

/// Sample both ends of the partial file without downloading the entire prefix again.
async fn verify_edges(
    source: &Source<'_>,
    reader: &mut dyn Stream,
    temp: &Source<'_>,
    offset: u64,
    pause: &AtomicBool,
) -> Result<bool> {
    let Some(mut existing) = temp.open(pause).await? else {
        return Ok(false);
    };
    let len = offset.min(32768);
    let mut a = vec![0u8; usize::try_from(len)?];
    let mut b = a.clone();
    for pos in [0, offset - len] {
        reader.seek(SeekFrom::Start(pos)).await?;
        existing.seek(SeekFrom::Start(pos)).await?;
        if !source.read(reader, pos, &mut a, pause).await?
            || !temp.read(existing.as_mut(), pos, &mut b, pause).await?
        {
            return Ok(false);
        }
        ensure!(a == b, "临时文件内容不符，请移除任务后重新传输");
        if pos + len == offset {
            break;
        }
    }
    reader.seek(SeekFrom::Start(offset)).await?;
    Ok(true)
}
