use super::*;

pub enum Event {
    Trust(TrustRequest),
    Auth(ferry_ssh::AuthRequest),
    Connected(Profile, Result<(Arc<Remote>, u64, Option<String>)>),
    Folders(String, Result<(String, Vec<Entry>)>),
    Listing(Site, String, Result<(String, Vec<Entry>)>),
    Heartbeat(std::sync::Weak<Remote>, Result<u64>),
    Planned(Plan),
    Progress(String, Progress),
    Finished(String, Result<bool>),
    Edited(Result<Document>),
    Saved(Result<()>),
    Changed(Site, Result<String>),
    Import(Result<Vec<Profile>>),
}
impl Ferry {
    pub fn dispatch(&self, task: impl Future<Output = Event> + Send + 'static) {
        let sender = self.sender.clone();
        self.runtime.spawn(async move {
            let event = task.await;
            let _ = sender.send(event);
        });
    }
    pub fn handle(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        // Never let another host take focus while the user is entering credentials.
        if matches!(event, Event::Auth(_) | Event::Trust(_)) && !self.dialogs.is_empty() {
            self.pending_auth.push_back(event);
            return;
        }
        match event {
            Event::Auth(req) => self.challenge(req, window, cx),
            Event::Trust(req) => {
                if !req.answer.is_closed() {
                    self.dialogs.push(Dialog::Trust(req));
                }
            }
            Event::Connected(profile, result) => self.connected(profile, result, window, cx),
            Event::Folders(token, result) => self.folders_loaded(&token, result, window, cx),
            Event::Listing(site, token, result) => {
                let Some(pane) = self.pane_mut(&site) else {
                    return;
                };
                if token != pane.request {
                    return;
                }
                pane.loading = false;
                match result {
                    Ok((path, entries)) => {
                        let changed = pane.directory != path;
                        pane.directory = path.clone();
                        pane.entries = entries;
                        pane.path
                            .update(cx, |input, cx| input.set_value(path, window, cx));
                        if changed {
                            pane.check_all(false);
                            pane.search
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        pane.filter(cx);
                    }
                    Err(e) => {
                        let old = pane.directory.clone();
                        pane.path
                            .update(cx, |input, cx| input.set_value(old, window, cx));
                        self.error(format!("无法打开目录 · {}", ferry_ssh::describe_error(&e)));
                    }
                }
            }
            Event::Heartbeat(link, result) => {
                // A late heartbeat from a previous asset must not disconnect its replacement.
                let Some(link) = link.upgrade() else { return };
                let Some(s) = self
                    .tabs
                    .iter_mut()
                    .find(|s| s.remote.as_ref().is_some_and(|r| Arc::ptr_eq(r, &link)))
                else {
                    return;
                };
                match result {
                    Ok(ms) => s.ms = ms,
                    Err(why) => {
                        s.remote = None;
                        self.status = format!("{} 连接已断开 · {why}", s.profile.name);
                    }
                }
            }
            Event::Planned(plan) => {
                self.planning = false;
                if plan.jobs.is_empty() && plan.errors.is_empty() {
                    self.status = format!("没有需要传输的文件 · 跳过 {} 项", plan.skipped);
                } else {
                    self.status = "已生成传输计划".into();
                    self.dialogs.push(Dialog::Plan(plan));
                }
            }
            Event::Progress(id, p) => {
                if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                    j.bytes = p.bytes;
                    j.speed = p.speed;
                }
            }
            Event::Finished(id, result) => self.finished(&id, result),
            Event::Edited(result) => match result {
                Ok(doc) => {
                    let text = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .rows(16)
                            .default_value(doc.text.clone())
                    });
                    self.dialogs.push(Dialog::Editor(doc, text, false));
                }
                Err(e) => self.error(format!("读取文本失败 · {}", ferry_ssh::describe_error(&e))),
            },
            Event::Saved(result) => {
                let i = self
                    .dialogs
                    .iter()
                    .position(|d| matches!(d, Dialog::Editor(_, _, true)));
                match result {
                    Ok(()) => {
                        if let Some(i) = i {
                            self.dialogs.remove(i);
                        }
                        self.status = "文件已保存".into();
                        self.refresh_all();
                    }
                    Err(e) => {
                        if let Some(Dialog::Editor(_, _, busy)) =
                            i.and_then(|i| self.dialogs.get_mut(i))
                        {
                            *busy = false;
                        }
                        self.error(format!("保存失败 · {}", ferry_ssh::describe_error(&e)));
                    }
                }
            }
            Event::Changed(site, result) => {
                match result {
                    Ok(info) => self.status = info,
                    Err(e) => self.error(ferry_ssh::describe_error(&e)),
                }
                self.refresh(site);
            }
            Event::Import(result) => match result {
                Ok(profiles) => {
                    let mut n = 0;
                    for profile in profiles {
                        if !self.profiles.iter().any(|p| p.name == profile.name) {
                            self.profiles.push(profile);
                            n += 1;
                        }
                    }
                    self.persist();
                    self.status = format!("已导入 {n} 个连接 · 跳过同名项");
                }
                Err(e) => self.error(format!("导入失败 · {e:#}")),
            },
        }
    }
}
