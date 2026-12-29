//! Native local chooser and a read-only directory browser for the active SFTP session.
use super::*;
use gpui_kit::{Div, PathPromptOptions, uniform_list};

pub struct DirectoryPicker {
    pub site: Site,
    server: String,
    path: String,
    names: Vec<String>,
    search: Entity<InputState>,
    visible: Vec<usize>,
    pending: Option<String>,
    error: Option<String>,
}

fn folders(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.folder())
        .map(|e| e.name.clone())
        .collect()
}

fn ancestors(path: &str) -> Vec<(String, String)> {
    let mut parts = vec![("/".into(), "/".into())];
    let mut here = String::new();
    for name in path.split('/').filter(|n| !n.is_empty()) {
        here.push('/');
        here.push_str(name);
        parts.push((name.into(), here.clone()));
    }
    parts
}

impl DirectoryPicker {
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }

    fn filter(&mut self, cx: &App) {
        let q = read(&self.search, cx).to_lowercase();
        self.visible = self
            .names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| (q.is_empty() || name.to_lowercase().contains(&q)).then_some(i))
            .collect();
    }

    fn crumbs(&self, cx: &mut Context<Ferry>) -> Div {
        let parts = ancestors(&self.path);
        let total = parts.len();
        let up = parent(&self.path);
        let mut line = row()
            .gap_1()
            .child(
                button("picker-home", I::House, "回到登录目录")
                    .disabled(self.loading())
                    .on_click(cx.listener(|this, _, _, cx| this.browse_folder(".".into(), cx))),
            )
            .child(
                button("picker-up", I::ArrowUp, "上一级")
                    .disabled(self.path == "/" || self.loading())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.browse_folder(up.clone(), cx)),
                    ),
            );
        let hover = cx.theme().muted;
        for (i, (name, path)) in parts.into_iter().enumerate() {
            if i > 0 && total > 4 && i < total - 3 {
                if i == 1 {
                    line = line.child(muted("…", cx));
                }
                continue;
            }
            if i > 0 {
                line = line.child(icon(I::ChevronRight).text_color(cx.theme().muted_foreground));
            }
            let current = i + 1 == total;
            line = line.child(
                div()
                    .id(("crumb", i))
                    .px_1()
                    .py_1()
                    .min_w_0()
                    .rounded_md()
                    .truncate()
                    .when(current, |el| {
                        el.text_color(accent(cx))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    })
                    .when(!current && !self.loading(), |el| {
                        el.cursor_pointer().hover(move |s| s.bg(hover)).on_click(
                            cx.listener(move |this, _, _, cx| this.browse_folder(path.clone(), cx)),
                        )
                    })
                    .child(name),
            );
        }
        line
    }

    pub fn body(&self, cx: &mut Context<Ferry>) -> Div {
        let count = self.visible.len();
        let hover = tint(cx);
        let listing = col()
            .h(px(240.))
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border);
        let listing = if self.loading() || count == 0 {
            let msg = if self.loading() {
                "正在读取远程目录…"
            } else if self.names.is_empty() {
                "此目录没有子文件夹"
            } else {
                "没有匹配的文件夹"
            };
            listing
                .items_center()
                .justify_center()
                .gap_2()
                .child(icon(I::FolderOpen).text_color(accent(cx)))
                .child(muted(msg, cx))
        } else {
            listing.child(
                uniform_list(
                    format!("pick-folders-{}-{}", self.path, read(&self.search, cx)),
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let Some(Dialog::Directory(picker)) = this.dialogs.last() else {
                            return vec![];
                        };
                        range
                            .filter_map(|i| {
                                let name = picker.names.get(*picker.visible.get(i)?)?;
                                let path = join(&picker.path, name).ok()?;
                                Some(
                                    row()
                                        .id(("pick-folder", i))
                                        .h(px(34.))
                                        .w_full()
                                        .px_3()
                                        .gap_2()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover))
                                        .child(icon(I::Folder).text_color(accent(cx)))
                                        .child(grow().truncate().child(name.clone()))
                                        .child(
                                            icon(I::ChevronRight)
                                                .text_color(cx.theme().muted_foreground),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.browse_folder(path.clone(), cx)
                                        })),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full(),
            )
        };
        col()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(icon(I::Server).text_color(accent(cx)))
                    .child(grow().truncate().child(self.server.clone())),
            )
            .child(self.crumbs(cx).bg(card(cx)).rounded_md().p_1())
            .child(
                Input::new(&self.search)
                    .small()
                    .prefix(icon(I::Search))
                    .cleanable(true),
            )
            .child(listing)
            .when_some(self.error.as_ref(), |el, err| {
                el.child(div().text_color(cx.theme().danger).child(err.clone()))
            })
            .child(
                row()
                    .gap_2()
                    .child(muted("当前目录", cx))
                    .child(grow().truncate().child(self.path.clone())),
            )
    }
}

impl Ferry {
    pub fn choose_directory(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dialogs.is_empty() {
            return;
        }
        if side == Side::Local {
            let choice = choose_local(cx);
            cx.spawn(async move |this, cx| {
                let result = choice.await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(Some(path)) => this.navigate(Site::Local, path),
                        Ok(None) => return,
                        Err(e) => this.error(format!("无法选择本地目录 · {e:#}")),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let Some(session) = self
            .tabs
            .get(self.active)
            .filter(|s| s.online() && !s.pane.loading)
        else {
            return;
        };
        let pane = &session.pane;
        let search = field("", "筛选当前目录的子文件夹", window, cx);
        cx.subscribe(&search, |this, input, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(Dialog::Directory(p)) = this.dialogs.last_mut()
                && p.search == input
            {
                p.filter(cx);
                cx.notify();
            }
        })
        .detach();
        let names = folders(&pane.entries);
        let picker = DirectoryPicker {
            site: pane.site.clone(),
            server: session.profile.label(),
            path: pane.directory.clone(),
            visible: (0..names.len()).collect(),
            names,
            search,
            pending: None,
            error: None,
        };
        self.dialogs.push(Dialog::Directory(Box::new(picker)));
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn browse_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(Dialog::Directory(p)) = self.dialogs.last_mut() else {
            return;
        };
        if p.loading() {
            return;
        }
        let site = p.site.clone();
        let token = ferry_core::new_id();
        p.pending = Some(token.clone());
        p.error = None;
        let ep = self.endpoint(&site);
        self.dispatch(async move {
            let result = async {
                let ep = ep.context("远程会话已断开")?;
                ep.read_directory(&path).await
            }
            .await;
            Event::Folders(token, result)
        });
        cx.notify();
    }

    // A dismissed or replaced picker cannot redirect another tab or an unrelated request.
    pub fn folders_loaded(
        &mut self,
        token: &str,
        result: Result<(String, Vec<Entry>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.dialogs.iter_mut().find_map(|d| match d {
            Dialog::Directory(p) if p.pending.as_deref() == Some(token) => Some(p),
            _ => None,
        }) else {
            return;
        };
        p.pending = None;
        match result {
            Ok((path, entries)) => {
                p.path = path;
                p.names = folders(&entries);
                p.search.update(cx, |s, cx| s.set_value("", window, cx));
                p.filter(cx);
            }
            Err(e) => {
                p.error = Some(format!(
                    "无法读取子目录 · {}",
                    ferry_ssh::describe_error(&e)
                ))
            }
        }
    }

    pub fn accept_directory(&mut self, picker: DirectoryPicker) -> Result<()> {
        ensure!(!picker.loading(), "正在读取远程目录");
        ensure!(self.endpoint(&picker.site).is_some(), "远程会话已断开");
        self.navigate(picker.site, picker.path);
        Ok(())
    }
}

fn choose_local(cx: &App) -> impl Future<Output = Result<Option<String>>> + use<> {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("选择目录".into()),
    });
    async move { local_path(paths.await.context("系统未返回目录选择结果")?) }
}

fn local_path(result: Result<Option<Vec<PathBuf>>>) -> Result<Option<String>> {
    result?
        .and_then(|paths| paths.into_iter().next())
        .map(|path| {
            path.into_os_string()
                .into_string()
                .map_err(|_| anyhow::anyhow!("目录路径不是 UTF-8"))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_and_nested_paths() {
        assert_eq!(ancestors("/"), vec![("/".to_owned(), "/".to_owned())]);
        let crumbs = ancestors("/home/dev/部署 包/");
        assert_eq!(crumbs[2].1, "/home/dev");
        assert_eq!(crumbs[3].0, "部署 包");
        assert_eq!(crumbs[3].1, "/home/dev/部署 包");
    }
    #[test]
    fn native_selection_and_cancel() {
        assert!(local_path(Ok(None)).unwrap().is_none());
        assert!(local_path(Ok(Some(vec![]))).unwrap().is_none());
        assert_eq!(
            local_path(Ok(Some(vec![PathBuf::from("/tmp/新 目录")])))
                .unwrap()
                .as_deref(),
            Some("/tmp/新 目录")
        );
    }
}

#[cfg(all(test, feature = "preview"))]
mod platform_test {
    use super::*;
    use gpui_kit as gpui;

    #[gpui::test]
    async fn system_dialog_only_allows_one_folder(cx: &mut gpui::TestAppContext) {
        let choice = cx.update(|app| choose_local(app));
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|options| {
            assert!(options.directories && !options.files && !options.multiple);
            Some(vec![PathBuf::from("/tmp/测试 目录")])
        });
        assert_eq!(choice.await.unwrap().as_deref(), Some("/tmp/测试 目录"));
        let cancel = cx.update(|app| choose_local(app));
        cx.simulate_path_prompt_response(|_| None);
        assert!(cancel.await.unwrap().is_none());
    }
}
