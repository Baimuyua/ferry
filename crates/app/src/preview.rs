//! Native render regression fixtures. Requires both --features preview and FERRY_PREVIEW_DIR.
mod auth;
mod bastion;
mod files;
mod smoke;
use super::*;
use ferry_core::Stamp;
fn sample(name: &str, n: usize) -> Entry {
    let dir = name.ends_with('/');
    Entry {
        name: name.trim_end_matches('/').to_owned(),
        stat: Stamp {
            kind: if dir { Kind::Dir } else { Kind::File },
            mode: Some(if dir || name.ends_with("sh") {
                0o755
            } else {
                0o644
            }),
            modified: Some((1_797_987_600u64 - n as u64 * 3647) * 1_000_000_000),
            size: [
                0,
                0,
                0,
                0,
                813_755_712,
                1440,
                18582,
                314572800,
                6511,
                3986,
                4096,
                18900,
                49821,
            ][n],
        },
    }
}
impl Ferry {
    pub fn preview(&mut self, path: PathBuf, win: &mut Window, cx: &mut Context<Self>) {
        self.home = "/Users/demo".into();
        self.local = Pane::new(
            Site::Local,
            "/Users/demo/Workspace/inference".into(),
            win,
            cx,
        );
        self.local.entries = [
            "artifacts/",
            "configs/",
            "models/",
            "scripts/",
            "engine-v2.4.tar.gz",
            "deploy.sh",
            "manifest.json",
            "model.safetensors",
            "README.md",
            "requirements.txt",
            "runtime.yaml",
            "train.py",
        ]
        .into_iter()
        .enumerate()
        .map(|(n, f)| sample(f, n))
        .collect();
        self.local.selected = Arc::new(BTreeSet::from([
            "models".into(),
            "engine-v2.4.tar.gz".into(),
            "manifest.json".into(),
        ]));
        self.local.filter(cx);
        for (n, name) in [
            "gpu-node-01",
            "gpu-node-02",
            "gpu-node-03",
            "staging-api",
            "build-runner",
        ]
        .into_iter()
        .enumerate()
        {
            let profile = Profile {
                name: name.into(),
                group: if n < 3 { "GPU 集群" } else { "开发环境" }.into(),
                user: "deploy".into(),
                host: format!("10.0.8.{}", n + 21),
                ..Default::default()
            };
            self.profiles.push(profile.clone());
            if n > 1 {
                continue;
            }
            let mut pane = Pane::new(
                Site::Server(profile.id.clone()),
                "/opt/inference".into(),
                win,
                cx,
            );
            pane.entries = [
                "bin/",
                "checkpoints/",
                "logs/",
                "releases/",
                "weights.bin",
                "config.yaml",
                "docker-compose.yml",
                "model-v2.tar.gz",
                "server.py",
                "start.sh",
                "worker.log",
            ]
            .into_iter()
            .enumerate()
            .map(|(n, f)| sample(f, n))
            .collect();
            pane.filter(cx);
            self.tabs.push(Session {
                profile,
                pane,
                ms: 12 + n as u64,
                remote: None,
            });
        }
        for name in ["Workspace", "Releases", "Datasets"] {
            self.bookmarks.push(Location {
                site: Site::Local,
                path: format!("{}/{name}", self.home),
            });
        }
        for (n, (name, total, bytes, speed, state)) in [
            ("runtime.yaml", 4096, 4096, 0, State::Done),
            (
                "model.safetensors",
                314572800,
                95210700,
                13592000,
                State::Running,
            ),
            (
                "engine-v2.4.tar.gz",
                813755712,
                542503808,
                24431820,
                State::Running,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut stamp = sample(name, n).stat;
            stamp.size = total;
            let from = Location {
                site: Site::Local,
                path: format!("{}/{name}", self.local.directory),
            };
            let to = Location {
                site: self.tabs[n % 2].pane.site.clone(),
                path: format!("/opt/inference/{name}"),
            };
            let mut j = Job::new(from, to, "/opt/inference".into(), stamp, None);
            j.bytes = bytes;
            j.speed = speed;
            j.state = state;
            self.queue.jobs.push(j);
        }
        self.status = "正在传输 2 个文件".into();
        cx.spawn_in(win, async move |this, cx| {
            for (i, file) in [
                "Ferry-UI.png",
                "Ferry-Dark.png",
                "Ferry-Connect.png",
                "Ferry-Start.png",
            ]
            .iter()
            .enumerate()
            {
                if i == 3 && std::env::var_os("FERRY_UI_CHECK").is_some() {
                    this.update_in(cx, |v, w, cx| v.dismiss(w, cx))
                        .expect("close form");
                    cx.background_executor()
                        .timer(Duration::from_millis(90))
                        .await;
                    match smoke::check(&this, cx).await {
                        Ok(()) => println!("FERRY_UI_CHECK passed"),
                        Err(e) => eprintln!("FERRY_UI_CHECK failed: {e:#}"),
                    }
                }
                if let Err(e) = this.update_in(cx, |v, w, cx| {
                    v.dark = i == 1;
                    Self::apply_theme(v.dark, w, cx);
                    if i == 2 {
                        v.form(
                            Some(Profile {
                                user: "deploy".into(),
                                ..Profile::default()
                            }),
                            w,
                            cx,
                        );
                        if let Some(Dialog::Connect(f)) = v.dialogs.last_mut() {
                            f.existing = false;
                        }
                    }
                    if i == 3 {
                        v.dialogs.clear();
                        v.tabs.clear();
                        v.profiles.clear();
                        v.queue.jobs.clear();
                        v.bookmarks.clear();
                        v.status = "就绪".into();
                    }
                    cx.notify();
                }) {
                    eprintln!("{e}");
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
                let _ = cx.update(|w, cx| {
                    w.draw(cx).clear(cx);
                    let image = w.render_to_image().expect("render");
                    image.save(path.join(file)).expect("save preview");
                });
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
