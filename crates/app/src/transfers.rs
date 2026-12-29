use super::*;
use gpui_kit::{Div, relative, uniform_list};

impl Ferry {
    pub fn confirm_sync(&mut self, side: Side) {
        if self.tabs.get(self.active).is_none() {
            self.error("请先连接服务器");
            return;
        }
        self.dialogs.push(Dialog::Sync(side));
    }
    pub fn targets(&mut self, side: Side) {
        let Some(p) = self.pane(side) else { return };
        if p.selected.is_empty() {
            self.error("请先选择要传输的文件或目录");
            return;
        }
        let ids = self
            .tabs
            .iter()
            .filter(|t| t.remote.is_some() && t.pane.site != p.site)
            .map(|t| t.profile.id.clone())
            .collect::<BTreeSet<_>>();
        if ids.is_empty() {
            self.error("请先打开其他服务器会话");
            return;
        }
        self.dialogs.push(Dialog::Targets(side, ids));
    }
    pub fn transfer(&mut self, side: Side, names: Option<Vec<String>>, sync: bool) {
        let Some(target) = self.pane(side.opposite()).map(|p| p.site.clone()) else {
            self.error("请先连接服务器");
            return;
        };
        self.plan(side, names, vec![target], sync);
    }
    pub fn plan(&mut self, side: Side, names: Option<Vec<String>>, to: Vec<Site>, sync: bool) {
        let result = self.prepare_plan(side, names, to, sync);
        if let Err(e) = result {
            self.error(format!("{e:#}"));
        }
    }
    fn prepare_plan(
        &mut self,
        side: Side,
        names: Option<Vec<String>>,
        to: Vec<Site>,
        sync: bool,
    ) -> Result<()> {
        ensure!(!self.planning, "正在比较文件，请稍候");
        let p = self.pane(side).context("请选择源会话")?;
        ensure!(!p.loading, "源目录加载中");
        let names = names.unwrap_or_else(|| p.selected.iter().cloned().collect());
        ensure!(sync || !names.is_empty(), "请选择文件或目录");
        let source = Selection {
            endpoint: self.endpoint(&p.site).context("源连接已断开")?,
            directory: p.directory.clone(),
            names,
        };
        let mut targets = vec![];
        for site in to {
            let p = match &site {
                Site::Local => &self.local,
                _ => {
                    &self
                        .tabs
                        .iter()
                        .find(|t| t.pane.site == site)
                        .context("目标会话已关闭")?
                        .pane
                }
            };
            ensure!(!p.loading, "目标目录加载中");
            targets.push((
                self.site_name(&site),
                self.endpoint(&site).context("目标连接已断开")?,
                p.directory.clone(),
            ));
        }
        ensure!(!targets.is_empty(), "至少选择一台服务器");
        self.planning = true;
        self.status = "正在检查目标文件…".into();
        self.dispatch(async move { Event::Planned(Plan::build(source, targets, sync).await) });
        Ok(())
    }
    pub fn enqueue(&mut self, plan: Plan) {
        let n = plan.jobs.len();
        if let Err(e) = self.queue.add(plan.jobs) {
            self.error(format!("{e:#}"));
            return;
        }
        self.status = format!("已加入 {n} 个任务");
        self.job_filter = 0;
        self.persist();
        self.pump();
    }
    pub fn pump(&mut self) {
        let online = self
            .tabs
            .iter()
            .filter(|s| s.remote.is_some())
            .map(|s| s.pane.site.clone())
            .collect::<HashSet<_>>();
        for j in self
            .queue
            .start_ready(|s| *s == Site::Local || online.contains(s))
        {
            let src = self.endpoint(&j.from.site).unwrap();
            let dst = self.endpoint(&j.to.site).unwrap();
            let pause = Arc::new(AtomicBool::new(false));
            self.pausing.insert(j.id.clone(), pause.clone());
            let tx = self.sender.clone();
            self.dispatch(async move {
                let result = ferry_transfer::run(&j, &src, &dst, &pause, |progress| {
                    let _ = tx.send(Event::Progress(j.id.clone(), progress));
                })
                .await;
                Event::Finished(j.id, result)
            });
        }
    }
    pub fn finished(&mut self, id: &str, result: Result<bool>) {
        self.pausing.remove(id);
        if let Some(job) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
            let site = job.to.site.clone();
            job.finish(result.map_err(|e| ferry_ssh::describe_error(&e)));
            self.status = match &job.state {
                State::Failed(reason) => format!("传输失败 · {reason}"),
                state => format!("{} · {}", state.label(), leaf(&job.to.path)),
            };
            if job.state == State::Done
                && !self
                    .queue
                    .jobs
                    .iter()
                    .any(|j| j.to.site == site && (j.state == State::Queued || j.state.busy()))
            {
                self.refresh(site);
            }
        }
        self.persist();
        self.pump();
    }
    pub fn control(&mut self, id: Option<&str>, pause: bool) {
        for job in self
            .queue
            .jobs
            .iter_mut()
            .filter(|j| id.is_none_or(|id| j.id == id))
        {
            if pause {
                job.pause();
                if let Some(p) = self.pausing.get(&job.id) {
                    p.store(true, Ordering::Relaxed);
                }
            } else {
                job.retry();
            }
        }
        self.persist();
        self.pump();
        if self.queue.jobs.iter().any(|j| {
            j.state == State::Queued
                && (self.endpoint(&j.from.site).is_none() || self.endpoint(&j.to.site).is_none())
        }) {
            self.status = "等待重新连接相关服务器".into();
        }
    }
    pub fn discard(&mut self, id: &str) {
        let Some(index) = self
            .queue
            .jobs
            .iter()
            .position(|j| j.id == id && !j.state.busy())
        else {
            return;
        };
        let job = self.queue.jobs.remove(index);
        if job.state != State::Done && job.source.kind == Kind::File {
            if let (Some(dst), Ok(path)) = (self.endpoint(&job.to.site), job.partial()) {
                self.dispatch(async move {
                    let result = async {
                        if dst.stat(&path).await?.is_some_and(|s| s.kind == Kind::File) {
                            dst.remove(&path, false).await?;
                        }
                        Ok("已移除任务".into())
                    }
                    .await;
                    Event::Changed(dst.site(), result)
                });
            } else {
                self.status = "已移除任务，目标离线，可能残留 .part 临时文件".into();
            }
        }
        self.persist();
        self.pump();
    }
    pub fn queue_view(&self, cx: &mut Context<Self>) -> Div {
        let active = self
            .queue
            .jobs
            .iter()
            .filter(|j| j.state.busy() || j.state == State::Queued)
            .count();
        let unfinished = self
            .queue
            .jobs
            .iter()
            .filter(|j| j.state != State::Done)
            .count();
        let failed = self
            .queue
            .jobs
            .iter()
            .filter(|j| matches!(j.state, State::Failed(_)))
            .count();
        let indexes: Vec<_> = self
            .queue
            .jobs
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, j)| match self.job_filter {
                1 => j.state != State::Done,
                2 => matches!(j.state, State::Failed(_)),
                _ => true,
            })
            .map(|(i, _)| i)
            .collect();
        let n = indexes.len();
        let header = row()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .h(px(42.))
            .flex_shrink_0()
            .px_3()
            .child(icon(I::ArrowDownToLine).text_color(accent(cx)))
            .child(
                div()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child("传输队列"),
            )
            .children(
                [
                    format!("全部 {}", self.queue.jobs.len()),
                    format!("未完成 {unfinished}"),
                    format!("失败 {failed}"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, label)| {
                    Button::new(("filter", i))
                        .small()
                        .when(i != self.job_filter, |b| b.ghost())
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.job_filter = i;
                            cx.notify();
                        }))
                }),
            )
            .child(grow())
            .child(
                button("pause-all", I::Pause, "全部暂停")
                    .disabled(active == 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.control(None, true);
                        cx.notify();
                    })),
            )
            .child(
                button("resume-all", I::Play, "继续暂停项并重试失败项").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.control(None, false);
                        cx.notify();
                    },
                )),
            )
            .child(
                Button::new("clear")
                    .small()
                    .ghost()
                    .label("清除已完成")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.queue.jobs.retain(|j| j.state != State::Done);
                        this.persist();
                        cx.notify();
                    })),
            );
        col()
            .size_full()
            .bg(cx.theme().background)
            .child(header)
            .when_else(
                n == 0,
                |el| {
                    el.child(
                        col()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(icon(I::ArrowRightLeft).text_color(cx.theme().muted_foreground))
                            .child(muted(
                                if self.queue.jobs.is_empty() {
                                    "暂无传输任务，拖动文件到另一栏即可开始"
                                } else {
                                    "当前筛选下没有任务"
                                },
                                cx,
                            )),
                    )
                },
                |el| {
                    el.child(
                        uniform_list(
                            "jobs",
                            n,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|ix| {
                                        this.queue
                                            .jobs
                                            .get(indexes[ix])
                                            .map(|j| this.job_row(j, cx))
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .flex_1()
                        .min_h_0()
                        .w_full(),
                    )
                },
            )
    }
    fn job_row(&self, job: &Job, cx: &mut Context<Self>) -> Div {
        let id = job.id.clone();
        let other = id.clone();
        let info = id.clone();
        let pause = job.state == State::Running || job.state == State::Queued;
        let fraction = if job.state == State::Done {
            1.0
        } else {
            (job.bytes as f32 / (job.total().max(1) as f32)).min(1.)
        };
        let color = match job.state {
            State::Done => cx.theme().success,
            State::Failed(_) => cx.theme().danger,
            State::Paused => cx.theme().muted_foreground,
            _ => accent(cx),
        };
        let (label, tip) = match &job.state {
            State::Failed(e) => (format!("失败原因\n{e}"), "查看失败原因"),
            state => (state.label().into(), "详情"),
        };
        let message = format!(
            "{} · {}\n{}\n\n{} · {}\n{}\n\n{}",
            self.site_name(&job.from.site),
            "源",
            job.from.path,
            self.site_name(&job.to.site),
            "目标",
            job.to.path,
            label
        );
        let src = self.site_name(&job.from.site);
        let dst = self.site_name(&job.to.site);
        row()
            .w_full()
            .px_4()
            .gap_3()
            .h(px(48.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                icon(if job.from.site == Site::Local {
                    I::ArrowUpFromLine
                } else if job.to.site == Site::Local {
                    I::ArrowDownToLine
                } else {
                    I::ArrowLeftRight
                })
                .text_color(accent(cx)),
            )
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(leaf(&job.to.path).to_owned()))
                    .child(
                        muted(format!("{src} → {dst}   ·   {}", parent(&job.to.path)), cx)
                            .truncate(),
                    ),
            )
            .child(
                muted(
                    format!("{} / {}", fmt_size(job.bytes), fmt_size(job.total())),
                    cx,
                )
                .w(px(154.)),
            )
            .child(
                div()
                    .w(px(144.))
                    .h(px(5.))
                    .rounded_full()
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(color)
                            .w(relative(fraction)),
                    ),
            )
            .child(muted(format!("{:.0}%", fraction * 100.), cx).w(px(35.)))
            .child(
                muted(
                    if job.speed > 0 {
                        format!("{}/s", fmt_size(job.speed))
                    } else {
                        "—".into()
                    },
                    cx,
                )
                .w(px(84.)),
            )
            .child(div().text_color(color).w(px(56.)).child(job.state.label()))
            .child(
                row()
                    .w(px(92.))
                    .gap_1()
                    .justify_end()
                    .child(
                        button(format!("info-{info}"), I::Info, tip).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.dialogs.push(Dialog::Info(message.clone()));
                                cx.notify();
                            },
                        )),
                    )
                    .when(job.state != State::Done, |r| {
                        r.child(
                            button(
                                format!("action-{id}"),
                                if pause { I::Pause } else { I::Play },
                                if pause { "暂停" } else { "继续 / 重试" },
                            )
                            .disabled(job.state == State::Pausing)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.control(Some(&id), pause);
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .child(
                        button(format!("drop-{other}"), I::X, "移除")
                            .disabled(job.state.busy())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dialogs.push(Dialog::Discard(other.clone()));
                                cx.notify();
                            })),
                    ),
            )
    }
}
