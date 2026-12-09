use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::prelude::{Frame, Rect, Style};
use ratatui::style::Modifier;
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph};

use crate::settings::{Context, HelpBinding, Keymap};

pub(crate) struct Help {
    context: Context,
    bindings: Vec<HelpBinding>,
    list: ListState,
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

pub(crate) fn footer(keymap: &Keymap, context: Context, actions: &[&str]) -> String {
    let mut text = "F1 Help".to_owned();
    for id in actions {
        if let Some(binding) = keymap.actions(context).find(|binding| binding.id == *id) {
            let key = primary(&binding.keys);
            text.push_str("  ");
            text.push_str(key);
            text.push(' ');
            text.push_str(binding.label);
        }
    }
    text
}

fn primary(keys: &str) -> &str {
    if keys.is_empty() {
        "—"
    } else {
        keys.split(" / ").next().unwrap_or(keys)
    }
}

impl Help {
    pub(crate) fn new(context: Context, keymap: &Keymap) -> Self {
        Self {
            context,
            bindings: keymap.actions(context).cloned().collect(),
            list: ListState::default().with_selected(Some(0)),
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> MenuAction {
        if shortcut(key, self.context) {
            return MenuAction::Close;
        }
        match key.code {
            KeyCode::Esc => return MenuAction::Close,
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

    pub(crate) fn draw(&mut self, frame: &mut Frame) {
        let screen = frame.area();
        let width = screen.width.min(66);
        let height = screen
            .height
            .min(u16::try_from(self.bindings.len() + 4).unwrap_or(32));
        let area = Rect::new(
            screen.x + (screen.width - width) / 2,
            screen.y + (screen.height - height) / 2,
            width,
            height,
        );
        let label = match self.context {
            Context::Panels => "Panels",
            Context::Editor => "Editor",
            Context::Viewer => "Viewer",
        };
        let block = Block::bordered().title(format!(" Help · {label} "));
        let [commands, instructions] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(block.inner(area));
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let items = self.bindings.iter().map(|binding| {
            let keys = if binding.keys.is_empty() {
                "—"
            } else {
                &binding.keys
            };
            ListItem::new(format!("  {:<22} {}", keys, binding.label))
        });
        let list = List::new(items)
            .highlight_symbol("> ")
            .highlight_style(Style::default().add_modifier(Modifier::REVERSED));
        frame.render_stateful_widget(list, commands, &mut self.list);
        frame.render_widget(
            Paragraph::new("↑/↓ Select  Enter Run  Esc Back"),
            instructions,
        );
    }
}
