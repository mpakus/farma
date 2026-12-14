use crate::i18n;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::widgets::{List, ListState, Paragraph, Wrap};

use crate::{dialog_ui, plugins::PluginInfo};

#[derive(Default)]
pub(crate) struct PluginMenu {
    list: ListState,
    area: Rect,
    count: usize,
    detail_scroll: u16,
    max_scroll: u16,
}

impl PluginMenu {
    pub(crate) fn on_compare(&self, plugins: &[PluginInfo]) -> bool {
        self.selected()
            .and_then(|index| plugins.get(index))
            .is_some_and(|p| {
                p.id == crate::panels::compare::recursive::ID
                    && p.source == "Farma"
                    && p.role == "panel.list"
            })
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        self.list.selected()
    }

    fn select(&mut self, index: usize) {
        let selected = (self.count != 0).then(|| index.min(self.count - 1));
        self.list.select(selected);
        self.detail_scroll = 0;
    }

    pub(crate) fn key(&mut self, key: KeyCode) {
        let index = self.list.selected().unwrap_or(0);
        let page = usize::from(self.area.height.max(1));
        match key {
            KeyCode::Up => self.select(index.saturating_sub(1)),
            KeyCode::Down => self.select(index + 1),
            KeyCode::PageUp => self.select(index.saturating_sub(page)),
            KeyCode::PageDown => self.select(index + page),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(self.count.saturating_sub(1)),
            KeyCode::Left => self.detail_scroll = self.detail_scroll.saturating_sub(1),
            KeyCode::Right => {
                self.detail_scroll = self.detail_scroll.saturating_add(1).min(self.max_scroll);
            }
            _ => {}
        }
    }

    pub(crate) fn click(&mut self, point: Position) {
        if self.area.contains(point) {
            let index = self.list.offset() + usize::from(point.y - self.area.y);
            if index < self.count {
                self.select(index);
            }
        }
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, plugins: &[PluginInfo]) {
        let rows = u16::try_from(plugins.len().clamp(1, 10)).expect("at most ten rows");
        let inner =
            dialog_ui::surface(frame, i18n::tr("Plugins"), 84, rows + 12, dialog_ui::NORMAL);
        let full_hints = crate::classic::action_hints(
            i18n::tr("↑/↓ Select  ←/→ Details  F5 Reload  Esc Close"),
            inner.width,
        );
        let hint_height = u16::try_from(full_hints.height()).unwrap_or(1);
        let [listing, _, details, footer] = Layout::vertical([
            Constraint::Length(rows.min(inner.height.saturating_sub(6).max(1))),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(hint_height),
        ])
        .areas(inner);
        self.area = listing;
        self.count = plugins.len();
        let index = self.list.selected().unwrap_or(0);
        if self.list.selected().is_none() || index >= self.count {
            self.select(index);
        }
        if let Some(info) = self.list.selected().and_then(|i| plugins.get(i)) {
            let rows = plugins.iter().map(|p| {
                if p.role.is_empty() {
                    format!(" {}", p.name)
                } else {
                    format!(" {} · {}", p.name, p.role)
                }
            });
            let list = List::new(rows).highlight_style(dialog_ui::SELECTED);
            frame.render_stateful_widget(list, listing, &mut self.list);
            let text = i18n::format(
                "ID       {0}\nFormats  {1}\nStatus   {2}\nSource   {3}",
                &[
                    &if info.id.is_empty() { "—" } else { &info.id },
                    &if info.formats.is_empty() {
                        "—"
                    } else {
                        &info.formats
                    },
                    &info.status,
                    &info.source,
                ],
            );
            let lines = crate::classic::wrapped_lines(&text, usize::from(details.width));
            self.max_scroll = u16::try_from(lines.len())
                .unwrap_or(u16::MAX)
                .saturating_sub(details.height);
            self.detail_scroll = self.detail_scroll.min(self.max_scroll);
            frame.render_widget(
                Paragraph::new(lines).scroll((self.detail_scroll, 0)),
                details,
            );
        } else {
            self.max_scroll = 0;
            frame.render_widget(
                Paragraph::new(i18n::tr("No plugins found.")).wrap(Wrap { trim: true }),
                listing,
            );
            frame.render_widget(Paragraph::new(i18n::tr("Install a preview plugin in the plugins directory beside config.toml, then press F5.")).wrap(Wrap { trim: true }), details);
        }
        let keys = if self.on_compare(plugins) {
            crate::classic::action_hints(
                i18n::tr("Enter Compare all  F4 Options  Esc Close"),
                inner.width,
            )
        } else if self
            .list
            .selected()
            .and_then(|i| plugins.get(i))
            .is_some_and(|p| p.role.starts_with("panel.") || p.role.contains(", panel.list"))
        {
            crate::classic::action_hints(i18n::tr("Enter Open  F5 Reload  Esc Close"), inner.width)
        } else if self.max_scroll > 0 {
            full_hints
        } else {
            crate::classic::action_hints(i18n::tr("↑/↓ Select  F5 Reload  Esc Close"), inner.width)
        };
        frame.render_widget(Paragraph::new(keys).centered(), footer);
    }
}
