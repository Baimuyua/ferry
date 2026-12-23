//! Authentication over real loopback SSH with isolated homes and agent sockets.
#![cfg(unix)]
mod common;

use anyhow::{Result, ensure};
use common::make_key;
use ferry_core::{Profile, new_id};
use ferry_ssh::{AuthRequest, Cancelled, Challenge, Login, Transport};
use russh::{
    MethodKind as Method, MethodSet,
    keys::{HashAlg, PublicKey, agent::client::AgentClient},
    server::{self, Auth, Response, VerifiedPublicKey},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

const PUBLIC: &[Method] = &[Method::PublicKey];
const INTERACTIVE: &[Method] = &[Method::KeyboardInteractive];
const PASSWORD: &[Method] = &[Method::Password];

struct Server {
    key: Option<PublicKey>,
    further: Option<&'static [Method]>,
    round: usize,
    password: String,
}
impl server::Handler for Server {
    type Error = anyhow::Error;

    async fn auth_publickey(&mut self, _: &str, k: VerifiedPublicKey<'_>) -> Result<Auth> {
        if !self
            .key
            .as_ref()
            .is_some_and(|pk| pk.key_data() == k.public_key.key_data())
        {
            return Ok(Auth::reject());
        }
        if let Some(next) = self.further {
            Ok(Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(next)),
                partial_success: true,
            })
        } else {
            Ok(Auth::Accept)
        }
    }
    async fn auth_password(&mut self, _: &str, pw: &str) -> Result<Auth> {
        Ok(if pw == self.password {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }
    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        answers: Option<Response<'a>>,
    ) -> Result<Auth> {
        let values = answers
            .into_iter()
            .flatten()
            .map(|v| v.to_vec())
            .collect::<Vec<_>>();
        let prompts = match self.round {
            0 => vec![],
            1 if values.is_empty() => vec![("account".into(), true), ("code".into(), false)],
            2 if values == [b"test".to_vec(), b"once".to_vec()] => vec![("approval".into(), false)],
            3 if values == [b"confirm".to_vec()] => return Ok(Auth::Accept),
            _ => return Ok(Auth::reject()),
        };
        self.round += 1;
        Ok(Auth::Partial {
            name: "Demo".into(),
            instructions: "verify".into(),
            prompts: prompts.into(),
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    profile: Profile,
    pin: String,
    password: String,
}
impl Fixture {
    async fn new(
        methods: &[Method],
        key: Option<PublicKey>,
        further: Option<&'static [Method]>,
    ) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let host = make_key(&dir.path().join("server"))?;
        let pin = host.public_key().fingerprint(HashAlg::Sha256).to_string();
        let cfg = Arc::new(server::Config {
            keys: vec![host],
            methods: MethodSet::from(methods),
            auth_rejection_time: Duration::from_millis(1),
            ..Default::default()
        });
        let home = dir.path().join("home");
        fs::create_dir_all(home.join(".ssh"))?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let profile = Profile {
            name: "loopback".into(),
            host: "127.0.0.1".into(),
            port: listener.local_addr()?.port(),
            user: "test".into(),
            ..Default::default()
        };
        let password = new_id();
        let server = Server {
            key,
            further,
            round: 0,
            password: password.clone(),
        };
        tokio::spawn(async move {
            if let Ok((socket, _)) = listener.accept().await
                && let Ok(session) = server::run_stream(cfg, socket, server).await
            {
                let _ = session.await;
            }
        });
        Ok(Self {
            _dir: dir,
            home,
            profile,
            pin,
            password,
        })
    }

    fn login(&self, ask: impl Fn(AuthRequest) + Send + Sync + 'static) -> Login {
        Login::new(self.home.clone(), None, Zeroizing::default(), ask)
    }

    async fn connect(&self, login: &mut Login) -> Result<Arc<Transport>> {
        timeout(
            Duration::from_secs(10),
            Transport::connect_with(&self.profile, login, Some(self.pin.clone()), None, |_| {
                panic!("host was pinned")
            }),
        )
        .await?
    }
}

struct LocalAgent {
    socket: PathBuf,
    _process: tokio::process::Child,
    _dir: tempfile::TempDir,
}
impl LocalAgent {
    async fn start(path: &Path) -> Result<Self> {
        // Use a short, private socket path. Never inherit or modify the user's running agent.
        let dir = tempfile::tempdir_in("/tmp")?;
        let socket = dir.path().join("agent");
        let child = tokio::process::Command::new("ssh-agent")
            .env_remove("SSH_AUTH_SOCK")
            .args(["-D", "-a"])
            .arg(&socket)
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let instance = Self {
            _process: child,
            socket,
            _dir: dir,
        };
        let mut conn = timeout(Duration::from_secs(4), async {
            loop {
                if let Ok(conn) = AgentClient::connect_uds(&instance.socket).await {
                    break conn;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        conn.add_identity(&russh::keys::load_secret_key(path, None)?, &[])
            .await?;
        Ok(instance)
    }
}

fn respond(req: AuthRequest, values: &[&str]) {
    assert!(
        req.answer
            .send(
                values
                    .iter()
                    .map(|s| Zeroizing::new(s.to_string()))
                    .collect()
            )
            .is_ok()
    );
}
fn no_prompt(_: AuthRequest) {
    panic!("unexpected prompt")
}

#[tokio::test]
async fn open_ssh_agent_signs_without_local_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("agent-key");
    let key = make_key(&path)?;
    let agent = LocalAgent::start(&path).await?;
    let f = Fixture::new(PUBLIC, Some(key.public_key().clone()), None).await?;
    let mut login = Login::new(
        f.home.clone(),
        Some(agent.socket.clone()),
        Zeroizing::default(),
        no_prompt,
    );
    login.use_saved(|| panic!("must not request an unused keychain secret"));
    assert_eq!(f.connect(&mut login).await?.authenticated_by, "SSH Agent");
    assert!(login.take_verified().is_none());
    Ok(())
}

#[tokio::test]
async fn identities_only_filters_and_accepts_matching_agent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("key");
    let key = make_key(&path)?;
    let agent = LocalAgent::start(&path).await?;
    for accept in [false, true] {
        let f = Fixture::new(PUBLIC, Some(key.public_key().clone()), None).await?;
        let public = f.home.join(".ssh/selected.pub");
        if accept {
            fs::copy(path.with_extension("pub"), &public)?;
        }
        fs::write(
            f.home.join(".ssh/config"),
            format!(
                "Host 127.*\n IdentitiesOnly yes\n IdentityAgent {}\n IdentityFile ~/.ssh/selected.pub\n",
                agent.socket.display()
            ),
        )?;
        let mut login = f.login(no_prompt);
        assert_eq!(f.connect(&mut login).await.is_ok(), accept);
    }
    Ok(())
}

#[tokio::test]
async fn keyboard_interactive_and_key_then_mfa() -> Result<()> {
    for require_key in [false, true] {
        let dir = tempfile::tempdir()?;
        let key = make_key(&dir.path().join("client"))?;
        let f = Fixture::new(
            if require_key { PUBLIC } else { INTERACTIVE },
            Some(key.public_key().clone()),
            Some(INTERACTIVE),
        )
        .await?;
        fs::copy(dir.path().join("client"), f.home.join(".ssh/id_ed25519"))?;
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let mut login = f.login(move |req| {
            assert_eq!(req.kind, Challenge::Interactive);
            assert!(req.target.starts_with("test@127.0.0.1:"));
            assert!(req.message.contains("verify"));
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                assert_eq!(req.prompts.len(), 2);
                assert!(req.prompts[0].echo);
                assert!(!req.prompts[1].echo);
                respond(req, &["test", "once"]);
            } else {
                assert_eq!(req.prompts.len(), 1);
                respond(req, &["confirm"]);
            }
        });
        let t = f.connect(&mut login).await?;
        assert_eq!(
            t.authenticated_by,
            if require_key {
                "私钥 + 交互认证"
            } else {
                "交互认证"
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(login.take_verified().is_none());
    }
    Ok(())
}

#[tokio::test]
async fn cancel_stops_fallback_and_batch_disables_prompts() -> Result<()> {
    let f = Fixture::new(&[Method::KeyboardInteractive, Method::Password], None, None).await?;
    let mut login = f.login(|req| assert_eq!(req.kind, Challenge::Interactive));
    let error = f.connect(&mut login).await.err().unwrap();
    assert!(error.is::<Cancelled>());
    let f = Fixture::new(PASSWORD, None, None).await?;
    fs::write(f.home.join(".ssh/config"), "Host *\n BatchMode yes")?;
    assert!(f.connect(&mut f.login(no_prompt)).await.is_err());
    Ok(())
}

#[tokio::test]
async fn explicit_passphrase_is_never_sent_as_password() -> Result<()> {
    let mut f = Fixture::new(PASSWORD, None, None).await?;
    f.profile.key = "/unused/key".into();
    let value = f.password.clone();
    let mut login = Login::new(f.home.clone(), None, Zeroizing::new(new_id()), move |req| {
        assert_eq!(req.kind, Challenge::Password);
        respond(req, &[&value]);
    });
    assert_eq!(f.connect(&mut login).await?.authenticated_by, "密码");
    assert!(login.take_verified().is_none());
    Ok(())
}

#[tokio::test]
async fn missing_agent_does_not_block_encrypted_default_key() -> Result<()> {
    let src = tempfile::tempdir()?;
    let path = src.path().join("locked");
    let phrase = new_id();
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-a", "1", "-N", &phrase, "-f"])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "temporary key generation");
    let public = russh::keys::load_public_key(path.with_extension("pub"))?;
    let f = Fixture::new(PUBLIC, Some(public), None).await?;
    fs::copy(path, f.home.join(".ssh/id_ed25519"))?;
    let mut login = Login::new(
        f.home.clone(),
        Some(f.home.join("missing")),
        Zeroizing::default(),
        move |req| {
            assert_eq!(req.kind, Challenge::Passphrase);
            assert!(!req.prompts[0].echo);
            respond(req, &[&phrase]);
        },
    );
    assert_eq!(f.connect(&mut login).await?.authenticated_by, "私钥");
    assert!(login.take_verified().is_none());
    Ok(())
}

#[tokio::test]
async fn password_prompt_only_saves_a_verified_credential() -> Result<()> {
    for accepted in [true, false] {
        let f = Fixture::new(PASSWORD, None, None).await?;
        let pw = if accepted {
            f.password.clone()
        } else {
            new_id()
        };
        let mut login = f.login(move |req| {
            assert_eq!(req.kind, Challenge::Password);
            respond(req, &[&pw]);
        });
        assert_eq!(f.connect(&mut login).await.is_ok(), accepted);
        assert_eq!(login.take_verified().is_some(), accepted);
    }
    Ok(())
}

#[tokio::test]
async fn prefer_automatic_key_over_reusing_password_and_respect_agent_none() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = make_key(&dir.path().join("key"))?;
    let agent = LocalAgent::start(&dir.path().join("key")).await?;
    let f = Fixture::new(
        &[Method::Password, Method::PublicKey],
        Some(key.public_key().clone()),
        None,
    )
    .await?;
    fs::copy(dir.path().join("key"), f.home.join(".ssh/id_ed25519"))?;
    fs::write(f.home.join(".ssh/config"), "Host *\n IdentityAgent none")?;
    let mut login = Login::new(
        f.home.clone(),
        Some(agent.socket.clone()),
        Zeroizing::default(),
        no_prompt,
    );
    login.use_saved(|| panic!("should not read password when keys work"));
    assert_eq!(f.connect(&mut login).await?.authenticated_by, "私钥");
    Ok(())
}

#[tokio::test]
async fn keychain_is_not_read_before_host_trust_or_rewritten_on_reuse() -> Result<()> {
    let mut f = Fixture::new(PASSWORD, None, None).await?;
    f.pin = "different".into();
    let mut login = f.login(no_prompt);
    login.use_saved(|| panic!("must not read before checking host key"));
    assert!(f.connect(&mut login).await.is_err());
    let f = Fixture::new(PASSWORD, None, None).await?;
    let mut login = f.login(no_prompt);
    let value = f.password.clone();
    login.use_saved(move || Ok(Zeroizing::new(value)));
    assert_eq!(f.connect(&mut login).await?.authenticated_by, "密码");
    assert!(login.take_verified().is_none());
    Ok(())
}

#[tokio::test]
async fn declared_files_in_order_and_agent_only_mode() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = make_key(&dir.path().join("key"))?;
    for disabled in [false, true] {
        let f = Fixture::new(PUBLIC, Some(key.public_key().clone()), None).await?;
        fs::copy(dir.path().join("key"), f.home.join(".ssh/id_ed25519"))?;
        let config = if disabled {
            "IdentityFile none"
        } else {
            "IdentityFile ~/.ssh/missing\nIdentityFile ~/.ssh/id_ed25519"
        };
        fs::write(f.home.join(".ssh/config"), config)?;
        assert_eq!(f.connect(&mut f.login(no_prompt)).await.is_err(), disabled);
    }
    Ok(())
}
