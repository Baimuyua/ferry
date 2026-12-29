use super::*;
use ferry_ssh::{AuthRequest, Challenge, Login};
use gpui_kit::Div;
use zeroize::Zeroizing;

pub struct AuthForm {
    pub request: AuthRequest,
    pub(super) inputs: Vec<Entity<InputState>>,
}

fn server_text(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(2048)
        .collect()
}

impl AuthForm {
    pub fn title(&self) -> &'static str {
        match self.request.kind {
            Challenge::Password => "SSH 密码认证",
            Challenge::Passphrase => "解锁本地私钥",
            Challenge::Interactive => "SSH 交互式认证",
        }
    }
    pub fn body(&self, cx: &App) -> Div {
        let req = &self.request;
        col()
            .gap_3()
            .child(
                row()
                    .gap_2()
                    .child(icon(I::Server))
                    .child(div().text_color(accent(cx)).child(req.target.clone())),
            )
            .when(!req.message.is_empty(), |el| {
                el.child(
                    div()
                        .bg(card(cx))
                        .rounded_md()
                        .p_3()
                        .child(server_text(&req.message)),
                )
            })
            .children(req.prompts.iter().zip(&self.inputs).map(|(p, input)| {
                let mut label = server_text(&p.prompt);
                if label.trim().is_empty() {
                    label = "请输入响应".into();
                }
                col()
                    .gap_1()
                    .child(muted(label, cx))
                    .child(Input::new(input))
            }))
            .when(req.kind == Challenge::Interactive, |el| {
                el.child(muted(
                    "以上问题由服务器提供。响应只用于本次验证，不会保存到钥匙串。",
                    cx,
                ))
            })
    }

    pub fn submit(self, cx: &App) -> Result<()> {
        let values = self
            .inputs
            .iter()
            .map(|i| Zeroizing::new(read(i, cx)))
            .collect();
        self.request
            .answer
            .send(values)
            .map_err(|_| anyhow::anyhow!("此认证请求已过期"))
    }
}

impl Ferry {
    pub fn challenge(&mut self, request: AuthRequest, window: &mut Window, cx: &mut Context<Self>) {
        if request.answer.is_closed() {
            return;
        }
        let inputs = request
            .prompts
            .iter()
            .map(|p| {
                let input = cx.new(|cx| InputState::new(window, cx).masked(!p.echo));
                cx.subscribe_in(&input, window, |this, field, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. })
                        && let Some(Dialog::Auth(form)) = this.dialogs.last()
                        && let Some(index) = form.inputs.iter().position(|item| item == field)
                    {
                        if let Some(next) = form.inputs.get(index + 1) {
                            next.update(cx, |i, cx| i.focus(window, cx));
                        } else if let Err(e) = this.confirm(window, cx) {
                            this.error(format!("{e:#}"));
                        }
                        cx.notify();
                    }
                })
                .detach();
                input
            })
            .collect::<Vec<_>>();
        if let Some(first) = inputs.first() {
            first.update(cx, |i, cx| i.focus(window, cx));
        }
        self.dialogs
            .push(Dialog::Auth(AuthForm { request, inputs }));
    }
}

async fn authenticate(
    profile: &Profile,
    secret: Zeroizing<String>,
    pin: Option<String>,
    via: Option<Arc<Transport>>,
    tx: &UnboundedSender<Event>,
) -> Result<(Arc<Transport>, Option<Zeroizing<String>>)> {
    let prompts = tx.clone();
    let saved = secret.is_empty() && profile.remember;
    let mut login = Login::system(secret, move |req| {
        let _ = prompts.send(Event::Auth(req));
    })?;
    if saved {
        let p = profile.clone();
        login.use_saved(move || credentials::read(&p));
    }
    let trust = tx.clone();
    let channel = Transport::connect_with(profile, &mut login, pin, via, move |req| {
        let _ = trust.send(Event::Trust(req));
    })
    .await?;
    Ok((channel, login.take_verified()))
}

/// Each hop has its own host pin, credential source and authentication dialogue.
pub async fn connect(
    mut p: Profile,
    secret: Zeroizing<String>,
    remember: bool,
    chain: Vec<Profile>,
    mut via: Option<Arc<Transport>>,
    pins: BTreeMap<String, String>,
    tx: UnboundedSender<Event>,
) -> Event {
    let result = async {
        if p.bastion_alias.is_some() {
            ensure!(
                chain.is_empty() && via.is_none(),
                "堡垒机模式不使用普通 SSH 跳板"
            );
            let remote = Remote::reuse(&p).await?;
            let ms = remote.latency().await?;
            return Ok((remote, ms, None));
        }
        for jump in chain.into_iter().rev() {
            let (channel, _) = authenticate(
                &jump,
                Zeroizing::default(),
                pins.get(&jump.address()).cloned(),
                via,
                &tx,
            )
            .await
            .with_context(|| format!("跳板 {} 连接失败", jump.label()))?;
            via = Some(channel);
        }
        let (channel, verified) =
            authenticate(&p, secret, pins.get(&p.address()).cloned(), via, &tx).await?;
        let remote = Remote::start(p.id.clone(), channel).await?;
        let ms = remote.latency().await?;
        let mut warning = None;
        if remember && let Some(value) = verified {
            let profile = p.clone();
            let written =
                tokio::task::spawn_blocking(move || credentials::write(&profile, &value)).await?;
            match written {
                Ok(()) => p.remember = true,
                Err(e) => warning = Some(e.to_string()),
            }
        }
        Ok((remote, ms, warning))
    }
    .await;
    Event::Connected(p, result)
}
