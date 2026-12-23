use anyhow::Result;
use ferry_transfer::{Document, Endpoint, Plan, Selection, run};
use std::{fs, sync::atomic::AtomicBool};
use tempfile::TempDir;
struct Fixture {
    _root: TempDir,
    a: String,
    b: String,
}
impl Fixture {
    fn new() -> Result<Self> {
        let dir = TempDir::new()?;
        let path = dir.path().canonicalize()?.display().to_string();
        let a = format!("{path}/a");
        let b = format!("{path}/b");
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        Ok(Self { _root: dir, a, b })
    }
    async fn plan(&self) -> Plan {
        Plan::build(
            Selection {
                endpoint: Endpoint::Local,
                directory: self.a.clone(),
                names: vec![],
            },
            vec![("local".into(), Endpoint::Local, self.b.clone())],
            true,
        )
        .await
    }
}

#[tokio::test]
async fn sync_is_non_destructive_and_compares_bytes() -> Result<()> {
    let f = Fixture::new()?;
    for (name, bytes) in [("same", "a"), ("diff", "b")] {
        fs::write(format!("{}/{name}", f.a), bytes)?;
    }
    for (name, bytes) in [("same", "a"), ("diff", "z"), ("keep", "y")] {
        fs::write(format!("{}/{name}", f.b), bytes)?;
    }
    fs::create_dir_all(format!("{}/nested/empty", f.a))?;
    fs::write(format!("{}/nested/test", f.a), b"hello")?;
    let plan = f.plan().await;
    assert_eq!(plan.skipped, 1);
    assert!(plan.errors.is_empty());
    assert!(!std::path::Path::new(&format!("{}/nested", f.b)).exists());
    for j in &plan.jobs {
        assert!(
            run(
                j,
                &Endpoint::Local,
                &Endpoint::Local,
                &AtomicBool::new(false),
                |_| {}
            )
            .await?
        );
    }
    assert_eq!(fs::read(format!("{}/keep", f.b))?, b"y");
    assert_eq!(fs::read(format!("{}/diff", f.b))?, b"b");
    assert!(std::path::Path::new(&format!("{}/nested/empty", f.b)).is_dir());
    assert!(f.plan().await.jobs.is_empty());
    Ok(())
}
#[tokio::test]
async fn resumes_partial_and_rejects_changed_source() -> Result<()> {
    let f = Fixture::new()?;
    let data = vec![0x34; 2_000_000];
    fs::write(format!("{}/big", f.a), &data)?;
    let j = f.plan().await.jobs.pop().unwrap();
    fs::write(j.partial()?, &data[..1234567])?;
    let mut first = None;
    assert!(
        run(
            &j,
            &Endpoint::Local,
            &Endpoint::Local,
            &AtomicBool::new(false),
            |p| {
                first.get_or_insert(p.bytes);
            }
        )
        .await?
    );
    assert_eq!(first, Some(1234567));
    assert_eq!(fs::read(&j.to.path)?, data);
    fs::write(&j.from.path, b"modified")?;
    assert!(
        run(
            &j,
            &Endpoint::Local,
            &Endpoint::Local,
            &AtomicBool::new(false),
            |_| {}
        )
        .await
        .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn corruption_or_collisions_do_not_clobber() -> Result<()> {
    let f = Fixture::new()?;
    fs::write(format!("{}/data", f.a), b"abc")?;
    let j = f.plan().await.jobs.pop().unwrap();
    fs::write(j.partial()?, b"xx")?;
    assert!(
        run(
            &j,
            &Endpoint::Local,
            &Endpoint::Local,
            &AtomicBool::new(false),
            |_| {}
        )
        .await
        .is_err()
    );
    fs::write(&j.to.path, b"newer")?;
    assert!(
        run(
            &j,
            &Endpoint::Local,
            &Endpoint::Local,
            &AtomicBool::new(false),
            |_| {}
        )
        .await
        .is_err()
    );
    assert_eq!(fs::read(&j.to.path)?, b"newer");
    Ok(())
}
#[tokio::test]
async fn edit_detects_conflict_and_binary() -> Result<()> {
    let f = Fixture::new()?;
    let p = format!("{}/doc", f.a);
    fs::write(&p, "abc")?;
    let doc = Document::read(Endpoint::Local, p.clone()).await?;
    fs::write(&p, "xyz")?;
    assert!(doc.save("bad").await.is_err());
    assert_eq!(fs::read(&p)?, b"xyz");
    fs::write(&p, b"\0xyz")?;
    assert!(Document::read(Endpoint::Local, p).await.is_err());
    Ok(())
}
#[cfg(unix)]
#[tokio::test]
async fn sync_does_not_follow_links() -> Result<()> {
    let f = Fixture::new()?;
    std::os::unix::fs::symlink(&f.a, format!("{}/loop", f.a))?;
    assert_eq!(f.plan().await.skipped, 1);
    fs::create_dir(format!("{}/target", f.a))?;
    std::os::unix::fs::symlink(&f.a, format!("{}/target", f.b))?;
    assert!(!f.plan().await.errors.is_empty());
    Ok(())
}
