mod selection;
use super::*;
use gpui_kit::{Div, uniform_list};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}
impl Side {
    pub fn opposite(self) -> Self {
        if self == Self::Local {
            Self::Remote
        } else {
            Self::Local
        }
    }
    fn key(self) -> &'static str {
        if self == Self::Local {
            "local"
        } else {
            "remote"
        }
    }
}
pub struct Pane {
    pub site: Site,
    pub path: Entity<InputState>,
    pub search: Entity<InputState>,
    pub directory: String,
    pub entries: Vec<Entry>,
    pub visible: Vec<usize>,
    pub selected: Arc<BTreeSet<String>>,
    pub loading: bool,
    pub request: String,
    anchor: Option<usize>,
}
impl Pane {
    pub fn new(
        site: Site,
        directory: String,
        window: &mut Window,
        cx: &mut Context<Ferry>,
    ) -> Self {
        let path = field(&directory, "输入路径并回车", window, cx);
        let search = field("", "搜索当前目录", window, cx);
        let id = site.clone();
        cx.subscribe_in(&path, window, move |this, input, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let text = read(input, cx);
                let dest = if id == Site::Local {
                    ferry_core::expand_home(&text, &this.home)
                } else {
                    text
                };
                if let Some(p) = this.pane_mut(&id) {
                    let path = if dest.starts_with('/') || !p.directory.starts_with('/') {
                        dest
                    } else {
                        format!("{}/{}", p.directory, dest)
                    };
                    this.navigate(id.clone(), path);
                    cx.notify();
                }
            }
        })
        .detach();
        let id = site.clone();
        cx.subscribe_in(&search, window, move |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(p) = this.pane_mut(&id) {
                    p.filter(cx);
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            site,
            path,
            search,
            directory,
            entries: vec![],
            visible: vec![],
            selected: Arc::default(),
            loading: false,
            request: String::new(),
            anchor: None,
        }
    }
}

#[derive(Clone)]
struct DragFiles {
    side: Side,
    site: Site,
    dir: String,
    names: Arc<BTreeSet<String>>,
}
impl Render for DragFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        row()
            .px_3()
            .py_2()
            .gap_2()
            .bg(cx.theme().background)
            .border_1()
            .border_color(accent(cx))
            .rounded_md()
            .child(icon(I::Copy))
            .child(if self.names.len() > 1 {
                format!("{} 个项目", self.names.len())
            } else {
                self.names.first().cloned().unwrap_or_default()
            })
    }
}
impl Ferry {
    pub fn pane(&self, side: Side) -> Option<&Pane> {
        match side {
            Side::Local => Some(&self.local),
            Side::Remote => self.tabs.get(self.active).map(|t| &t.pane),
        }
    }
    pub fn pane_mut(&mut self, site: &Site) -> Option<&mut Pane> {
        match site {
            Site::Local => Some(&mut self.local),
            Site::Server(_) => self
                .tabs
                .iter_mut()
                .find(|s| s.pane.site == *site)
                .map(|s| &mut s.pane),
        }
    }
    pub fn endpoint(&self, site: &Site) -> Option<Endpoint> {
        match site {
            Site::Local => Some(Endpoint::Local),
            Site::Server(_) => self
                .tabs
                .iter()
                .find(|s| s.pane.site == *site)?
                .remote
                .clone()
                .map(Endpoint::Remote),
        }
    }
    pub fn navigate(&mut self, site: Site, directory: String) {
        let Some(ep) = self.endpoint(&site) else {
            self.status = "请先连接服务器".into();
            return;
        };
        let Some(p) = self.pane_mut(&site) else {
            return;
        };
        p.loading = true;
        let token = ferry_core::new_id();
        p.request = token.clone();
        self.dispatch(async move {
            let result = ep.read_directory(&directory).await;
            Event::Listing(site, token, result)
        });
    }
    pub fn refresh(&mut self, site: Site) {
        if let Some(p) = self.pane_mut(&site) {
            let dir = p.directory.clone();
            self.navigate(site, dir);
        }
    }
    pub fn refresh_all(&mut self) {
        self.refresh(Site::Local);
        for site in self
            .tabs
            .iter()
            .filter(|s| s.online())
            .map(|s| s.pane.site.clone())
            .collect::<Vec<_>>()
        {
            self.refresh(site);
        }
    }
    fn select_file(
        &mut self,
        side: Side,
        i: usize,
        event: &gpui_kit::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.pane(side) else { return };
        let Some(&ix) = p.visible.get(i) else { return };
        let entry = &p.entries[ix];
        let site = p.site.clone();
        if event.click_count() >= 2 && entry.folder() {
            if let Ok(path) = join(&p.directory, &entry.name) {
                self.navigate(site, path);
            }
        } else {
            let m = event.modifiers();
            self.pane_mut(&site)
                .unwrap()
                .select(i, m.platform || m.control, m.shift);
            if event.click_count() >= 2 {
                self.operation(side, Operation::Edit, window, cx);
            }
        }
        cx.notify();
    }
    pub fn file_table(&self, side: Side, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.pane(side) else {
            return self.welcome(cx);
        };
        let local = side == Side::Local;
        let k = side.key();
        let site = p.site.clone();
        let location = Location {
            site: site.clone(),
            path: p.directory.clone(),
        };
        let bookmarked = self.bookmarks.contains(&location);
        let can_send = !p.selected.is_empty()
            && !p.loading
            && self.tabs.get(self.active).is_some_and(|s| s.online());
        let count = p.visible.len();
        let selected = p.selected.len();
        let title = if local {
            "本地文件".to_string()
        } else {
            self.site_name(&site)
        };
        let up = parent(&p.directory);
        let up_site = site.clone();
        let refresh_site = site.clone();
        let disconnected = !local && !self.tabs[self.active].online();
        let top =
            row()
                .h(px(48.))
                .px_3()
                .gap_2()
                .flex_shrink_0()
                .child(icon(if local { I::Monitor } else { I::Server }).text_color(accent(cx)))
                .child(
                    grow()
                        .truncate()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    button(format!("{k}-new"), I::FolderPlus, "新建文件夹").on_click(cx.listener(
                        move |this, _, w, cx| this.operation(side, Operation::Mkdir, w, cx),
                    )),
                )
                .child(
                    button(
                        format!("{k}-sync"),
                        I::FolderSync,
                        if local {
                            "同步本地目录到远程"
                        } else {
                            "同步远程目录到本地"
                        },
                    )
                    .disabled(self.tabs.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_sync(side);
                        cx.notify();
                    })),
                )
                .child(
                    button(
                        format!("{k}-batch"),
                        if local { I::Network } else { I::ArrowLeftRight },
                        if local {
                            "批量分发到多个会话"
                        } else {
                            "复制到其他服务器"
                        },
                    )
                    .disabled(!can_send)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.targets(side);
                        cx.notify();
                    })),
                )
                .child(
                    Button::new(format!("{k}-send"))
                        .small()
                        .primary()
                        .icon(if local { I::Upload } else { I::Download })
                        .label({
                            let action = if local { "上传" } else { "下载" };
                            if selected > 1 {
                                format!("{action} {selected}")
                            } else {
                                action.to_owned()
                            }
                        })
                        .disabled(!can_send)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.transfer(side, None, false);
                            cx.notify();
                        })),
                );
        let nav = row()
            .px_3()
            .gap_1()
            .flex_shrink_0()
            .child(
                button(format!("{k}-up"), I::ArrowUp, "上一级")
                    .disabled(p.directory == "/")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(up_site.clone(), up.clone());
                        cx.notify();
                    })),
            )
            .child(grow().child(Input::new(&p.path).small()))
            .child(
                Button::new(format!("{k}-browse"))
                    .small()
                    .outline()
                    .icon(I::FolderOpen)
                    .label("选择目录")
                    .tooltip(if local {
                        "打开系统文件夹选择窗口"
                    } else {
                        "浏览远程服务器目录"
                    })
                    .disabled(disconnected || p.loading)
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.choose_directory(side, w, cx)),
                    ),
            )
            .child(
                button(
                    format!("{k}-star"),
                    I::Star,
                    if bookmarked {
                        "取消收藏"
                    } else {
                        "收藏当前目录"
                    },
                )
                .when(bookmarked, |b| b.primary())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if bookmarked {
                        this.bookmarks.retain(|b| b != &location);
                    } else {
                        this.bookmarks.push(location.clone());
                    }
                    this.persist();
                    cx.notify();
                })),
            )
            .child(
                button(format!("{k}-refresh"), I::RefreshCw, "刷新").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.refresh(refresh_site.clone());
                        cx.notify();
                    },
                )),
            );
        let search = row().px_3().py_2().flex_shrink_0().child(
            Input::new(&p.search)
                .small()
                .prefix(icon(I::Search))
                .cleanable(true),
        );
        let headers = row()
            .bg(card(cx))
            .border_y_1()
            .border_color(cx.theme().border)
            .px_4()
            .h(px(30.))
            .flex_shrink_0()
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(p.header_check(side, disconnected, cx))
            .child(grow().child("名称"))
            .child(div().w(px(80.)).child("大小"))
            .child(div().w(px(102.)).child("修改时间"))
            .when(!local, |r| r.child(div().w(px(48.)).child("权限")));
        let body =
            col()
                .min_h_0()
                .flex_1()
                .overflow_hidden()
                .when_else(
                    disconnected,
                    |body| {
                        let profile = self.tabs[self.active].profile.clone();
                        body.items_center()
                            .justify_center()
                            .gap_3()
                            .child(icon(I::Unplug))
                            .child("连接已断开")
                            .when_some(profile.bastion_alias.as_ref(), |body, alias| {
                                body.child(muted(
                                    format!("请在终端执行 ssh {alias}，重新选择目标资产。"),
                                    cx,
                                ))
                            })
                            .child(Button::new("reconnect").label("重新连接").on_click(
                                cx.listener(move |this, _, w, cx| {
                                    this.open_profile(profile.clone(), w, cx)
                                }),
                            ))
                    },
                    |body| {
                        body.when_else(
                            count == 0,
                            |el| {
                                el.items_center()
                                    .justify_center()
                                    .gap_2()
                                    .child(icon(I::FolderOpen))
                                    .child(muted(
                                        if p.loading {
                                            "正在读取目录…"
                                        } else if p.entries.is_empty() {
                                            "空目录"
                                        } else {
                                            "没有匹配的文件"
                                        },
                                        cx,
                                    ))
                            },
                            |el| {
                                el.child(
                                    uniform_list(
                                        format!("files-{k}-{}", p.directory),
                                        count,
                                        cx.processor(
                                            move |this, range: std::ops::Range<usize>, _, cx| {
                                                range
                                                    .map(|i| this.file_row(side, i, cx))
                                                    .collect::<Vec<_>>()
                                            },
                                        ),
                                    )
                                    .size_full(),
                                )
                            },
                        )
                    },
                )
                .on_drop(cx.listener(move |this, d: &DragFiles, _, cx| {
                    if d.side != side
                        && this
                            .pane(d.side)
                            .is_some_and(|p| p.site == d.site && p.directory == d.dir)
                    {
                        this.transfer(d.side, Some(d.names.iter().cloned().collect()), false);
                        cx.notify();
                    }
                }));
        let footer = row()
            .h(px(38.))
            .px_3()
            .gap_1()
            .flex_shrink_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(grow().child(muted(
                if p.loading {
                    "正在读取…".into()
                } else if selected > 0 {
                    format!("已选 {selected} / {count} 项")
                } else {
                    format!("{count} 项")
                },
                cx,
            )))
            .children(
                [
                    (Operation::Edit, I::FilePenLine, "编辑文本"),
                    (Operation::Rename, I::SquarePen, "重命名"),
                    (Operation::Mode, I::ShieldCheck, "修改权限"),
                    (Operation::Remove, I::Trash, "删除"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (op, ic, label))| {
                    button(format!("{k}-op-{i}"), ic, label)
                        .disabled(selected != 1 || disconnected)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.operation(side, op, w, cx)),
                        )
                }),
            );
        col()
            .size_full()
            .min_w_0()
            .bg(cx.theme().background)
            .child(top)
            .child(nav)
            .child(search)
            .child(headers)
            .child(body)
            .child(footer)
    }
    fn file_row(&self, side: Side, i: usize, cx: &mut Context<Self>) -> gpui_kit::Stateful<Div> {
        let p = self.pane(side).unwrap();
        let entry = &p.entries[p.visible[i]];
        let selected = p.selected.contains(&entry.name);
        let hover = cx.theme().muted;
        let marked = tint(cx);
        let drag = DragFiles {
            side,
            dir: p.directory.clone(),
            site: p.site.clone(),
            names: if selected {
                p.selected.clone()
            } else {
                Arc::new(BTreeSet::from([entry.name.clone()]))
            },
        };
        row()
            .id((side.key(), i))
            .size_full()
            .h(px(33.))
            .px_4()
            .when_else(
                selected,
                |r| r.bg(marked),
                |r| r.hover(move |s| s.bg(hover)),
            )
            .child(p.item_check(side, i, cx))
            .child(
                row()
                    .id((
                        if side == Side::Local {
                            "local-entry"
                        } else {
                            "remote-entry"
                        },
                        i,
                    ))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .cursor_pointer()
                    .child(
                        row()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .pr_2()
                            .child(file_icon(entry, cx))
                            .child(grow().truncate().child(entry.name.clone())),
                    )
                    .child(
                        muted(
                            if entry.folder() {
                                "—".to_string()
                            } else {
                                fmt_size(entry.stat.size)
                            },
                            cx,
                        )
                        .w(px(80.)),
                    )
                    .child(muted(modified(entry.stat.modified), cx).w(px(102.)))
                    .when(side == Side::Remote, |r| {
                        r.child(
                            muted(
                                entry
                                    .stat
                                    .mode
                                    .map_or_else(|| "—".into(), |m| format!("{m:03o}")),
                                cx,
                            )
                            .w(px(48.)),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, e, w, cx| this.select_file(side, i, e, w, cx)),
                    )
                    .on_drag(drag, |value, _, _, cx| cx.new(|_| value.clone())),
            )
    }
}
