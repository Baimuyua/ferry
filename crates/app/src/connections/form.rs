use super::*;
use gpui_kit::{
    Div,
    component::tab::{Tab, TabBar},
};

pub struct ConnectionForm {
    pub profile: Profile,
    pub bastion: bool,
    pub alias: Entity<InputState>,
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
    pub(super) fn new(
        profile: Profile,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Ferry>,
    ) -> Self {
        Self {
            bastion: profile.bastion_alias.is_some(),
            alias: field(
                profile.bastion_alias.as_deref().unwrap_or(&profile.name),
                "例如 office-jump",
                window,
                cx,
            ),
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
    pub(super) fn values(&self, home: &str, cx: &App) -> Result<Profile> {
        let value = |f: &Entity<InputState>| read(f, cx).trim().to_owned();
        let mut p = self.profile.clone();
        p.name = value(&self.name);
        p.group = value(&self.group);
        p.home = value(&self.home);
        if self.bastion {
            let alias = value(&self.alias);
            if p.name.is_empty() {
                p.name.clone_from(&alias);
            }
            p.bastion_alias = Some(alias);
            p.remember = false;
            p.key.clear();
            p.jump.clear();
            p.auth = None;
        } else {
            p.bastion_alias = None;
            p.host = value(&self.host);
            p.user = value(&self.user);
            p.port = value(&self.port).parse().context("端口必须为 1–65535")?;
            p.key = ferry_core::expand_home(&value(&self.key), home);
            p.jump = value(&self.jump);
            p.remember = self.remember;
            if p.host != self.profile.host
                || p.user != self.profile.user
                || p.port != self.profile.port
            {
                p.auth = None;
            } else if p.key != self.profile.key
                && let Some(auth) = &mut p.auth
            {
                auth.files.clear();
            }
            if p.name.is_empty() {
                p.name = p.host.clone();
            }
        }
        if p.home.is_empty() {
            p.home = ".".into();
        }
        if p.group.is_empty() {
            p.group = "默认分组".into();
        }
        p.validate()?;
        Ok(p)
    }

    fn select_mode(&mut self, bastion: bool, window: &mut Window, cx: &mut Context<Ferry>) {
        if self.bastion == bastion {
            return;
        }
        self.bastion = bastion;
        self.secret.update(cx, |s, cx| s.set_value("", window, cx));
        if bastion && read(&self.alias, cx).is_empty() {
            let name = read(&self.name, cx);
            if ferry_core::validate_alias(name.trim()).is_ok() {
                self.alias
                    .update(cx, |s, cx| s.set_value(name.trim().to_owned(), window, cx));
            }
        }
        let field = if bastion { &self.alias } else { &self.host };
        field.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub fn fields(&self, cx: &mut Context<Ferry>) -> Div {
        let tabs = TabBar::new("connection-mode")
            .underline()
            .selected_index(usize::from(self.bastion))
            .children([Tab::new().label("普通 SSH"), Tab::new().label("堡垒机")])
            .on_click(cx.listener(|this, index: &usize, w, cx| {
                if let Some(Dialog::Connect(form)) = this.dialogs.last_mut() {
                    form.select_mode(*index == 1, w, cx);
                }
            }));
        let body = col().gap_3().child(tabs).child(
            row()
                .gap_3()
                .child(labeled("连接名称", &self.name, cx))
                .child(labeled("分组", &self.group, cx)),
        );
        if self.bastion {
            let alias = read(&self.alias, cx);
            let alias = alias.trim();
            let command = if ferry_core::validate_alias(alias).is_ok() {
                format!("ssh {alias}")
            } else {
                "ssh <别名>".into()
            };
            return body
                .child(labeled("系统 SSH 别名（~/.ssh/config 中的 Host）", &self.alias, cx))
                .child(labeled("初始目录", &self.home, cx))
                .child(col().gap_2().p_3().rounded_md().bg(card(cx))
                    .child("复用已选好资产的 SSH 会话")
                    .child(muted("先在终端执行以下命令，选择目标机器并保持窗口打开。",cx))
                    .child(div().text_color(accent(cx)).truncate().child(command))
                    .child(muted("此别名需启用 ControlMaster 并设置 ControlPath。Ferry 只打开 SFTP 通道，传输前请核对目标资产。",cx)))
                .when(self.profile.remember, |body| body.child(muted("保存后将移除此连接在钥匙串中的原登录凭据。",cx)));
        }
        body.child(
            row()
                .gap_3()
                .child(labeled("主机地址", &self.host, cx))
                .child(div().w(px(105.)).child(labeled("端口", &self.port, cx))),
        )
        .child(
            row()
                .gap_3()
                .child(labeled("SSH 用户", &self.user, cx))
                .child(labeled("初始目录", &self.home, cx)),
        )
        .child(labeled("私钥路径（可选）", &self.key, cx))
        .child(labeled(
            if read(&self.key, cx).trim().is_empty() {
                "SSH 登录密码（可选）"
            } else {
                "私钥口令（仅用于本机解锁）"
            },
            &self.secret,
            cx,
        ))
        .child(labeled("跳板连接（可选）", &self.jump, cx))
        .child(
            Checkbox::new("remember")
                .checked(self.remember)
                .label("记住已验证的密码或指定私钥口令（不含动态码）")
                .on_click(cx.listener(|this, checked, _, cx| {
                    if let Some(Dialog::Connect(f)) = this.dialogs.last_mut() {
                        f.remember = *checked;
                    }
                    cx.notify();
                })),
        )
    }
}
