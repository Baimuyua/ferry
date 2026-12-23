mod authentication;
mod browser;
mod connections;
mod dialogs;
mod directory;
mod events;
mod operations;
mod palette;
#[cfg(feature = "preview")]
mod preview;
mod shell;
mod transfers;
mod widgets;

use anyhow::{Context as _, Result, ensure};
use browser::{Pane, Side};
use connections::{ConnectionForm, Session};
use dialogs::{Dialog, Operation};
use events::Event;
use ferry_core::{Entry, Job, Kind, Location, Profile, Queue, Site, State, join, leaf, parent};
use ferry_ssh::{Remote, Transport, TrustRequest};
use ferry_store::{Settings, Store, credentials};
use ferry_transfer::{Document, Endpoint, Plan, Progress, Selection};
use gpui_kit::TaskExt;
use gpui_kit::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Render, StatefulInteractiveElement, Styled, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
    assets::IconName as I,
    component::{
        ActiveTheme, Disableable, Icon, Sizable, Theme, ThemeMode,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
    },
    div,
    prelude::FluentBuilder,
    px, rgb, size,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    runtime::Handle,
    sync::mpsc::{self, UnboundedSender},
};
use widgets::*;

gpui_kit::actions!(
    ferry,
    [Quit, SearchCommands, NewConnection, Reload, EscapeDialog]
);

struct Ferry {
    runtime: Handle,
    sender: UnboundedSender<Event>,
    store: Store,
    profiles: Vec<Profile>,
    bookmarks: Vec<Location>,
    pins: BTreeMap<String, String>,
    tabs: Vec<Session>,
    active: usize,
    local: Pane,
    queue: Queue,
    pausing: HashMap<String, Arc<AtomicBool>>,
    connecting: HashSet<String>,
    folded: HashSet<String>,
    dialogs: Vec<Dialog>,
    pending_auth: std::collections::VecDeque<Event>,
    status: String,
    dark: bool,
    focus: FocusHandle,
    job_filter: usize,
    home: String,
    planning: bool,
}

impl Ferry {
    fn new(
        store: Store,
        settings: Settings,
        home: String,
        runtime: Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (sender, mut rx) = mpsc::unbounded_channel();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.handle(event, window, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let dark = settings.dark.unwrap_or_else(|| cx.theme().is_dark());
        Self::apply_theme(dark, window, cx);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let local = Pane::new(Site::Local, home.clone(), window, cx);
        let mut this = Self {
            runtime,
            sender,
            store,
            profiles: settings.profiles,
            bookmarks: settings.bookmarks,
            pins: settings.pins,
            tabs: vec![],
            active: 0,
            local,
            queue: Queue::recover(settings.jobs),
            pausing: HashMap::new(),
            connecting: HashSet::new(),
            folded: HashSet::new(),
            dialogs: vec![],
            pending_auth: Default::default(),
            status: "就绪".into(),
            dark,
            focus,
            job_filter: 0,
            home,
            planning: false,
        };
        #[cfg(feature = "preview")]
        if let Some(path) = std::env::var_os("FERRY_PREVIEW_DIR") {
            this.preview(PathBuf::from(path), window, cx);
            return this;
        }
        this.navigate(Site::Local, this.home.clone());
        this
    }
    fn apply_theme(dark: bool, window: &mut Window, cx: &mut App) {
        Theme::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );
        Theme::update(cx, |theme| {
            let c = &mut theme.colors;
            c.primary = rgb(if dark { 0x3677e3 } else { 0x2867d4 }).into();
            c.primary_foreground = rgb(0xffffff).into();
            c.primary_hover = rgb(if dark { 0x4485f2 } else { 0x215bbd }).into();
            c.primary_active = rgb(0x1d4fa6).into();
            c.muted_foreground = rgb(if dark { 0xa1aec3 } else { 0x59697d }).into();
            c.background = rgb(if dark { 0x141921 } else { 0xffffff }).into();
            c.foreground = rgb(if dark { 0xe7edf7 } else { 0x182439 }).into();
            c.border = rgb(if dark { 0x2e3644 } else { 0xe0e6ef }).into();
            c.muted = rgb(if dark { 0x252d39 } else { 0xf0f4f9 }).into();
        });
    }
    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dark = !self.dark;
        Self::apply_theme(self.dark, window, cx);
        self.persist();
        cx.notify();
    }
    fn persist(&mut self) {
        if let Err(e) =
            self.store
                .save(&self.profiles, &self.bookmarks, &self.queue.jobs, self.dark)
        {
            self.error(format!("保存失败 · {e:#}"));
        }
    }
    fn error(&mut self, message: impl Into<String>) {
        let error = message.into();
        tracing::warn!("Ferry 操作未完成");
        self.status = error.clone();
        self.dialogs.push(Dialog::Error(error));
    }
    fn site_name(&self, site: &Site) -> String {
        match site {
            Site::Local => "本地".into(),
            Site::Server(id) => self
                .profiles
                .iter()
                .find(|p| &p.id == id)
                .map_or_else(|| "未连接".into(), |p| p.name.clone()),
        }
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();
    let home = std::env::var("HOME").context("未找到用户目录")?;
    let preview = cfg!(feature = "preview") && std::env::var_os("FERRY_PREVIEW_DIR").is_some();
    let path = if preview {
        PathBuf::from(":memory:")
    } else {
        let dir = PathBuf::from(&home).join("Library/Application Support/Ferry");
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        dir.join("ferry.db")
    };
    let store = Store::open(&path)?;
    let settings = store.load()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()?;
    let handle = runtime.handle().clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_action(|_: &Quit, cx| cx.quit());
            cx.bind_keys([
                KeyBinding::new("cmd-q", Quit, None),
                KeyBinding::new("cmd-k", SearchCommands, None),
                KeyBinding::new("cmd-n", NewConnection, None),
                KeyBinding::new("cmd-r", Reload, None),
                KeyBinding::new("escape", EscapeDialog, None),
            ]);
            let bounds = Bounds::centered(None, size(px(1320.), px(824.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(1030.), px(660.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Ferry".into()),
                    ..Default::default()
                }),
                show: !preview,
                focus: !preview,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Ferry::new(store, settings, home, handle, window, cx))
            })
            .detach_and_log_err(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            if !preview {
                cx.activate(true);
            }
        });
    runtime.shutdown_timeout(Duration::from_secs(2));
    Ok(())
}
