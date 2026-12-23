use super::*;

// A row click retains the conventional single/Command/Shift behavior. Checkboxes
// are separate hit targets and never start a drag, open a folder or replace peers.
impl Pane {
    pub fn filter(&mut self, cx: &App) {
        let q = read(&self.search, cx).to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        if !self.selected.is_empty() {
            let available: HashSet<_> = self
                .visible
                .iter()
                .map(|&i| &self.entries[i].name)
                .collect();
            Arc::make_mut(&mut self.selected).retain(|name| available.contains(name));
        }
        self.anchor = None;
    }

    pub fn check_all(&mut self, checked: bool) {
        self.selected = if checked {
            Arc::new(
                self.visible
                    .iter()
                    .map(|&i| self.entries[i].name.clone())
                    .collect(),
            )
        } else {
            Arc::default()
        };
        self.anchor = None;
    }

    fn check(&mut self, i: usize, checked: bool) {
        let Some(&ix) = self.visible.get(i) else {
            return;
        };
        let name = &self.entries[ix].name;
        let selected = Arc::make_mut(&mut self.selected);
        if checked {
            selected.insert(name.clone());
        } else {
            selected.remove(name);
        }
        self.anchor = Some(i);
    }

    pub(super) fn select(&mut self, i: usize, multi: bool, range: bool) {
        let Some(&ix) = self.visible.get(i) else {
            return;
        };
        if !multi {
            self.selected = Arc::default();
        }
        if let Some(a) = self.anchor.filter(|_| range) {
            let selected = Arc::make_mut(&mut self.selected);
            for &index in &self.visible[a.min(i)..=a.max(i)] {
                selected.insert(self.entries[index].name.clone());
            }
        } else {
            self.check(i, !multi || !self.selected.contains(&self.entries[ix].name));
        }
    }

    pub(super) fn header_check(
        &self,
        side: Side,
        disconnected: bool,
        cx: &mut Context<Ferry>,
    ) -> Div {
        let count = self.visible.len();
        let checked = self.selected.len();
        let all = count > 0 && checked == count;
        let site = self.site.clone();
        let label = if all {
            "取消全选"
        } else {
            "全选当前列表"
        };
        div().w(px(26.)).flex_shrink_0().child(
            Checkbox::new(format!("{}-all", side.key()))
                .small()
                .accessibility_label(label)
                .tooltip(label)
                .checked(all)
                .indeterminate(checked > 0 && !all)
                .disabled(count == 0 || self.loading || disconnected)
                .on_click(cx.listener(move |this, value, _, cx| {
                    if let Some(pane) = this.pane_mut(&site) {
                        pane.check_all(*value);
                    }
                    cx.notify();
                })),
        )
    }

    pub(super) fn item_check(&self, side: Side, i: usize, cx: &mut Context<Ferry>) -> Div {
        let site = self.site.clone();
        let name = self.entries[self.visible[i]].name.clone();
        div().w(px(26.)).flex_shrink_0().child(
            Checkbox::new((
                if side == Side::Local {
                    "local-check"
                } else {
                    "remote-check"
                },
                i,
            ))
            .small()
            .checked(self.selected.contains(&name))
            .accessibility_label(format!("选择 {name}"))
            .disabled(self.loading)
            .on_click(cx.listener(move |this, value, _, cx| {
                if let Some(pane) = this.pane_mut(&site)
                    && pane
                        .visible
                        .get(i)
                        .is_some_and(|&ix| pane.entries[ix].name == name)
                {
                    pane.check(i, *value);
                }
                cx.notify();
            })),
        )
    }
}
