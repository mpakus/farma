//! Session layout and file-panel commands. Drawing and mouse input share the same bounds.
use super::{App, KeyCode as K, KeyEvent, KeyModifiers as M, Opened, Rect, i18n};
use std::ops::RangeInclusive;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Controls {
    body: Rect,
    offset: i32,
    shorter: [u16; 2],
    pub hidden: Option<usize>,
    pub hide_keys: bool,
    pub selecting: Option<bool>,
}

impl Controls {
    fn divider(&self, width: u16) -> u16 {
        let min = 11.min(width / 2);
        let center = i32::from(width.div_ceil(2));
        u16::try_from((center + self.offset).clamp(i32::from(min), i32::from(width - min))).unwrap()
    }

    pub fn areas(&self, body: Rect) -> [Rect; 2] {
        let left = self.divider(body.width);
        std::array::from_fn(|i| {
            let (x, width) = if i == 0 {
                (body.x, left)
            } else {
                (body.x + left, body.width - left)
            };
            let height = body.height - self.shorter[i].min(body.height.saturating_sub(6));
            Rect::new(x, body.y, width, height)
        })
    }

    pub fn place(&mut self, body: Rect) -> [Rect; 2] {
        self.body = body;
        self.areas(body)
    }

    fn width(&mut self, delta: i32) {
        let width = self.body.width;
        let min = i32::from(11.min(width / 2));
        let next = i32::from(self.divider(width)) + delta;
        self.offset = next.clamp(min, i32::from(width) - min) - i32::from(width.div_ceil(2));
    }

    fn height(&mut self, side: Option<usize>, shrink: bool) {
        let limit = self.body.height.saturating_sub(6);
        for (i, amount) in self.shorter.iter_mut().enumerate() {
            if side.is_none_or(|s| s == i) {
                *amount = (*amount).min(limit);
                *amount = if shrink {
                    amount.saturating_add(1).min(limit)
                } else {
                    amount.saturating_sub(1)
                };
            }
        }
    }
}

// Far marks the row being left. Home and End include the boundary row.
pub(super) fn stroke(
    key: K,
    cursor: usize,
    last: usize,
    page: usize,
) -> (RangeInclusive<usize>, usize) {
    let step = page.saturating_sub(1).max(1);
    let (up, count) = match key {
        K::Up => (true, 1),
        K::Down => (false, 1),
        K::Home => (true, cursor + 1),
        K::End => (false, last - cursor + 1),
        K::PageUp => (true, step),
        K::PageDown => (false, step),
        _ => unreachable!(),
    };
    if up {
        (
            cursor.saturating_sub(count - 1)..=cursor,
            cursor.saturating_sub(count),
        )
    } else {
        (
            cursor..=(cursor + count - 1).min(last),
            (cursor + count).min(last),
        )
    }
}

pub(super) fn range_key(key: KeyEvent) -> bool {
    matches!(
        key.code,
        K::Up | K::Down | K::Home | K::End | K::PageUp | K::PageDown
    ) && key.modifiers == M::SHIFT
}

impl App {
    fn toggle_side(&mut self, side: usize) {
        let layout = &mut self.controls;
        if self.console.visible {
            self.console.visible = false;
            layout.hidden = Some(side ^ 1);
            self.active = side;
        } else if layout.hidden == Some(side) {
            layout.hidden = None;
        } else if layout.hidden.is_some() {
            self.console.visible = true;
            layout.hidden = None;
        } else {
            if side == self.active {
                self.tree = None;
                self.quick_view
                    .set_mode(crate::quick_view::ViewMode::Hidden);
            }
            layout.hidden = Some(side);
            self.active = side ^ 1;
        }
        if let Some(tree) = &mut self.tree {
            tree.focused = false;
        }
    }

    fn swap_panels(&mut self) {
        self.panels.swap(0, 1);
        self.temp_panels.swap(0, 1);
        self.last_folders.swap(0, 1);
        self.active ^= 1;
        self.console_panel ^= 1;
        self.controls.hidden = self.controls.hidden.map(|side| side ^ 1);
        if let Some(find) = &mut self.find {
            find.panel ^= 1;
        }
    }

    fn same_folder(&mut self) {
        if self.temp_panels.iter().any(Option::is_some) {
            self.status = i18n::tr("This action is unavailable in the temporary panel.").into();
            return;
        }
        let side = self.active ^ 1;
        let source = &self.panels[self.active];
        let name = source.cursor_name();
        if source.folder_parts() == self.panels[side].folder_parts() {
            self.panels[side].focus_name(name.as_deref());
            self.controls.hidden = None;
            self.console.visible = false;
            self.tree = None;
            self.quick_view
                .set_mode(crate::quick_view::ViewMode::Hidden);
            self.status.clear();
            return;
        }
        let archive = source.archive();
        let load = self.panels[side].folder_loader(source.folder_location());
        self.open(move |cancel| {
            let mut other = load(cancel)?;
            if let (Some(old), Some(new)) = (archive, other.archive()) {
                old.check_stamp(new.stamp())?;
            }
            other.focus_name(name.as_deref());
            Ok(Opened::Folder(side, Some(Box::new(other))))
        });
    }

    pub(super) fn reread(&mut self, side: usize) {
        if self.temp_panels[side].is_some() {
            self.status = i18n::tr("This action is unavailable in the temporary panel.").into();
            return;
        }
        if let Some(old) = self.panels[side].archive() {
            self.open(move |cancel| {
                let archive = crate::archive::Archive::open(old.path().to_owned(), cancel)?;
                Ok(Opened::Reread(side, Arc::new(archive)))
            });
        } else {
            let result = self.panels[side].refresh();
            self.navigation_result(result);
            self.quick_view.invalidate();
        }
    }

    pub(super) fn control_panels(&mut self, key: KeyEvent) -> bool {
        let selecting = self.controls.selecting.take();
        let ctrl_shift = M::CONTROL | M::SHIFT;
        let ctrl_alt = M::CONTROL | M::ALT;
        match (key.code, key.modifiers) {
            (K::F(n @ (1 | 2)), M::CONTROL) => self.toggle_side(usize::from(n - 1)),
            (K::Char('o'), M::CONTROL) => self.console.visible ^= true,
            (K::Char('b'), M::CONTROL) => self.controls.hide_keys ^= true,
            (K::Char('u'), M::CONTROL) => self.swap_panels(),
            (K::Char('r'), M::CONTROL) => self.reread(self.active),
            (K::Char('s'), m) if m == ctrl_alt => self.same_folder(),
            (K::Char('p'), M::CONTROL) if !self.quick_view.has_video() => {
                self.toggle_side(self.active ^ 1);
            }
            (K::Char('h'), m) if m == ctrl_alt => self.toggle_side(self.active ^ 1),
            (K::Left | K::Right, M::CONTROL) if !self.console.editing() => {
                self.controls
                    .width(if key.code == K::Left { -1 } else { 1 });
            }
            (K::Up | K::Down, m) if m == M::CONTROL || m == ctrl_shift => {
                self.controls
                    .height((m == ctrl_shift).then_some(self.active), key.code == K::Up);
            }
            (K::Left, m) if m == ctrl_alt => self.controls.offset = 0,
            (K::Up, m) if m == ctrl_alt => self.controls.shorter = [0; 2],
            (K::Tab | K::BackTab, _)
                if self.controls.hidden.is_some() && !self.console.editing() => {}
            _ if range_key(key)
                && !self.console.visible
                && !self.tree.as_ref().is_some_and(|tree| tree.focused) =>
            {
                self.status.clear();
                self.controls.selecting = if let Some(panel) = &mut self.temp_panels[self.active] {
                    panel.mark_range(key.code, selecting)
                } else {
                    self.panels[self.active].mark_range(key.code, selecting)
                };
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_clamps_and_restores_after_terminal_resize() {
        let mut controls = Controls::default();
        let body = Rect::new(0, 1, 81, 22);
        controls.place(body);
        for _ in 0..100 {
            controls.width(-1);
            controls.height(Some(1), true);
        }
        let [a, b] = controls.areas(body);
        assert_eq!((a.width, b.width, a.height, b.height), (11, 70, 22, 6));
        assert_eq!(a.right(), b.x);
        controls.width(1);
        assert_eq!(controls.areas(body)[0].width, 12);
        for w in 0..35 {
            let [a, b] = controls.place(Rect::new(0, 1, w, 3));
            assert_eq!(a.width + b.width, w);
            assert_eq!(b.height, 3);
        }
        assert_eq!(controls.place(body)[0].width, 12);
    }
}
