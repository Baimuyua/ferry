use super::*;
use gpui_kit::{Keystroke, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point};

pub(super) fn click(w: &mut Window, cx: &mut App, x: f32, y: f32) {
    let p = point(px(x), px(y));
    w.simulate_mouse_move(p, cx);
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position: p,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position: p,
            button: MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
}
pub(super) async fn check(
    this: &gpui_kit::WeakEntity<Ferry>,
    cx: &mut gpui_kit::AsyncWindowContext,
) -> Result<()> {
    super::files::check(this, cx).await?;
    // Fixture coordinates are in GPUI logical pixels, isolated from system input.
    for (i, (x, y)) in [
        (420., 20.),
        (275., 20.),
        (290., 367.),
        (1294., 22.),
        (1294., 22.),
        (1170., 21.),
    ]
    .into_iter()
    .enumerate()
    {
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            click(w, cx, x, y);
        })?;
        cx.background_executor()
            .timer(Duration::from_millis(70))
            .await;
        let ok = this.update(cx, |v, _| match i {
            0 => v.active == 1,
            1 => v.active == 0,
            2 => v.local.selected.contains("deploy.sh"),
            3 => v.dark,
            4 => !v.dark,
            _ => matches!(v.dialogs.last(), Some(Dialog::Commands(_))),
        })?;
        ensure!(ok, "第 {} 个原生点击未生效", i + 1);
    }
    this.update_in(cx, |v, w, cx| v.dismiss(w, cx))?;
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(Keystroke::parse("cmd-n").unwrap(), cx);
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(75))
        .await;
    ensure!(
        this.update(cx, |v, _| matches!(
            v.dialogs.last(),
            Some(Dialog::Connect(_))
        ))?,
        "新建连接快捷键未生效"
    );
    super::bastion::check(this, cx).await?;
    this.update_in(cx, |v, w, cx| v.dismiss(w, cx))?;
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        click(w, cx, 1170., 610.);
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(75))
        .await;
    ensure!(
        this.update(cx, |v, _| v
            .queue
            .jobs
            .iter()
            .any(|j| j.state == State::Pausing))?,
        "暂停按钮未生效"
    );
    // The preview sessions deliberately have no live transport. A drop must reach the
    // transfer controller and be rejected there, never writing any sample path.
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        let start = point(px(296.), px(368.));
        let end = point(px(940.), px(345.));
        w.simulate_mouse_move(start, cx);
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position: start,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        for p in [point(px(320.), px(368.)), end] {
            w.dispatch_event(
                PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: p,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.draw(cx).clear(cx);
        }
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position: end,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(90))
        .await;
    let note = this.update(cx, |v, _| v.status.clone())?;
    ensure!(
        note.contains("目标连接已断开"),
        "拖拽没有到达目标面板 · {note}"
    );
    this.update_in(cx, |v, w, cx| v.dismiss(w, cx))?;
    super::auth::check(this, cx).await
}
