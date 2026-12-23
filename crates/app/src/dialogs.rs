use super::*;
use ferry_core::Stamp;
use gpui_kit::{Div, rgba};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Mkdir,
    Rename,
    Mode,
    Remove,
    Edit,
}
impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mkdir => "新建文件夹",
            Self::Rename => "重命名",
            Self::Mode => "修改权限",
            Self::Remove => "删除",
            Self::Edit => "编辑文本",
        }
    }
}

pub enum Dialog {
    Directory(Box<directory::DirectoryPicker>),
    Connect(Box<ConnectionForm>),
    Delete(Profile),
    Trust(TrustRequest),
    Auth(authentication::AuthForm),
    Import(Entity<InputState>),
    File(
        Operation,
        Endpoint,
        String,
        Option<Stamp>,
        Entity<InputState>,
    ),
    Editor(Document, Entity<TextareaState>, bool),
    Plan(Plan),
    Targets(Side, BTreeSet<String>),
    Sync(Side),
    Discard(String),
    Error(String),
    Info(String),
    Commands(Entity<InputState>),
}

fn labeled(label: &'static str, input: &Entity<InputState>, cx: &App) -> Div {
    col()
        .gap_1()
        .flex_1()
        .min_w_0()
        .child(muted(label, cx))
        .child(Input::new(input).small())
}
impl Ferry {
    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.dialogs.last(), Some(Dialog::Editor(_, _, true))) {
            return;
        }
        self.dialogs.pop();
        if self.dialogs.is_empty() {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }
    pub(super) fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        match self.dialogs.last_mut() {
            Some(Dialog::Connect(_)) => return self.submit_form(true, cx),
            Some(Dialog::File(..)) => return self.apply_file(cx),
            Some(Dialog::Editor(doc, input, busy)) => {
                if *busy {
                    return Ok(());
                }
                let doc = doc.clone();
                let value = input.read(cx).value().to_string();
                *busy = true;
                self.dispatch(async move { Event::Saved(doc.save(&value).await) });
                return Ok(());
            }
            _ => {}
        }
        let Some(dialog) = self.dialogs.pop() else {
            return Ok(());
        };
        match dialog {
            Dialog::Directory(picker) => self.accept_directory(*picker)?,
            Dialog::Auth(form) => form.submit(cx)?,
            Dialog::Trust(req) => {
                ensure!(!req.answer.is_closed(), "主机确认请求已过期");
                self.store.trust(&req.address, &req.fingerprint)?;
                self.pins.insert(req.address, req.fingerprint);
                let _ = req.answer.send(true);
            }
            Dialog::Delete(profile) => {
                self.delete_profile(&profile)?;
                if matches!(self.dialogs.last(), Some(Dialog::Connect(_))) {
                    self.dialogs.pop();
                }
            }
            Dialog::Discard(id) => self.discard(&id),
            Dialog::Plan(plan) => self.enqueue(plan),
            Dialog::Import(input) => self.import(read(&input, cx)),
            Dialog::Targets(side, targets) => self.plan(
                side,
                None,
                targets.into_iter().map(Site::Server).collect(),
                false,
            ),
            Dialog::Sync(side) => self.transfer(side, None, true),
            _ => {}
        }
        if self.dialogs.is_empty() {
            self.focus.focus(window, cx);
        }
        Ok(())
    }
    fn connection_fields(&self, form: &ConnectionForm, cx: &mut Context<Self>) -> Div {
        col()
            .gap_3()
            .child(
                row()
                    .gap_3()
                    .child(labeled("连接名称", &form.name, cx))
                    .child(labeled("分组", &form.group, cx)),
            )
            .child(
                row()
                    .gap_3()
                    .child(labeled("主机地址", &form.host, cx))
                    .child(div().w(px(105.)).child(labeled("端口", &form.port, cx))),
            )
            .child(
                row()
                    .gap_3()
                    .child(labeled("SSH 用户", &form.user, cx))
                    .child(labeled("初始目录", &form.home, cx)),
            )
            .child(labeled("私钥路径（可选）", &form.key, cx))
            .child(labeled(
                if read(&form.key, cx).trim().is_empty() {
                    "SSH 登录密码（可选）"
                } else {
                    "私钥口令（仅用于本机解锁）"
                },
                &form.secret,
                cx,
            ))
            .child(labeled("跳板连接（可选）", &form.jump, cx))
            .child(
                Checkbox::new("remember")
                    .checked(form.remember)
                    .label("记住已验证的密码或指定私钥口令（不含动态码）")
                    .on_click(cx.listener(|this, checked, _, cx| {
                        if let Some(Dialog::Connect(f)) = this.dialogs.last_mut() {
                            f.remember = *checked;
                        }
                        cx.notify();
                    })),
            )
    }
    fn preview_plan(&self, plan: &Plan, cx: &mut Context<Self>) -> Div {
        let replace = plan.jobs.iter().filter(|j| j.previous.is_some()).count();
        let bytes = plan.jobs.iter().map(Job::total).sum();
        let n = plan.jobs.len();
        col()
            .gap_2()
            .child(format!(
                "共 {n} 项   ·   {}   ·   覆盖 {replace} 项   ·   跳过 {} 项",
                fmt_size(bytes),
                plan.skipped
            ))
            .when(replace > 0, |el| {
                el.child(
                    div()
                        .text_color(cx.theme().danger)
                        .child("确认后将替换以下标记的同名文件。"),
                )
            })
            .children(
                plan.errors
                    .iter()
                    .map(|e| div().text_color(cx.theme().danger).child(e.clone())),
            )
            .when(n > 0, |el| {
                el.child(
                    gpui_kit::uniform_list(
                        "plan",
                        n,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let Some(Dialog::Plan(plan)) = this.dialogs.last() else {
                                return vec![];
                            };
                            range
                                .filter_map(|i| plan.jobs.get(i))
                                .map(|job| {
                                    let overwrite = job.previous.is_some();
                                    row()
                                        .w_full()
                                        .gap_2()
                                        .h(px(34.))
                                        .border_b_1()
                                        .border_color(cx.theme().border)
                                        .child(
                                            div()
                                                .text_color(if overwrite {
                                                    cx.theme().danger
                                                } else {
                                                    accent(cx)
                                                })
                                                .child(if overwrite { "覆盖" } else { "新建" }),
                                        )
                                        .child(grow().truncate().child(format!(
                                            "{}   →   {}  {}",
                                            this.site_name(&job.from.site),
                                            this.site_name(&job.to.site),
                                            job.to.path
                                        )))
                                        .child(muted(fmt_size(job.total()), cx))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .w_full()
                    .h(px(34. * n.min(8) as f32)),
                )
            })
    }
    fn targets_body(&self, side: Side, selected: &BTreeSet<String>, cx: &mut Context<Self>) -> Div {
        let from = self.pane(side).map(|p| &p.site);
        col()
            .gap_3()
            .child("文件将写入各会话当前打开的目录。")
            .children(
                self.tabs
                    .iter()
                    .filter(|s| s.remote.is_some() && Some(&s.pane.site) != from)
                    .map(|s| {
                        let id = s.profile.id.clone();
                        Checkbox::new(format!("target-{id}"))
                            .checked(selected.contains(&id))
                            .label(format!("{}    {}", s.profile.name, s.pane.directory))
                            .on_click(cx.listener(move |this, checked, _, cx| {
                                if let Some(Dialog::Targets(_, ids)) = this.dialogs.last_mut() {
                                    if *checked {
                                        ids.insert(id.clone());
                                    } else {
                                        ids.remove(&id);
                                    }
                                }
                                cx.notify();
                            }))
                    }),
            )
    }
    fn sync_body(&self, side: Side, cx: &App) -> Div {
        let mut body = col().gap_2();
        for (dir, label) in [(side, "源目录"), (side.opposite(), "目标目录")] {
            if let Some(p) = self.pane(dir) {
                body = body.child(muted(label, cx)).child(format!(
                    "{}   {}",
                    self.site_name(&p.site),
                    p.directory
                ));
            }
        }
        body.child(div().p_3().bg(card(cx)).rounded_md().child("将递归比较整个目录，包含隐藏文件。同大小文件会读取双方内容，可能产生网络流量。保留目标端独有文件，跳过符号链接。下一步可预览。"))
    }
    pub fn dialog(&self, d: &Dialog, cx: &mut Context<Self>) -> Div {
        let (title, ok, body) = match d {
            Dialog::Directory(p) => ("选择远程目录", "使用此目录", p.body(cx)),
            Dialog::Connect(f) => (
                if f.existing {
                    "连接设置"
                } else {
                    "新建连接"
                },
                "连接",
                self.connection_fields(f, cx),
            ),
            Dialog::Auth(f) => (f.title(), "继续", f.body(cx)),
            Dialog::Trust(req) => (
                "确认服务器身份",
                "信任并连接",
                col()
                    .gap_3()
                    .child(format!(
                        "首次连接 {}。请通过可信渠道核对服务器指纹。",
                        req.address
                    ))
                    .child(
                        div()
                            .bg(card(cx))
                            .p_3()
                            .rounded_md()
                            .child(req.fingerprint.clone()),
                    )
                    .child(muted(
                        "确认后将保存该指纹。后续指纹不匹配时会拒绝连接。",
                        cx,
                    )),
            ),
            Dialog::Import(input) => (
                "导入 SSH Config",
                "导入",
                col()
                    .gap_3()
                    .child(labeled("本地配置文件", input, cx))
                    .child(muted(
                        "读取明确的 Host 别名及常用字段，跳过重名和 ProxyCommand，不执行任何命令。",
                        cx,
                    )),
            ),
            Dialog::Delete(p) => (
                "删除连接",
                "删除",
                col().child(format!(
                    "删除「{}」的配置、收藏和已保存的凭据？服务器上的文件不受影响。",
                    p.name
                )),
            ),
            Dialog::File(op, _, path, _, input) => (
                op.label(),
                if *op == Operation::Remove {
                    "删除"
                } else {
                    "确定"
                },
                col().gap_3().child(path.clone()).when_else(
                    *op == Operation::Remove,
                    |c| c.child("此操作无法撤销。仅支持删除文件、链接或空目录。"),
                    |c| {
                        c.child(labeled(
                            if *op == Operation::Mode {
                                "八进制权限，例如 644"
                            } else {
                                "名称"
                            },
                            input,
                            cx,
                        ))
                    },
                ),
            ),
            Dialog::Editor(doc, input, busy) => (
                "编辑文本",
                if *busy { "保存中…" } else { "保存" },
                col()
                    .gap_2()
                    .child(
                        muted(
                            format!(
                                "{}   ·   UTF-8   ·   {}",
                                self.site_name(&doc.endpoint.site()),
                                doc.path
                            ),
                            cx,
                        )
                        .truncate(),
                    )
                    .child(Textarea::new(input).h(px(365.))),
            ),
            Dialog::Plan(plan) => ("确认传输", "加入队列", self.preview_plan(plan, cx)),
            Dialog::Targets(side, ids) => (
                if *side == Side::Local {
                    "批量文件分发"
                } else {
                    "跨服务器复制"
                },
                "预览",
                self.targets_body(*side, ids, cx),
            ),
            Dialog::Sync(side) => ("单向目录同步", "开始比较", self.sync_body(*side, cx)),
            Dialog::Discard(id) => (
                "移除任务",
                "移除",
                col().child(format!(
                    "移除「{}」？在线时会清理该任务的临时文件，已完成的文件会保留。",
                    self.queue
                        .jobs
                        .iter()
                        .find(|j| &j.id == id)
                        .map_or("", |j| leaf(&j.to.path))
                )),
            ),
            Dialog::Info(s) => ("传输详情", "关闭", col().child(s.clone())),
            Dialog::Error(s) => ("操作未完成", "知道了", col().child(s.clone())),
            Dialog::Commands(input) => ("命令搜索", "关闭", self.command_list(input, cx)),
        };
        let wide = matches!(d, Dialog::Plan(_) | Dialog::Editor(..));
        let danger = matches!(
            d,
            Dialog::File(Operation::Remove, ..) | Dialog::Discard(_) | Dialog::Delete(_)
        );
        let no_cancel = matches!(d, Dialog::Error(_) | Dialog::Info(_) | Dialog::Commands(_));
        let disabled = matches!(d,Dialog::Directory(p) if p.loading())
            || matches!(d,Dialog::Plan(p) if p.jobs.is_empty())
            || matches!(d,Dialog::Targets(_,ids) if ids.is_empty())
            || matches!(d, Dialog::Editor(_, _, true));
        let mut actions = row().gap_2().justify_end();
        if let Dialog::Connect(form) = d {
            if form.existing {
                let p = form.profile.clone();
                actions = actions.child(button("delete-profile", I::Trash, "删除连接").on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.dialogs.push(Dialog::Delete(p.clone()));
                        cx.notify();
                    }),
                ));
            }
            actions = actions.child(grow()).child(
                Button::new("save-profile")
                    .small()
                    .label("仅保存配置")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Err(e) = this.submit_form(false, cx) {
                            this.error(format!("{e:#}"));
                        }
                        cx.notify();
                    })),
            );
        }
        actions = actions
            .when(!no_cancel, |a| {
                a.child(
                    Button::new("cancel")
                        .ghost()
                        .small()
                        .label("取消")
                        .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx))),
                )
            })
            .child(
                Button::new("ok")
                    .small()
                    .when_else(danger, |b| b.danger(), |b| b.primary())
                    .label(ok)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, w, cx| {
                        if let Err(e) = this.confirm(w, cx) {
                            this.error(format!("{e:#}"));
                        }
                        cx.notify();
                    })),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x07142766))
            .occlude()
            .child(
                col()
                    .w(px(if wide { 740. } else { 508. }))
                    .max_h(gpui_kit::relative(0.94))
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_xl()
                    .shadow_lg()
                    .p_5()
                    .gap_4()
                    .child(
                        row()
                            .child(
                                grow()
                                    .text_size(px(16.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                button("dismiss", I::X, "关闭")
                                    .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("dialog-content")
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .child(actions),
            )
    }
}
