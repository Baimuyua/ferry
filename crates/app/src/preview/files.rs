use super::*;
use gpui_kit::{AsyncWindowContext, WeakEntity};

async fn click(cx: &mut AsyncWindowContext, x: f32, y: f32) -> Result<()> {
    cx.update(|w, cx| {
        w.draw(cx).clear(cx);
        super::smoke::click(w, cx, x, y);
    })?;
    cx.background_executor()
        .timer(Duration::from_millis(55))
        .await;
    Ok(())
}

pub(super) async fn check(this: &WeakEntity<Ferry>, cx: &mut AsyncWindowContext) -> Result<()> {
    let selected = |cx: &mut AsyncWindowContext| this.update(cx, |v, _| v.local.selected.clone());
    click(cx, 245., 172.).await?;
    ensure!(selected(cx)?.len() == 12, "本地表头半选未转为全选");
    click(cx, 245., 172.).await?;
    ensure!(selected(cx)?.is_empty(), "本地取消全选失败");
    click(cx, 245., 203.).await?;
    click(cx, 245., 368.).await?;
    let checked = selected(cx)?;
    ensure!(
        checked.len() == 2 && checked.contains("artifacts") && checked.contains("deploy.sh"),
        "勾选文件和目录失败"
    );
    click(cx, 245., 203.).await?;
    ensure!(
        selected(cx)?.len() == 1 && selected(cx)?.contains("deploy.sh"),
        "取消一项影响其他勾选"
    );
    ensure!(checked.len() == 2, "多选快照被修改");
    this.update_in(cx, |v, w, cx| {
        v.local
            .search
            .update(cx, |s, cx| s.replace_all("yaml", w, cx));
        cx.notify();
    })?;
    click(cx, 245., 172.).await?;
    ensure!(
        selected(cx)?.len() == 1 && selected(cx)?.contains("runtime.yaml"),
        "筛选全选包含隐藏项"
    );
    this.update_in(cx, |v, w, cx| {
        v.local.search.update(cx, |s, cx| s.replace_all("", w, cx));
        cx.notify();
    })?;
    click(cx, 794., 172.).await?;
    ensure!(
        this.update(cx, |v, _| v.tabs[0].pane.selected.len() == 11
            && v.tabs[1].pane.selected.is_empty())?,
        "远程会话选择范围错误"
    );
    click(cx, 794., 172.).await?;
    click(cx, 794., 203.).await?;
    click(cx, 794., 368.).await?;
    ensure!(
        this.update(cx, |v, _| v.tabs[0].pane.selected.len() == 2
            && v.local.selected.len() == 1)?,
        "双栏选择不独立"
    );
    click(cx, 1210., 104.).await?;
    ensure!(
        this.update(cx, |v, _| matches!(
            v.dialogs.last(),
            Some(Dialog::Directory(_))
        ))?,
        "远程目录窗口未打开"
    );
    if let Some(dir) = std::env::var_os("FERRY_PREVIEW_DIR") {
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            w.render_to_image()
                .expect("directory preview")
                .save(PathBuf::from(dir).join("Ferry-Directory.png"))
        })??;
    }
    this.update_in(cx, |v, w, cx| {
        v.dismiss(w, cx);
        cx.notify();
    })?;
    ensure!(
        this.update(cx, |v, _| v.tabs[0].pane.directory == "/opt/inference"
            && v.tabs[0].pane.selected.len() == 2)?,
        "取消浏览影响原目录"
    );
    this.update(cx, |v, cx| {
        v.tabs[0].pane.check_all(false);
        v.local.check_all(false);
        cx.notify();
    })?;
    Ok(())
}
