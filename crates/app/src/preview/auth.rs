//! Exercise the same request channel, modal and keystrokes used by live SSH sessions.
use super::*;
use ferry_ssh::{AuthRequest, Challenge, Prompt};
use gpui_kit::{AsyncWindowContext, Keystroke, WeakEntity};
use tokio::sync::oneshot;

fn request() -> (Event, oneshot::Receiver<Vec<zeroize::Zeroizing<String>>>) {
    let (answer, rx) = oneshot::channel();
    (
        Event::Auth(AuthRequest {
            target: "deploy@gpu-train-01.example:22".into(),
            kind: Challenge::Interactive,
            message: "请完成双因素验证".into(),
            prompts: vec![
                Prompt {
                    prompt: "账户".into(),
                    echo: true,
                },
                Prompt {
                    prompt: "动态验证码".into(),
                    echo: false,
                },
            ],
            answer,
        }),
        rx,
    )
}

async fn key(cx: &mut AsyncWindowContext, k: &'static str) -> Result<()> {
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(65))
        .await;
    Ok(())
}

pub(super) async fn check(this: &WeakEntity<Ferry>, cx: &mut AsyncWindowContext) -> Result<()> {
    let (event, mut response) = request();
    let (mut other, mut dismissed) = request();
    if let Event::Auth(req) = &mut other {
        req.target = "another@second.example:22".into();
    }
    this.update_in(cx, |v, w, cx| {
        v.status = "正在连接 gpu-train-01…".into();
        v.handle(event, w, cx);
        v.handle(other, w, cx);
        if let Some(Dialog::Auth(form)) = v.dialogs.last() {
            assert!(form.request.target.starts_with("deploy@"));
            for (input, sample) in form.inputs.iter().zip(["deploy", "123456"]) {
                input.update(cx, |i, cx| i.set_value(sample, w, cx));
            }
        }
        cx.notify();
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(120))
        .await;
    if let Some(dir) = std::env::var_os("FERRY_PREVIEW_DIR") {
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.render_to_image()
                .expect("auth preview")
                .save(PathBuf::from(dir).join("Ferry-Auth.png"))
        })??;
    }
    key(cx, "enter").await?;
    ensure!(
        matches!(
            response.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ),
        "第一个输入框提前提交"
    );
    key(cx, "enter").await?;
    let data = response.try_recv().context("未收到交互式认证响应")?;
    ensure!(
        data.len() == 2 && data[0].as_str() == "deploy" && data[1].as_str() == "123456",
        "交互认证字段顺序不正确"
    );
    // Hidden preview windows advance frames explicitly.
    cx.update(|w, cx| w.draw(cx).clear(cx))?;
    ensure!(this.update(cx, |v,_| matches!(v.dialogs.last(),Some(Dialog::Auth(f)) if f.request.target.starts_with("another@")))?,
        "并发认证未按顺序切换主机");
    key(cx, "escape").await?;
    ensure!(
        matches!(
            dismissed.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ),
        "取消时没有关闭 SSH 请求"
    );
    Ok(())
}
