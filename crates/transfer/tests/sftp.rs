//! Loopback integration: disposable identities, ephemeral port, real OpenSSH SFTP subsystem.
#![cfg(unix)]
mod common;
use anyhow::{Context, Result, ensure};
use common::make_key;
use ferry_core::{Profile, new_id};
use ferry_ssh::{Login, Remote, SftpMode, Transport};
use ferry_transfer::{Document, Endpoint, Plan, Selection, run};
use russh::{
    Channel, ChannelId,
    keys::{HashAlg, PublicKey},
    server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey},
};
use std::{
    fs,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tokio::{
    io,
    net::{TcpListener, TcpStream},
};
use zeroize::Zeroizing;

struct Fixture {
    password: String,
    client_key: PublicKey,
    root: PathBuf,
    port: u16,
    server: PathBuf,
    channel: Option<Channel<Msg>>,
}
impl server::Handler for Fixture {
    type Error = anyhow::Error;
    async fn auth_password(&mut self, user: &str, pw: &str) -> Result<Auth> {
        Ok(if user == "test" && pw == self.password {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }
    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth> {
        Ok(
            if user == "test" && key.public_key.key_data() == self.client_key.key_data() {
                Auth::Accept
            } else {
                Auth::reject()
            },
        )
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<()> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<()> {
        ensure!(
            host == "127.0.0.1" && port == u32::from(self.port),
            "only fixture forwarding is permitted"
        );
        let mut tcp = TcpStream::connect((host, self.port)).await?;
        reply.accept().await;
        tokio::spawn(async move {
            let _ = io::copy_bidirectional(&mut tcp, &mut channel.into_stream()).await;
        });
        Ok(())
    }
    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<()> {
        ensure!(name == "sftp", "unsupported subsystem");
        let ch = self.channel.take().context("channel missing")?;
        if self.root.join("reject-sftp").exists() {
            session.channel_failure(id)?;
            session.close(id)?;
            return Ok(());
        }
        if self.root.join("close-on-init").exists() {
            session.channel_success(id)?;
            tokio::spawn(async move {
                let mut ch = ch;
                while let Some(message) = ch.wait().await {
                    if matches!(message, russh::ChannelMsg::Data { .. }) {
                        let _ = ch.close().await;
                        break;
                    }
                }
            });
            return Ok(());
        }
        let mut proc = tokio::process::Command::new(&self.server)
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        session.channel_success(id)?;
        tokio::spawn(async move {
            let (mut r, mut w) = io::split(ch.into_stream());
            let mut stdin = proc.stdin.take().unwrap();
            let mut stdout = proc.stdout.take().unwrap();
            tokio::select! {_ = io::copy(&mut r,&mut stdin)=>{},_ = io::copy(&mut stdout,&mut w)=>{}}
            let _ = proc.kill().await;
        });
        Ok(())
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn real_sftp_roundtrip() -> Result<()> {
    let server = [
        "/usr/libexec/sftp-server",
        "/usr/lib/openssh/sftp-server",
        "/usr/lib/ssh/sftp-server",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.exists());
    let Some(server) = server else {
        eprintln!("skipping: install OpenSSH sftp-server");
        return Ok(());
    };
    tokio::time::timeout(Duration::from_secs(45), exercise(server)).await?
}
async fn exercise(server: PathBuf) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let key = make_key(&root.join("host"))?;
    let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let client = make_key(&root.join("client"))?.public_key().clone();
    let cfg = Arc::new(server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        ..Default::default()
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let password = new_id();
    let remote = root.join("remote");
    fs::create_dir(&remote)?;
    let password2 = password.clone();
    let task = tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let fixture = Fixture {
                password: password2.clone(),
                client_key: client.clone(),
                root: remote.clone(),
                port,
                server: server.clone(),
                channel: None,
            };
            let cfg = cfg.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(cfg, tcp, fixture).await {
                    let _ = session.await;
                }
            });
        }
    });
    let p = Profile {
        name: "one".into(),
        host: "127.0.0.1".into(),
        user: "test".into(),
        port,
        ..Default::default()
    };
    let isolated = |secret| {
        Login::new(root.join("empty-home"), None, secret, |_| {
            panic!("unexpected prompt")
        })
    };
    let a = Transport::connect_with(
        &p,
        &mut isolated(Zeroizing::new(password.clone())),
        Some("wrong".into()),
        None,
        |_| panic!("must reject pinned mismatch"),
    )
    .await;
    ensure!(a.is_err(), "pin mismatch accepted");
    let fp = pin.clone();
    let t = Transport::connect_with(
        &p,
        &mut isolated(Zeroizing::new(password)),
        None,
        None,
        move |ask| {
            assert_eq!(ask.fingerprint, fp);
            ask.answer.send(true).unwrap();
        },
    )
    .await
    .context("首次密码连接")?;
    for (signal, reason) in [("reject-sftp", "拒绝"), ("close-on-init", "中断")] {
        let flag = root.join("remote").join(signal);
        fs::write(&flag, "")?;
        let err = Remote::start(p.id.clone(), t.clone())
            .await
            .err()
            .context("expected SFTP failure")?;
        fs::remove_file(flag)?;
        let text = format!("{err:#}");
        ensure!(
            text.contains(reason) && text.contains("堡垒机") && !text.contains("sender dropped"),
            "错误提示未包含原因和解决方案 · {text}"
        );
    }
    let r = Remote::start(p.id.clone(), t.clone()).await?;
    assert!(r.mode() == SftpMode::Native);
    let ep = Endpoint::Remote(r.clone());
    let home = root.join("home");
    fs::create_dir_all(home.join(".ssh"))?;
    fs::copy(root.join("client"), home.join(".ssh/id_ed25519"))?;
    let profile = ferry_core::import_config(
        &format!("Host loopback\n HostName 127.0.0.1\n User test\n Port {port}"),
        home.to_str().unwrap(),
    )?
    .pop()
    .unwrap();
    ensure!(
        profile.key.is_empty(),
        "fixture must not have an explicit key"
    );
    let mut automatic_login = Login::new(home, None, Zeroizing::default(), |_| {
        panic!("unexpected auth prompt")
    });
    let automatic = Transport::connect_with(
        &profile,
        &mut automatic_login,
        Some(pin.clone()),
        None,
        |_| panic!("already pinned"),
    )
    .await
    .context("导入无 IdentityFile 的连接后，默认私钥应可直接登录")?;
    Remote::start(profile.id, automatic)
        .await?
        .latency()
        .await?;
    let mut second = p.clone();
    second.id = new_id();
    second.key = root.join("client").display().to_string();
    second.name = "two".into();
    second.jump = "one".into();
    let jumped = Transport::connect_with(
        &second,
        &mut isolated(Zeroizing::default()),
        Some(pin),
        Some(t),
        |_| panic!("already pinned"),
    )
    .await
    .context("跳板私钥连接")?;
    let jumped = Remote::start(second.id, jumped).await?;
    assert!(jumped.mode() == SftpMode::Native);
    let ep2 = Endpoint::Remote(jumped);
    let here = ep.canonical(".").await?;
    let data = "传输测试\n".repeat(60000);
    fs::write(root.join("upload.txt"), &data)?;
    let local = root.display().to_string();
    let input = Selection {
        endpoint: Endpoint::Local,
        directory: local.clone(),
        names: vec!["upload.txt".into()],
    };
    let relay = format!("{here}/relay");
    ep2.mkdir(&relay).await?;
    let plan = Plan::build(
        input,
        vec![
            ("A".into(), ep.clone(), here.clone()),
            ("B".into(), ep2.clone(), relay.clone()),
        ],
        false,
    )
    .await;
    ensure!(
        plan.jobs.len() == 2,
        "batch preview failed: {:?}",
        plan.errors
    );
    let pause = AtomicBool::new(false);
    let first = &plan.jobs[0];
    let temp_path = first.partial()?;
    fs::write(&temp_path, &data.as_bytes()[..123456])?;
    let mut resumed = None;
    let stop = AtomicBool::new(false);
    let complete = run(first, &Endpoint::Local, &ep, &stop, |p| {
        if p.bytes > 123456 {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    })
    .await?;
    assert!(!complete);
    let checkpoint = ep.stat(&temp_path).await?.unwrap().size;
    assert_eq!(checkpoint, 123456 + 256 * 1024);
    assert!(ep.stat(&first.to.path).await?.is_none());
    let _ = tokio::try_join!(
        run(first, &Endpoint::Local, &ep, &pause, |p| {
            resumed.get_or_insert(p.bytes);
        }),
        run(&plan.jobs[1], &Endpoint::Local, &ep2, &pause, |_| {})
    )?;
    assert_eq!(resumed, Some(checkpoint));
    let path = first.to.path.clone();
    assert_eq!(fs::read_to_string(&path)?, data);
    // Direct SSH and ordinary ProxyJump must retain the same transfer blocks.
    for (endpoint, directory, name) in [(&ep, &here, "direct"), (&ep2, &relay, "jumped")] {
        let output = root.join(name);
        fs::create_dir(&output)?;
        let download = Plan::build(
            Selection {
                endpoint: endpoint.clone(),
                directory: directory.clone(),
                names: vec!["upload.txt".into()],
            },
            vec![(name.into(), Endpoint::Local, output.display().to_string())],
            false,
        )
        .await;
        let mut first_block = None;
        let job = download.jobs.first().context("missing download job")?;
        assert!(
            run(job, endpoint, &Endpoint::Local, &pause, |p| {
                if p.bytes > 0 {
                    first_block.get_or_insert(p.bytes);
                }
            })
            .await?
        );
        assert_eq!(first_block, Some(256 * 1024));
        assert_eq!(fs::read_to_string(output.join("upload.txt"))?, data);
    }
    let missing = format!("{here}/not-present");
    let error = ep.read_directory(&missing).await.unwrap_err();
    let message = ferry_ssh::describe_error(&error);
    assert!(
        message.contains(&missing) && message.contains("不存在"),
        "{message}"
    );
    ep.chmod(&path, 0o640).await?;
    let file = Document::read(ep.clone(), path.clone()).await?;
    file.save("changed").await?;
    assert_eq!(ep.stat(&path).await?.unwrap().mode, Some(0o640));
    let selected = Selection {
        endpoint: ep.clone(),
        directory: here.clone(),
        names: vec!["upload.txt".into()],
    };
    let relay_plan = Plan::build(
        selected,
        vec![("relay".into(), ep2.clone(), relay.clone())],
        false,
    )
    .await;
    run(&relay_plan.jobs[0], &ep, &ep2, &pause, |_| {})
        .await
        .context("跨服务器复制")?;
    let dest = root.join("dest");
    fs::create_dir(&dest)?;
    let pull = Plan::build(
        Selection {
            endpoint: ep2.clone(),
            directory: relay.clone(),
            names: vec![],
        },
        vec![("dest".into(), Endpoint::Local, dest.display().to_string())],
        true,
    )
    .await;
    run(&pull.jobs[0], &ep2, &Endpoint::Local, &pause, |_| {})
        .await
        .context("同步下载")?;
    assert_eq!(fs::read_to_string(dest.join("upload.txt"))?, "changed");
    let new = format!("{here}/new.txt");
    ep.rename(&path, &new).await?;
    ep.remove(&new, false).await?;
    assert!(ep.stat(&new).await?.is_none());
    mixed_selection(&root, &ep, &here).await?;
    r.latency().await?;
    task.abort();
    Ok(())
}

async fn mixed_selection(root: &std::path::Path, remote: &Endpoint, here: &str) -> Result<()> {
    let local = root.join("selected");
    let output = root.join("download");
    fs::create_dir_all(local.join("部署 包/empty"))?;
    fs::create_dir(&output)?;
    fs::write(local.join("部署 包/file.txt"), "nested")?;
    fs::write(local.join("top.txt"), "standalone")?;
    fs::write(local.join("unselected"), "excluded")?;
    let destination = format!("{here}/chosen");
    remote.mkdir(&destination).await?;
    let chosen = vec!["部署 包".to_owned(), "top.txt".to_owned()];
    let send = Plan::build(
        Selection {
            endpoint: Endpoint::Local,
            directory: local.display().to_string(),
            names: chosen.clone(),
        },
        vec![("test".into(), remote.clone(), destination.clone())],
        false,
    )
    .await;
    ensure!(
        send.errors.is_empty() && send.jobs.len() == 4,
        "mixed upload preview"
    );
    let stop = AtomicBool::new(false);
    for job in &send.jobs {
        assert!(run(job, &Endpoint::Local, remote, &stop, |_| {}).await?);
    }
    let (canonical, items) = remote.read_directory(&destination).await?;
    assert_eq!(items.len(), 2);
    assert!(items[0].folder());
    assert_eq!(items[0].name, "部署 包");
    assert_eq!(items[1].name, "top.txt");
    let (nested, children) = remote
        .read_directory(&format!("{canonical}/部署 包"))
        .await?;
    assert_eq!(ferry_core::parent(&nested), canonical);
    assert!(children.iter().any(|e| e.name == "empty" && e.folder()));
    let pull = Plan::build(
        Selection {
            endpoint: remote.clone(),
            directory: canonical,
            names: chosen,
        },
        vec![(
            "local".into(),
            Endpoint::Local,
            output.display().to_string(),
        )],
        false,
    )
    .await;
    ensure!(
        pull.errors.is_empty() && pull.jobs.len() == 4,
        "mixed download preview"
    );
    for job in &pull.jobs {
        assert!(run(job, remote, &Endpoint::Local, &stop, |_| {}).await?);
    }
    assert_eq!(
        fs::read_to_string(output.join("部署 包/file.txt"))?,
        "nested"
    );
    assert_eq!(fs::read_to_string(output.join("top.txt"))?, "standalone");
    assert!(output.join("部署 包/empty").is_dir());
    assert!(!output.join("unselected").exists());
    Ok(())
}
