use super::*;
use gpui_kit::{
    Div,
    component::{
        resizable::{h_resizable, resizable_panel, v_resizable},
        tab::{Tab, TabBar},
    },
};

fn app_icon() -> Arc<gpui_kit::Image> {
    static ICON: std::sync::LazyLock<Arc<gpui_kit::Image>> = std::sync::LazyLock::new(|| {
        Arc::new(gpui_kit::Image::from_bytes(
            gpui_kit::ImageFormat::Png,
            include_bytes!("../../../resources/Ferry-small.png").to_vec(),
        ))
    });
    ICON.clone()
}

impl Ferry {
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let mut groups: BTreeMap<&str, Vec<&Profile>> = BTreeMap::new();
        for p in &self.profiles {
            groups.entry(&p.group).or_default().push(p);
        }
        let active = self.tabs.get(self.active).map(|s| &s.profile.id);
        let mut servers = col().gap_1().px_2();
        for (i, (group, profiles)) in groups.into_iter().enumerate() {
            let closed = self.folded.contains(group);
            let group = group.to_owned();
            servers = servers.child(
                row()
                    .id(("group", i))
                    .cursor_pointer()
                    .h(px(30.))
                    .px_1()
                    .gap_1()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(icon(if closed {
                        I::ChevronRight
                    } else {
                        I::ChevronDown
                    }))
                    .child(grow().truncate().child(group.clone()))
                    .child(format!("{}", profiles.len()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.folded.remove(&group) {
                            this.folded.insert(group.clone());
                        }
                        cx.notify();
                    })),
            );
            if closed {
                continue;
            }
            for p in profiles {
                let online = self
                    .tabs
                    .iter()
                    .find(|s| s.profile.id == p.id)
                    .is_some_and(|s| s.online());
                let color = if online {
                    cx.theme().success
                } else if self.connecting.contains(&p.id) {
                    accent(cx)
                } else {
                    cx.theme().muted_foreground
                };
                let chosen = active == Some(&p.id);
                let profile = p.clone();
                let edit = profile.clone();
                let shade = if cx.theme().is_dark() {
                    rgb(0x2b3139)
                } else {
                    rgb(0xe9edf3)
                };
                servers = servers.child(
                    row()
                        .h(px(46.))
                        .px_2()
                        .rounded_md()
                        .when(chosen, |r| r.bg(tint(cx)))
                        .child(
                            row()
                                .id(format!("server-{}", p.id))
                                .flex_1()
                                .h_full()
                                .min_w_0()
                                .gap_2()
                                .cursor_pointer()
                                .hover(move |s| s.bg(shade))
                                .child(icon(I::Server).text_color(if chosen {
                                    accent(cx)
                                } else {
                                    cx.theme().muted_foreground
                                }))
                                .child(
                                    col()
                                        .min_w_0()
                                        .flex_1()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .truncate()
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .child(p.name.clone()),
                                        )
                                        .child(
                                            muted(
                                                if p.bastion_alias.is_some() {
                                                    p.label()
                                                } else {
                                                    format!("{}@{}", p.user, p.host)
                                                },
                                                cx,
                                            )
                                            .text_size(px(11.))
                                            .truncate(),
                                        ),
                                )
                                .child(dot(color))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.open_profile(profile.clone(), w, cx)
                                })),
                        )
                        .child(
                            button(format!("settings-{}", p.id), I::Ellipsis, "编辑连接").on_click(
                                cx.listener(move |this, _, w, cx| {
                                    this.form(Some(edit.clone()), w, cx)
                                }),
                            ),
                        ),
                );
            }
        }
        if self.profiles.is_empty() {
            servers = servers.child(muted("还没有保存的服务器", cx).px_2().py_2());
        }
        let mut favorites = vec![(
            "个人目录".into(),
            Location {
                site: Site::Local,
                path: self.home.clone(),
            },
        )];
        let downloads = format!("{}/Downloads", self.home);
        if std::path::Path::new(&downloads).is_dir() {
            favorites.push((
                "下载".into(),
                Location {
                    site: Site::Local,
                    path: downloads,
                },
            ));
        }
        favorites.extend(self.bookmarks.iter().map(|b| {
            let prefix = if b.site == Site::Local {
                String::new()
            } else {
                format!("{} / ", self.site_name(&b.site))
            };
            (
                format!(
                    "{prefix}{}",
                    if b.path == "/" { "/" } else { leaf(&b.path) }
                ),
                b.clone(),
            )
        }));
        let shortcuts = col()
            .px_2()
            .gap_1()
            .children(favorites.into_iter().enumerate().map(|(i, (name, loc))| {
                let hover = cx.theme().muted;
                let ic = if i == 0 {
                    I::House
                } else if loc.site == Site::Local {
                    I::Folder
                } else {
                    I::FolderHeart
                };
                row()
                    .id(("bookmark", i))
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(icon(ic).text_color(cx.theme().muted_foreground))
                    .child(grow().truncate().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if loc.site != Site::Local {
                            if let Some(index) =
                                this.tabs.iter().position(|t| t.pane.site == loc.site)
                            {
                                this.active = index;
                            } else {
                                this.error(format!("请先连接 {}", this.site_name(&loc.site)));
                                cx.notify();
                                return;
                            }
                        }
                        this.navigate(loc.site.clone(), loc.path.clone());
                        cx.notify();
                    }))
            }));
        let heading = |label: &'static str| {
            muted(label, cx)
                .px_4()
                .pt_4()
                .pb_2()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
        };
        col()
            .size_full()
            .bg(card(cx))
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                row()
                    .h(px(54.))
                    .flex_shrink_0()
                    .px_4()
                    .gap_2()
                    .child(gpui_kit::img(app_icon()).size(px(36.)).flex_shrink_0())
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("Ferry"),
                    ),
            )
            .child(
                div().px_3().pb_2().child(
                    Button::new("new")
                        .w_full()
                        .primary()
                        .icon(I::Plus)
                        .label("新建连接")
                        .on_click(cx.listener(|this, _, w, cx| this.form(None, w, cx))),
                ),
            )
            .child(
                col()
                    .id("sidebar")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(heading("服务器"))
                    .child(servers)
                    .child(heading("常用目录"))
                    .child(shortcuts),
            )
            .child(
                row()
                    .p_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("import")
                            .small()
                            .ghost()
                            .icon(I::FolderInput)
                            .label("导入 SSH Config")
                            .on_click(cx.listener(|this, _, w, cx| this.show_import(w, cx))),
                    ),
            )
    }
    fn tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let tabs = TabBar::new("sessions")
            .underline()
            .selected_index(self.active)
            .children(self.tabs.iter().enumerate().map(|(i, t)| {
                Tab::new()
                    .label(t.profile.name.clone())
                    .prefix(dot(if t.online() {
                        cx.theme().success
                    } else {
                        cx.theme().muted_foreground
                    }))
                    .suffix(button(("close", i), I::X, "关闭会话").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(i, cx);
                        },
                    )))
            }))
            .on_click(cx.listener(|this, i: &usize, _, cx| {
                if *i < this.tabs.len() {
                    this.active = *i;
                    cx.notify();
                }
            }));
        row()
            .h(px(45.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .px_3()
            .gap_2()
            .child(grow().overflow_hidden().when_else(
                self.tabs.is_empty(),
                |r| {
                    r.child(
                        row()
                            .gap_2()
                            .pl_4()
                            .child(icon(I::HardDrive))
                            .child("文件管理"),
                    )
                },
                |r| r.child(tabs),
            ))
            .child(
                button("new-tab", I::Plus, "新连接  ⌘N")
                    .on_click(cx.listener(|this, _, w, cx| this.form(None, w, cx))),
            )
            .child(
                Button::new("palette")
                    .small()
                    .icon(I::Search)
                    .label("搜索命令     ⌘K")
                    .on_click(cx.listener(|this, _, w, cx| this.palette(w, cx))),
            )
            .child(
                button(
                    "theme",
                    if self.dark { I::Sun } else { I::Moon },
                    "切换外观",
                )
                .on_click(cx.listener(|this, _, w, cx| this.toggle_theme(w, cx))),
            )
    }
    pub fn welcome(&self, cx: &mut Context<Self>) -> Div {
        col()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(cx.theme().background)
            .child(
                row()
                    .size(px(62.))
                    .bg(tint(cx))
                    .rounded_xl()
                    .justify_center()
                    .child(Icon::new(I::Server).large().text_color(accent(cx))),
            )
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child("连接远程服务器"),
            )
            .child(muted("从侧栏选择服务器，或添加一个 SFTP 连接。", cx))
            .child(
                row()
                    .mt_2()
                    .gap_2()
                    .child(
                        Button::new("welcome-new")
                            .primary()
                            .icon(I::Plus)
                            .label("新建连接")
                            .on_click(cx.listener(|this, _, w, cx| this.form(None, w, cx))),
                    )
                    .child(
                        Button::new("welcome-import")
                            .icon(I::FolderInput)
                            .label("导入配置")
                            .on_click(cx.listener(|this, _, w, cx| this.show_import(w, cx))),
                    ),
            )
    }
    fn status_bar(&self, cx: &App) -> Div {
        let tab = self.tabs.get(self.active);
        let connected = tab.is_some_and(|t| t.online());
        let speed = self.queue.jobs.iter().map(|j| j.speed).sum();
        row()
            .px_3()
            .gap_2()
            .h(px(28.))
            .flex_shrink_0()
            .bg(card(cx))
            .text_size(px(11.5))
            .text_color(cx.theme().muted_foreground)
            .border_t_1()
            .border_color(cx.theme().border)
            .child(dot(if connected {
                cx.theme().success
            } else {
                cx.theme().muted_foreground
            }))
            .child(if connected {
                "SFTP 已连接"
            } else {
                "未连接"
            })
            .when_some(tab, |r, t| {
                r.child(div().max_w(px(300.)).truncate().child(t.profile.label()))
                    .when(connected, |r| {
                        r.child(icon(I::Activity)).child(format!("{} ms", t.ms))
                    })
            })
            .child(grow().px_3().truncate().child(self.status.clone()))
            .child(icon(I::ArrowDownUp))
            .child(format!("{}/s", fmt_size(speed)))
            .child(format!("  {} 个会话", self.tabs.len()))
    }
}
impl Render for Ferry {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        while self.dialogs.is_empty()
            && let Some(request) = self.pending_auth.pop_front()
        {
            self.handle(request, window, cx);
        }
        let files = h_resizable("dual")
            .child(
                resizable_panel()
                    .size_range(px(360.)..px(3000.))
                    .child(self.file_table(Side::Local, cx)),
            )
            .child(
                resizable_panel()
                    .size_range(px(400.)..px(3000.))
                    .child(self.file_table(Side::Remote, cx)),
            );
        let work = v_resizable("work")
            .child(
                resizable_panel()
                    .size_range(px(300.)..px(3000.))
                    .child(files),
            )
            .child(
                resizable_panel()
                    .size(px(204.))
                    .size_range(px(92.)..px(1000.))
                    .child(self.queue_view(cx)),
            );
        let panels = h_resizable("main")
            .child(
                resizable_panel()
                    .size(px(222.))
                    .size_range(px(184.)..px(350.))
                    .child(self.sidebar(cx)),
            )
            .child(
                resizable_panel().size_range(px(760.)..px(6400.)).child(
                    col()
                        .size_full()
                        .child(self.tab_bar(cx))
                        .child(div().flex_1().min_h_0().child(work)),
                ),
            );
        col()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(13.))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NewConnection, w, cx| {
                if this.dialogs.is_empty() {
                    this.form(None, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SearchCommands, w, cx| this.palette(w, cx)))
            .on_action(cx.listener(|this, _: &Reload, _, cx| {
                if this.dialogs.is_empty() {
                    this.refresh_all();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &EscapeDialog, w, cx| this.dismiss(w, cx)))
            .child(div().min_h_0().flex_1().child(panels))
            .child(self.status_bar(cx))
            .when_some(self.dialogs.last(), |el, d| el.child(self.dialog(d, cx)))
    }
}
