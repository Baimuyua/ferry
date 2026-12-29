use super::*;
use gpui_kit::Div;

#[derive(Clone)]
pub enum Command {
    New,
    Import,
    Theme,
    Refresh,
    Pause,
    Resume,
    Upload,
    Download,
    Distribute,
    Relay,
    Sync(Side),
    Open(String),
}
impl Ferry {
    pub fn palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dialogs.is_empty() {
            return;
        }
        let input = field("", "搜索命令或服务器…", window, cx);
        cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && matches!(this.dialogs.last(), Some(Dialog::Commands(_)))
                && let Some((_, _, cmd)) = this.commands(&read(input, cx)).into_iter().next()
            {
                this.execute(cmd, window, cx);
            }
            cx.notify();
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.dialogs.push(Dialog::Commands(input));
        cx.notify();
    }
    fn commands(&self, q: &str) -> Vec<(I, String, Command)> {
        let mut items = vec![
            (I::Plus, "新建连接".into(), Command::New),
            (I::FolderInput, "导入 SSH Config".into(), Command::Import),
            (I::Moon, "切换深色 / 浅色主题".into(), Command::Theme),
            (I::RefreshCw, "刷新目录".into(), Command::Refresh),
            (I::Upload, "上传选中文件".into(), Command::Upload),
            (I::Download, "下载选中文件".into(), Command::Download),
            (I::Pause, "全部暂停".into(), Command::Pause),
            (I::Play, "全部继续 / 重试".into(), Command::Resume),
            (I::Network, "批量分发".into(), Command::Distribute),
            (I::ArrowRightLeft, "跨服务器复制".into(), Command::Relay),
            (
                I::FolderSync,
                "同步本地目录到远程".into(),
                Command::Sync(Side::Local),
            ),
            (
                I::FolderSync,
                "同步远程目录到本地".into(),
                Command::Sync(Side::Remote),
            ),
        ];
        items.extend(self.profiles.iter().map(|p| {
            (
                I::Server,
                format!("连接 {} · {}", p.name, p.label()),
                Command::Open(p.id.clone()),
            )
        }));
        let query = q.trim().to_lowercase();
        items.retain(|(_, text, _)| text.to_lowercase().contains(&query));
        items
    }
    fn execute(&mut self, cmd: Command, w: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(w, cx);
        match cmd {
            Command::New => self.form(None, w, cx),
            Command::Import => self.show_import(w, cx),
            Command::Theme => self.toggle_theme(w, cx),
            Command::Refresh => self.refresh_all(),
            Command::Pause => self.control(None, true),
            Command::Resume => self.control(None, false),
            Command::Upload => self.transfer(Side::Local, None, false),
            Command::Download => self.transfer(Side::Remote, None, false),
            Command::Distribute => self.targets(Side::Local),
            Command::Relay => self.targets(Side::Remote),
            Command::Sync(side) => self.confirm_sync(side),
            Command::Open(id) => {
                if let Some(profile) = self.profiles.iter().find(|p| p.id == id).cloned() {
                    self.open_profile(profile, w, cx);
                }
            }
        }
        cx.notify();
    }
    pub fn command_list(&self, input: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        let commands = self.commands(&read(input, cx));
        col()
            .gap_2()
            .child(Input::new(input).prefix(icon(I::Search)).cleanable(true))
            .when(commands.is_empty(), |c| {
                c.child(muted("没有匹配的命令", cx))
            })
            .child(
                col()
                    .id("command-list")
                    .max_h(px(336.))
                    .overflow_y_scroll()
                    .children(commands.into_iter().enumerate().map(|(i, (ic, s, cmd))| {
                        let hover = cx.theme().muted;
                        row()
                            .id(("cmd", i))
                            .px_3()
                            .h(px(36.))
                            .gap_2()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .when(i == 0, |r| r.bg(tint(cx)))
                            .child(icon(ic))
                            .child(s)
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.execute(cmd.clone(), w, cx)),
                            )
                    })),
            )
    }
}
