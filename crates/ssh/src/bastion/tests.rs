//! Real OpenSSH clients on a private, authenticated loopback master. No user
//! config, known_hosts, agent, network hosts or persistent credentials.
use super::*;
use anyhow::ensure;
use russh::{
    Channel, ChannelId, keys,
    server::{self, Auth, ChannelOpenHandle, Msg, Session as ServerSession, VerifiedPublicKey},
};
use std::{fs, path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::sleep,
};

struct Asset {
    client: keys::PublicKey,
    root: PathBuf,
    server: PathBuf,
    channel: Option<Channel<Msg>>,
}

impl server::Handler for Asset {
    type Error = anyhow::Error;

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth> {
        Ok(
            if user == "demo" && key.public_key.key_data() == self.client.key_data() {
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
        _: &mut ServerSession,
    ) -> Result<()> {
        self.channel = Some(channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut ServerSession,
    ) -> Result<()> {
        ensure!(name == "sftp");
        let channel = self.channel.take().context("missing channel")?;
        let mut proc = Command::new(&self.server)
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        session.channel_success(id)?;
        let mut stream = io::join(proc.stdout.take().unwrap(), proc.stdin.take().unwrap());
        let handle = session.handle();
        tokio::spawn(async move {
            let mut tunnel = channel.into_stream();
            let _ = io::copy_bidirectional(&mut tunnel, &mut stream).await;
            let _ = proc.wait().await;
            let _ = handle.exit_status_request(id, 0).await;
            let _ = handle.close(id).await;
        });
        Ok(())
    }
}

fn key(path: &Path) -> Result<keys::PrivateKey> {
    let status = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()?;
    ensure!(status.success());
    Ok(keys::load_secret_key(path, None)?)
}

#[tokio::test]
async fn missing_control_path_explains_setup() {
    let ssh = OpenSsh {
        alias: "jump-test",
        config: Some(Path::new("/dev/null")),
    };
    let reason = ssh.check().await.unwrap_err().to_string();
    assert!(
        reason.contains("ControlPath") && reason.contains("ssh jump-test"),
        "{reason}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_is_reused_and_never_replaced() -> Result<()> {
    let server = [
        "/usr/libexec/sftp-server",
        "/usr/lib/openssh/sftp-server",
        "/usr/lib/ssh/sftp-server",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file());
    let Some(server) = server else {
        eprintln!("skipping: install OpenSSH sftp-server");
        return Ok(());
    };
    timeout(Duration::from_secs(20), exercise(server)).await?
}

async fn exercise(server: PathBuf) -> Result<()> {
    let tmp = tempfile::tempdir_in("/tmp")?;
    let dir = tmp.path();
    let host = key(&dir.join("host"))?;
    let client = key(&dir.join("client"))?;
    let asset = dir.join("selected");
    fs::create_dir(&asset)?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let alias = "lab-jump";
    let config = dir.join("config");
    fs::write(
        dir.join("known_hosts"),
        format!(
            "[127.0.0.1]:{port} {}",
            fs::read_to_string(dir.join("host.pub"))?
        ),
    )?;
    fs::write(
        &config,
        format!(
            "Host {alias}
    HostName 127.0.0.1
    User demo
    Port {port}
    IdentityFile {dir}/client
    IdentityAgent none
    IdentitiesOnly yes
    BatchMode yes
    UserKnownHostsFile {dir}/known_hosts
    GlobalKnownHostsFile /dev/null
    StrictHostKeyChecking yes
    ControlMaster auto
    ControlPath {dir}/%C
    ControlPersist 60
",
            dir = dir.display()
        ),
    )?;

    let ssh = OpenSsh {
        alias,
        config: Some(&config),
    };
    let reason = ssh.open().await.err().context("no master yet")?.to_string();
    ensure!(
        reason.contains("ssh lab-jump") && reason.contains("资产"),
        "{reason}"
    );

    let mut master = Command::new("/usr/bin/ssh")
        .arg("-F")
        .arg(&config)
        .args(["-MN", "-oControlPersist=no", alias])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let (tcp, _) = listener.accept().await?;
    let session = server::run_stream(
        Arc::new(server::Config {
            keys: vec![host],
            ..Default::default()
        }),
        tcp,
        Asset {
            client: client.public_key().clone(),
            server,
            root: asset.clone(),
            channel: None,
        },
    )
    .await?;
    let _server = tokio::spawn(session);
    while ssh.check().await.is_err() {
        ensure!(master.try_wait()?.is_none(), "master exited");
        sleep(Duration::from_millis(20)).await;
    }

    let (sftp, guard) = ssh.open().await?;
    let cwd = sftp.canonicalize(".").await?;
    ensure!(Path::new(&cwd) == asset.canonicalize()?);
    let content = "Ferry 堡垒机传输\n".repeat(12000);
    let mut file = sftp.create("roundtrip.txt").await?;
    file.write_all(content.as_bytes()).await?;
    file.shutdown().await?;
    drop(file);
    let mut data = String::new();
    sftp.open("roundtrip.txt")
        .await?
        .read_to_string(&mut data)
        .await?;
    ensure!(data == content && fs::read_to_string(asset.join("roundtrip.txt"))? == content);
    drop(sftp);
    drop(guard);
    ssh.check()
        .await
        .context("closing SFTP must preserve the master")?;
    let (reopened, _guard) = ssh.open().await?;
    ensure!(reopened.canonicalize(".").await? == cwd);

    // Lose the master between the check and the subsystem request. OpenSSH
    // must never fall back to a fresh TCP login, even with a working key.
    ssh.check().await?;
    master.kill().await?;
    let error = reopened.canonicalize(".").await.unwrap_err();
    let message = sftp::describe_error(&error.into());
    ensure!(message.contains("重新连接"), "{message}");
    let mut orphan = ssh.subsystem()?;
    let result = tokio::select! {
        result = orphan.wait() => result?,
        _ = listener.accept() => bail!("unexpected fallback SSH connection"),
    };
    ensure!(!result.success());
    ensure!(ssh.open().await.is_err());
    ensure!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    Ok(())
}
