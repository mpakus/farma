use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::prelude::{Frame, Position, Rect};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};

use crate::dialog_ui;

use crate::settings::{Context, HelpBinding, Keymap};

pub(crate) struct Help {
    context: Context,
    bindings: Vec<HelpBinding>,
    list: ListState,
    area: Rect,
}

pub(crate) enum MenuAction {
    Stay,
    Close,
    Run(KeyEvent),
}

pub(crate) fn shortcut(key: KeyEvent, context: Context) -> bool {
    key.code == KeyCode::F(1)
        || (key.code == KeyCode::Char('h') && key.modifiers == KeyModifiers::ALT)
        || (matches!(context, Context::Panels)
            && key.code == KeyCode::Char('?')
            && !key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL))
}

impl Help {
    pub(crate) fn new(context: Context, keymap: &Keymap) -> Self {
        Self {
            context,
            bindings: keymap.actions(context).cloned().collect(),
            list: ListState::default().with_selected(Some(0)),
            area: Rect::default(),
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> MenuAction {
        if shortcut(key, self.context) {
            return MenuAction::Close;
        }
        match key.code {
            KeyCode::Esc | KeyCode::F(10) => return MenuAction::Close,
            KeyCode::Up => self.list.select_previous(),
            KeyCode::Down => self.list.select_next(),
            KeyCode::Home => self.list.select_first(),
            KeyCode::End => self.list.select_last(),
            KeyCode::Enter => {
                if let Some(binding) = self.list.selected().and_then(|i| self.bindings.get(i)) {
                    return MenuAction::Run(binding.event);
                }
            }
            _ => {}
        }
        MenuAction::Stay
    }

    pub(crate) fn click(&mut self, point: Position) -> MenuAction {
        if self.area.contains(point) {
            let at = self.list.offset() + usize::from(point.y - self.area.y);
            if let Some(binding) = self.bindings.get(at) {
                return MenuAction::Run(binding.event);
            }
        }
        MenuAction::Stay
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame) {
        let label = match self.context {
            Context::Panels => "Panels",
            Context::Editor => "Editor",
            Context::Viewer => "Viewer",
        };
        let area = dialog_ui::surface(
            frame,
            &format!("Help · {label}"),
            70,
            u16::try_from(self.bindings.len() + 5).unwrap_or(32),
            crate::classic::SELECT,
        );
        let [commands, instructions] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.area = commands;
        let items = self.bindings.iter().map(|binding| {
            let keys = if binding.keys.is_empty() {
                "—"
            } else {
                &binding.keys
            };
            ListItem::new(format!("  {:<22} {}", keys, binding.label))
        });
        let list = List::new(items).highlight_style(dialog_ui::LIST_CURSOR);
        frame.render_stateful_widget(list, commands, &mut self.list);
        frame.render_widget(
            Paragraph::new("↑/↓ Select  Enter Run  Esc Back"),
            instructions,
        );
    }
}
