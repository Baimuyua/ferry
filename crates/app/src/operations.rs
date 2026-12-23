use super::*;

impl Ferry {
    pub fn operation(
        &mut self,
        side: Side,
        op: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = self.prepare_operation(side, op, window, cx) {
            self.error(format!("{e:#}"));
        }
        cx.notify();
    }
    fn prepare_operation(
        &mut self,
        side: Side,
        op: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let pane = self.pane(side).context("请先连接服务器")?;
        ensure!(!pane.loading, "目录加载中");
        let endpoint = self.endpoint(&pane.site).context("连接已断开")?;
        let mut path = pane.directory.clone();
        let mut original = None;
        let mut initial = String::new();
        if op != Operation::Mkdir {
            ensure!(pane.selected.len() == 1, "请选择一个项目");
            let name = pane.selected.first().unwrap();
            let item = pane
                .entries
                .iter()
                .find(|e| &e.name == name)
                .context("文件已消失")?;
            path = join(&pane.directory, name)?;
            original = Some(item.stat);
            match op {
                Operation::Edit => {
                    self.status = "读取文件…".into();
                    self.dispatch(
                        async move { Event::Edited(Document::read(endpoint, path).await) },
                    );
                    return Ok(());
                }
                Operation::Mode => initial = format!("{:03o}", item.stat.mode.unwrap_or(0o644)),
                Operation::Rename => initial = name.clone(),
                _ => {}
            }
        }
        let input = field(&initial, "输入名称", window, cx);
        if op != Operation::Remove {
            input.update(cx, |i, cx| i.focus(window, cx));
        }
        self.dialogs
            .push(Dialog::File(op, endpoint, path, original, input));
        Ok(())
    }
    pub fn apply_file(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let Some(Dialog::File(op, ep, path, stat, input)) = self.dialogs.last() else {
            return Ok(());
        };
        let value = read(input, cx);
        let (op, ep, path, stat) = (*op, ep.clone(), path.clone(), *stat);
        let dest = match op {
            Operation::Mkdir => join(&path, &value)?,
            Operation::Rename => join(&parent(&path), &value)?,
            Operation::Mode => {
                ferry_core::mode(&value)?;
                path.clone()
            }
            _ => path.clone(),
        };
        self.dialogs.pop();
        self.dispatch(async move {
            let result = async {
                if stat.is_some() {
                    ensure!(ep.stat(&path).await? == stat, "文件状态变化，请刷新后重试");
                }
                match op {
                    Operation::Mkdir => ep.mkdir(&dest).await?,
                    Operation::Rename => ep.rename(&path, &dest).await?,
                    Operation::Remove => {
                        ep.remove(&path, stat.is_some_and(|s| s.kind == Kind::Dir))
                            .await?
                    }
                    Operation::Mode => ep.chmod(&path, ferry_core::mode(&value)?).await?,
                    Operation::Edit => unreachable!(),
                }
                Ok(format!("{}成功 · {}", op.label(), leaf(&dest)))
            }
            .await;
            Event::Changed(ep.site(), result)
        });
        Ok(())
    }
    pub fn show_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.push(Dialog::Import(field(
            "~/.ssh/config",
            "SSH Config 路径",
            window,
            cx,
        )));
        cx.notify();
    }
    pub fn import(&mut self, path: String) {
        let path = ferry_core::expand_home(&path, &self.home);
        let home = self.home.clone();
        self.dispatch(async move {
            let result = async {
                let text = tokio::fs::read_to_string(&path).await?;
                let mut profiles = ferry_core::import_config(&text, &home)?;
                if std::path::Path::new(&path) == PathBuf::from(&home).join(".ssh/config") {
                    for profile in &mut profiles {
                        profile.auth = None;
                    }
                }
                Ok(profiles)
            }
            .await;
            Event::Import(result)
        });
    }
}
