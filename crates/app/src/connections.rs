use super::*;
use zeroize::Zeroizing;

pub struct Session {
    pub profile: Profile,
    pub pane: Pane,
    pub remote: Option<Arc<Remote>>,
    pub ms: u64,
}
pub struct ConnectionForm {
    pub profile: Profile,
    pub name: Entity<InputState>,
    pub group: Entity<InputState>,
    pub host: Entity<InputState>,
    pub port: Entity<InputState>,
    pub user: Entity<InputState>,
    pub key: Entity<InputState>,
    pub secret: Entity<InputState>,
    pub jump: Entity<InputState>,
    pub home: Entity<InputState>,
    pub remember: bool,
    pub existing: bool,
}
impl ConnectionForm {
    fn new(profile: Profile, existing: bool, window: &mut Window, cx: &mut Context<Ferry>) -> Self {
        Self {
            name: field(&profile.name, "例如 gpu-train-01", window, cx),
            group: field(&profile.group, "默认分组", window, cx),
            host: field(&profile.host, "域名或 IP 地址", window, cx),
            port: field(&profile.port.to_string(), "22", window, cx),
            user: field(&profile.user, "用户名", window, cx),
            key: field(
                &profile.key,
                "留空自动使用 SSH Agent 和默认私钥",
                window,
                cx,
            ),
            secret: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(if profile.remember {
                        "留空使用已保存的凭据"
                    } else {
                        "免密登录请留空，需要时将提示输入"
                    })
            }),
            jump: field(&profile.jump, "已保存的连接名称，可留空", window, cx),
            home: field(&profile.home, "默认打开登录目录", window, cx),
            remember: profile.remember,
            profile,
            existing,
        }
    }
    fn values(&self, home: &str, cx: &App) -> Result<Profile> {
        let value = |f: &Entity<InputState>| read(f, cx).trim().to_owned();
        let mut p = Profile {
            id: self.profile.id.clone(),
            name: value(&self.name),
            host: value(&self.host),
            group: value(&self.group),
            port: value(&self.port).parse().context("端口必须为 1–65535")?,
            user: value(&self.user),
            auth: self.profile.auth.clone(),
            key: ferry_core::expand_home(&value(&self.key), home),
            jump: value(&self.jump),
            home: value(&self.home),
            remember: self.remember,
        };
        if p.host != self.profile.host || p.user != self.profile.user || p.port != self.profile.port
        {
            p.auth = None;
        } else if p.key != self.profile.key
            && let Some(auth) = &mut p.auth
        {
            auth.files.clear();
        }
        if p.home.is_empty() {
            p.home = ".".into();
        }
        if p.name.is_empty() {
            p.name = p.host.clone();
        }
        if p.group.is_empty() {
            p.group = "默认分组".into();
        }
        p.validate()?;
        Ok(p)
    }
}
impl Ferry {
    pub fn form(&mut self, p: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let existing = p.is_some();
        let form = ConnectionForm::new(p.unwrap_or_default(), existing, window, cx);
        cx.subscribe_in(&form.key, window, |this, key, event, window, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(Dialog::Connect(form)) = this.dialogs.last()
                && &form.key == key
            {
                // Changing the identity must never reinterpret a passphrase as a password.
                if !form.secret.read(cx).value().is_empty() {
                    form.secret.update(cx, |s, cx| s.set_value("", window, cx));
                }
                cx.notify();
            }
        })
        .detach();
        let input = if existing { &form.secret } else { &form.name };
        input.update(cx, |i, cx| i.focus(window, cx));
        self.dialogs.push(Dialog::Connect(Box::new(form)));
        cx.notify();
    }

    pub fn submit_form(&mut self, connect: bool, cx: &mut Context<Self>) -> Result<()> {
        let Some(Dialog::Connect(form)) = self.dialogs.last() else {
            return Ok(());
        };
        let mut p = form.values(&self.home, cx)?;
        let secret = Zeroizing::new(read(&form.secret, cx));
        if !connect {
            ensure!(
                secret.is_empty(),
                "保存配置不写入密码，请留空或使用「连接」验证后保存"
            );
        }
        ensure!(
            secret.is_empty()
                || !self
                    .tabs
                    .iter()
                    .any(|s| s.profile.id == p.id && s.remote.is_some()),
            "请先关闭会话再更换凭据"
        );
        ensure!(
            !self
                .profiles
                .iter()
                .any(|s| s.id != p.id && s.name == p.name),
            "连接名称重复"
        );
        ensure!(!self.connecting.contains(&p.id), "此连接正在建立");
        if !p.jump.is_empty() {
            ensure!(
                self.profiles
                    .iter()
                    .any(|s| s.name == p.jump && s.id != p.id),
                "请先保存跳板连接，再填写它的名称"
            );
        }
        let old = &form.profile;
        let changed = old.identity() != p.identity();
        if form.existing {
            if old.name != p.name {
                ensure!(
                    !self.profiles.iter().any(|x| x.jump == old.name),
                    "此连接仍用作跳板，暂不能更名"
                );
            }
            if changed {
                self.check_unused(old)?;
                ensure!(
                    !self.tabs.iter().any(|s| s.profile.id == p.id),
                    "请先关闭已打开的会话再更改主机或身份"
                );
            }
            if old.remember && (!p.remember || changed) {
                credentials::forget(old)?;
            }
            if changed {
                p.id = ferry_core::new_id();
                for bookmark in &mut self.bookmarks {
                    if bookmark.site == Site::Server(old.id.clone()) {
                        bookmark.site = Site::Server(p.id.clone());
                    }
                }
            }
        }
        let remember = p.remember;
        p.remember = old.remember && !changed && remember;
        if let Some(old_entry) = self.profiles.iter_mut().find(|s| s.id == old.id) {
            *old_entry = p.clone();
        } else {
            self.profiles.push(p.clone());
        }
        if let Some(s) = self.tabs.iter_mut().find(|s| s.profile.id == p.id) {
            s.profile = p.clone();
        }
        self.dialogs.pop();
        self.persist();
        if connect {
            self.start_connection(p, secret, remember)?;
        } else {
            self.status = "连接配置已保存".into();
        }
        Ok(())
    }
    fn check_unused(&self, p: &Profile) -> Result<()> {
        ensure!(
            !self
                .queue
                .jobs
                .iter()
                .any(|j| j.involves(&Site::Server(p.id.clone())) && j.state != State::Done),
            "此连接有未完成的任务，请先处理"
        );
        ensure!(!self.connecting.contains(&p.id), "正在连接，请稍后再试");
        Ok(())
    }
    pub fn delete_profile(&mut self, p: &Profile) -> Result<()> {
        self.check_unused(p)?;
        ensure!(
            !self.profiles.iter().any(|s| s.jump == p.name),
            "还有连接使用该跳板"
        );
        ensure!(
            !self.tabs.iter().any(|s| s.profile.id == p.id),
            "请先关闭这个标签"
        );
        if p.remember {
            credentials::forget(p)?;
        }
        self.profiles.retain(|s| s.id != p.id);
        self.bookmarks
            .retain(|b| b.site != Site::Server(p.id.clone()));
        self.persist();
        Ok(())
    }
    pub fn open_profile(&mut self, p: Profile, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|s| s.profile.id == p.id && s.remote.is_some())
        {
            self.active = i;
        } else {
            let remember = p.remember;
            if let Err(e) = self.start_connection(p, Zeroizing::default(), remember) {
                self.error(format!("{e:#}"));
            }
        }
        cx.notify();
    }
    fn start_connection(
        &mut self,
        p: Profile,
        secret: Zeroizing<String>,
        remember: bool,
    ) -> Result<()> {
        ensure!(!self.connecting.contains(&p.id), "正在连接");
        let mut via = None;
        let mut chain = Vec::new();
        let mut next = p.jump.clone();
        let mut visited = HashSet::from([p.id.clone()]);
        while !next.is_empty() {
            let jump = self
                .profiles
                .iter()
                .find(|x| x.name == next)
                .with_context(|| format!("找不到跳板 {next}，请在连接设置中指定已保存的名称"))?;
            ensure!(visited.insert(jump.id.clone()), "跳板连接出现循环");
            if let Some(r) = self
                .tabs
                .iter()
                .find(|s| s.profile.id == jump.id)
                .and_then(|s| s.remote.clone())
            {
                via = Some(r.transport.clone());
                break;
            }
            next = jump.jump.clone();
            chain.push(jump.clone());
        }
        if let Some(i) = self
            .tabs
            .iter()
            .position(|s| s.profile.id == p.id && s.remote.is_some())
        {
            self.active = i;
            self.status = "已切换到现有会话".into();
            return Ok(());
        }
        self.status = format!("正在连接 {}…", p.name);
        self.connecting.insert(p.id.clone());
        self.dispatch(authentication::connect(
            p,
            secret,
            remember,
            chain,
            via,
            self.pins.clone(),
            self.sender.clone(),
        ));
        Ok(())
    }
    pub fn connected(
        &mut self,
        profile: Profile,
        result: Result<(Arc<Remote>, u64, Option<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connecting.remove(&profile.id);
        self.dialogs.retain(|dialog| match dialog {
            Dialog::Auth(form) => !form.request.answer.is_closed(),
            Dialog::Trust(req) => !req.answer.is_closed(),
            _ => true,
        });
        let (remote, ms, warning) = match result {
            Ok(v) => v,
            Err(e) if e.is::<ferry_ssh::Cancelled>() => {
                self.status = format!("已取消连接 {}", profile.name);
                return;
            }
            Err(e) => {
                let name = profile.name.clone();
                if self.dialogs.is_empty() {
                    self.form(Some(profile), window, cx);
                }
                self.error(format!("无法连接 {name} · {e:#}"));
                return;
            }
        };
        let id = profile.id.clone();
        if let Some(p) = self.profiles.iter_mut().find(|p| p.id == id) {
            p.remember = profile.remember;
        }
        let site = Site::Server(id.clone());
        let dir = profile.home.clone();
        let pane = Pane::new(site.clone(), dir.clone(), window, cx);
        let session = Session {
            profile,
            pane,
            ms,
            remote: Some(remote.clone()),
        };
        if let Some(i) = self.tabs.iter().position(|s| s.profile.id == id) {
            self.tabs[i] = session;
            self.active = i;
        } else {
            self.tabs.push(session);
            self.active = self.tabs.len() - 1;
        }
        self.persist();
        self.status = format!(
            "已连接 {} · {}",
            self.site_name(&site),
            remote.transport.authenticated_by
        );
        self.navigate(site, dir);
        self.pump();
        if let Some(w) = warning {
            self.error(format!("已连接，凭据未能写入钥匙串 · {w}"));
        }
        let weak = Arc::downgrade(&remote);
        let tx = self.sender.clone();
        self.runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(12)).await;
                let Some(remote) = weak.upgrade() else { break };
                match remote.latency().await {
                    Ok(ms) => {
                        if tx.send(Event::Ping(id.clone(), ms)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Event::Offline(id, e.to_string()));
                        break;
                    }
                }
            }
        });
    }
    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(s) = self.tabs.get(index) {
            let site = &s.pane.site;
            if self
                .queue
                .jobs
                .iter()
                .any(|j| j.involves(site) && (j.state.busy() || j.state == State::Queued))
            {
                self.error("请先暂停正在执行或等待的任务");
                cx.notify();
                return;
            }
            self.tabs.remove(index);
            if self.active >= index && self.active > 0 {
                self.active -= 1;
            }
            self.status = "会话已关闭".into();
            cx.notify();
        }
    }
}

impl Session {
    pub fn online(&self) -> bool {
        self.remote.is_some()
            || (cfg!(feature = "preview") && std::env::var_os("FERRY_PREVIEW_DIR").is_some())
    }
}
