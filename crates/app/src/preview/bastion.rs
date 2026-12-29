//! Switch an ordinary form to session reuse, then save and reopen it offline.
use super::*;
use gpui_kit::{AsyncWindowContext, WeakEntity};

pub(super) async fn check(this: &WeakEntity<Ferry>, cx: &mut AsyncWindowContext) -> Result<()> {
    this.update_in(cx, |v, w, cx| {
        let Some(Dialog::Connect(form)) = v.dialogs.last_mut() else {
            return;
        };
        for (input, text) in [
            (&form.name, "office-jump"),
            (&form.port, "invalid"),
            (&form.secret, "demo"),
            (&form.jump, "other"),
        ] {
            input.update(cx, |f, cx| f.set_value(text, w, cx));
        }
        form.remember = true;
        cx.notify();
    })?;
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        smoke::click(w, cx, 522., 219.);
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(100))
        .await;
    this.update_in(cx, |v, w, cx| -> Result<()> {
        let Some(Dialog::Connect(form)) = v.dialogs.last() else {
            anyhow::bail!("连接窗口已消失");
        };
        ensure!(form.bastion && read(&form.secret, cx).is_empty(), "切换堡垒机模式后仍保留密码");
        ensure!(read(&form.alias, cx) == "office-jump", "没有带入 SSH 别名");
        form.name.update(cx, |f, cx| f.set_value("研发堡垒机", w, cx));
        v.submit_form(false, cx)?;
        let p = v.store.load()?.profiles.into_iter().find(|p| p.name == "研发堡垒机").context("缺少堡垒机配置")?;
        ensure!(p.bastion_alias.as_deref() == Some("office-jump") && !p.remember && p.jump.is_empty(), "错误保存了被隐藏的连接参数");
        v.form(Some(p), w, cx);
        ensure!(matches!(v.dialogs.last(), Some(Dialog::Connect(form)) if form.bastion && read(&form.alias,cx) == "office-jump"), "未恢复堡垒机模式");
        Ok(())
    })??;
    cx.background_executor()
        .timer(Duration::from_millis(110))
        .await;
    if let Some(dir) = std::env::var_os("FERRY_PREVIEW_DIR") {
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.render_to_image()
                .expect("bastion preview")
                .save(PathBuf::from(dir).join("Ferry-Bastion.png"))
        })??;
    }
    Ok(())
}
