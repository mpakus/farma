//! Scoped editors for the ordered F2 tree and per-mask commands.
use crate::{
    App,
    associations::Association,
    classic::{Command, Menu, RULES, USER},
    dialog_ui::{self, CANCEL, Controls, State},
    i18n::{self, tr},
    masks::Masks,
    status_line,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Frame, layout::Position};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    io,
};
use unicode_width::UnicodeWidthStr;

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum MenuConfig {
    Legacy(BTreeMap<String, String>),
    Ordered(Vec<Item>),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Item {
    name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    command: Option<String>,
    items: Option<Vec<Self>>,
}

impl Item {
    pub(crate) fn command(name: &str, command: &str) -> Self {
        Self {
            name: name.into(),
            key: String::new(),
            command: Some(command.into()),
            items: None,
        }
    }
    pub(crate) fn label(&self) -> String {
        let mut label = status_line(&self.name);
        if self.items.is_some() {
            label.push_str(" ▸");
        }
        label
    }
}

impl MenuConfig {
    pub(crate) fn entries(&self) -> io::Result<Vec<Item>> {
        match self {
            Self::Legacy(map) => Ok(map.iter().map(|(n, c)| Item::command(n, c)).collect()),
            Self::Ordered(rows) => {
                validate(rows, 0)?;
                Ok(rows.clone())
            }
        }
    }
}

fn validate(rows: &[Item], depth: usize) -> io::Result<()> {
    let mut keys = HashSet::new();
    for item in rows {
        if item.name.trim().is_empty() || item.name.chars().any(char::is_control) || depth >= 8 {
            return Err(io::Error::other(tr(
                "Enter a menu name. Maximum depth is eight levels.",
            )));
        }
        if !item.key.is_empty()
            && (item.key.chars().count() != 1
                || !item.key.chars().all(char::is_alphanumeric)
                || !keys.insert(item.key.to_lowercase()))
        {
            return Err(io::Error::other(tr(
                "Use a unique letter or digit in this menu.",
            )));
        }
        match (&item.command, &item.items) {
            (Some(cmd), None) if !cmd.trim().is_empty() => (),
            (None, Some(children)) => validate(children, depth + 1)?,
            _ => return Err(io::Error::other(tr("Enter a command or choose a submenu."))),
        }
    }
    Ok(())
}

fn level<'a>(mut items: &'a mut Vec<Item>, path: &[usize]) -> &'a mut Vec<Item> {
    for &i in path {
        items = items[i].items.as_mut().expect("active submenu");
    }
    items
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Command,
    Submenu,
    Rule,
}
#[derive(Clone, Copy, PartialEq)]
enum Edit {
    New,
    Modify,
    Delete,
    Move(usize),
}

pub(crate) struct Form {
    kind: Kind,
    edit: Edit,
    fields: Vec<String>,
    at: usize,
    state: State,
    error: String,
}

impl Form {
    fn new(kind: Kind, edit: Edit, fields: Vec<String>) -> Self {
        Self {
            kind,
            edit,
            fields,
            at: 0,
            state: State::default(),
            error: String::new(),
        }
    }
    fn labels(&self) -> &'static [&'static str] {
        match self.kind {
            Kind::Rule => &["File mask", "Description", "Open", "View", "Edit"],
            Kind::Command => &["Name", "Menu key", "Command"],
            Kind::Submenu => &["Name", "Menu key"],
        }
    }
    fn controls(&self) -> Controls {
        if self.edit == Edit::Delete {
            return Controls {
                buttons: &[("Delete", KeyCode::Delete), CANCEL],
                field: false,
                initial: 1,
            };
        }
        let buttons: &[dialog_ui::Button] = if self.edit == Edit::New && self.kind != Kind::Rule {
            &[
                ("Save", KeyCode::Enter),
                ("Next field", KeyCode::F(6)),
                ("F2 Command/submenu", KeyCode::F(2)),
                CANCEL,
            ]
        } else {
            &[
                ("Save", KeyCode::Enter),
                ("Next field", KeyCode::F(6)),
                CANCEL,
            ]
        };
        Controls {
            buttons,
            field: true,
            initial: 0,
        }
    }
    pub(crate) fn draw(&mut self, frame: &mut Frame) {
        let controls = self.controls();
        let title = tr(match self.kind {
            Kind::Rule => "File associations",
            Kind::Command => "User menu",
            Kind::Submenu => "Submenu",
        });
        let mut body = if controls.field {
            let width = usize::from(frame.area().width.min(72).saturating_sub(12));
            self.labels()
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    let value = status_line(&self.fields[i]);
                    let value =
                        crate::panels::tail(&value, width.saturating_sub(tr(label).width() + 2));
                    let line = i18n::format("{0}: {1}", &[&tr(label), &value]);
                    let prefix = if i == self.at { "› " } else { "  " };
                    format!("{prefix}{line}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            i18n::format(
                "Remove “{0}” and any nested entries?",
                &[&status_line(&self.fields[0])],
            )
        };
        if !self.error.is_empty() {
            body.push('\n');
            body.push_str(&self.error);
        }
        dialog_ui::draw(
            frame,
            title,
            &body,
            controls.field.then_some(self.fields[self.at].as_str()),
            !controls.field,
            controls,
            &mut self.state,
        );
    }
    pub(crate) fn click(&mut self, point: Position) -> bool {
        self.state.click(
            point,
            (self.edit != Edit::Delete).then_some(self.fields[self.at].as_str()),
        )
    }
    pub(crate) fn paste(&mut self, text: &str) {
        if self.edit != Edit::Delete {
            self.state.insert(&mut self.fields[self.at], text, 4096);
        }
    }
    fn input(&mut self, key: KeyEvent) {
        self.error.clear();
        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::F(6) => {
                let n = self.labels().len();
                let reverse =
                    key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
                self.at = (self.at + if reverse { n - 1 } else { 1 }) % n;
                self.state.focus_field();
            }
            KeyCode::F(2) if self.edit == Edit::New && self.kind != Kind::Rule => {
                self.kind = if self.kind == Kind::Command {
                    Kind::Submenu
                } else {
                    Kind::Command
                };
                self.at = self.at.min(self.labels().len() - 1);
                self.state.focus_field();
            }
            KeyCode::Char('u') if key.modifiers == KeyModifiers::CONTROL => {
                self.fields[self.at].clear();
                self.state.focus_field();
            }
            _ => self.state.edit(&mut self.fields[self.at], key, 4096),
        }
    }
    fn rule(&self) -> io::Result<Association> {
        let field = |i: usize| (!self.fields[i].trim().is_empty()).then(|| self.fields[i].clone());
        let mask = field(0)
            .ok_or_else(|| io::Error::other(tr("Enter a file mask. Use * for all files.")))?;
        if self.fields[2..].iter().all(|s| s.trim().is_empty()) {
            return Err(io::Error::other(tr("Enter at least one command.")));
        }
        Ok(Association {
            mask: Masks::parse(mask)?,
            description: self.fields[1].clone(),
            open: field(2),
            view: field(3),
            edit: field(4),
        })
    }
    fn item(&self, old: Option<&Item>) -> Item {
        Item {
            name: self.fields[0].clone(),
            key: self.fields[1].clone(),
            command: (self.kind == Kind::Command).then(|| self.fields[2].clone()),
            items: (self.kind == Kind::Submenu)
                .then(|| old.and_then(|it| it.items.clone()).unwrap_or_default()),
        }
    }
}

fn change<T>(
    rows: &mut Vec<T>,
    row: usize,
    edit: Edit,
    value: impl FnOnce(Option<&T>) -> io::Result<T>,
) -> io::Result<usize> {
    let index = row.min(rows.len());
    match edit {
        Edit::New => rows.insert(index, value(None)?),
        Edit::Modify => rows[index] = value(Some(&rows[index]))?,
        Edit::Delete => {
            rows.remove(index);
        }
        Edit::Move(to) => {
            rows.swap(index, to);
            return Ok(to);
        }
    }
    Ok(index)
}

impl App {
    pub(crate) fn show_list(&mut self, group: usize, row: usize) {
        let root = self.menu_path.is_empty();
        let settings = &self.profile.settings;
        let mut menu = if group == RULES {
            Menu::rules(&settings.associations)
        } else {
            let mut items = if group == USER {
                settings.user_menu()
            } else {
                Vec::new()
            };
            Menu::new(
                group,
                self.updates.enabled,
                &settings.keymap,
                level(&mut items, &self.menu_path),
                root,
            )
        };
        if group == USER && root {
            self.add_macros(&mut menu);
        }
        menu.select(row);
        self.menu = Some(menu);
    }
    pub(crate) fn run_user_command(&mut self, index: usize) {
        let mut items = self.profile.settings.user_menu();
        let item = &level(&mut items, &self.menu_path)[index];
        if let Some(cmd) = &item.command {
            self.menu = None;
            self.run_command_template(cmd, false);
        } else {
            self.menu_path.push(index);
            self.show_list(USER, 0);
        }
    }
    pub(crate) fn edit_rule(&mut self, index: usize) {
        self.customization = Some(self.make_form(RULES, index, Edit::Modify));
    }
    fn make_form(&self, group: usize, row: usize, edit: Edit) -> Form {
        if group == RULES {
            let fields = if edit == Edit::New {
                vec![String::new(); 5]
            } else {
                let r = &self.profile.settings.associations[row];
                vec![
                    r.mask.source.clone(),
                    r.description.clone(),
                    r.open.clone().unwrap_or_default(),
                    r.view.clone().unwrap_or_default(),
                    r.edit.clone().unwrap_or_default(),
                ]
            };
            Form::new(Kind::Rule, edit, fields)
        } else if edit == Edit::New {
            Form::new(Kind::Command, edit, vec![String::new(); 3])
        } else {
            let mut items = self.profile.settings.user_menu();
            let it = &level(&mut items, &self.menu_path)[row];
            Form::new(
                if it.items.is_some() {
                    Kind::Submenu
                } else {
                    Kind::Command
                },
                edit,
                vec![
                    it.name.clone(),
                    it.key.clone(),
                    it.command.clone().unwrap_or_default(),
                ],
            )
        }
    }
    pub(crate) fn custom_key(&mut self, key: KeyEvent) -> bool {
        let menu = self.menu.as_ref().expect("open list");
        let (group, row) = (menu.group, menu.row);
        if !matches!(group, USER | RULES) {
            return false;
        }
        let editable = matches!(menu.command(), Some(Command::User(_) | Command::Rule(_)));
        let edit = match (key.code, key.modifiers) {
            (KeyCode::Insert, KeyModifiers::NONE) => Edit::New,
            (KeyCode::F(4), KeyModifiers::NONE | KeyModifiers::SHIFT) if editable => Edit::Modify,
            (KeyCode::Delete, KeyModifiers::NONE) if editable => Edit::Delete,
            (KeyCode::Up | KeyCode::Down, KeyModifiers::CONTROL) => {
                let to = if key.code == KeyCode::Up {
                    row.saturating_sub(1)
                } else {
                    row + 1
                };
                let mut items = self.profile.settings.user_menu();
                let len = if group == RULES {
                    self.profile.settings.associations.len()
                } else {
                    level(&mut items, &self.menu_path).len()
                };
                if editable && to != row && to < len {
                    let form = self.make_form(group, row, Edit::Move(to));
                    let result = self.save_form(&form);
                    self.navigation_result(result);
                }
                return true;
            }
            (KeyCode::Right, KeyModifiers::NONE) if group == USER && editable => {
                let mut items = self.profile.settings.user_menu();
                if level(&mut items, &self.menu_path)[row].items.is_some() {
                    self.menu_path.push(row);
                    self.show_list(USER, 0);
                }
                return true;
            }
            (KeyCode::Esc | KeyCode::Left, _) if group == USER && !self.menu_path.is_empty() => {
                let index = self.menu_path.pop().expect("parent");
                self.show_list(USER, index);
                return true;
            }
            (KeyCode::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT) if group == USER => {
                let mut items = self.profile.settings.user_menu();
                let key = c.to_lowercase().to_string();
                if let Some(index) = level(&mut items, &self.menu_path)
                    .iter()
                    .position(|it| it.key.to_lowercase() == key)
                {
                    self.run_user_command(index);
                    return true;
                }
                return false;
            }
            _ => return false,
        };
        self.customization = Some(self.make_form(group, row, edit));
        true
    }
    fn save_form(&mut self, form: &Form) -> io::Result<()> {
        let menu = self.menu.as_ref().expect("editing list");
        let (group, row) = (menu.group, menu.row);
        let settings = &mut self.profile.settings;
        let index = if group == RULES {
            let mut rows = settings.associations.clone();
            let i = change(&mut rows, row, form.edit, |_| form.rule())?;
            settings.save_section("associations", &rows)?;
            i
        } else {
            let mut items = settings.user_menu();
            let i = change(level(&mut items, &self.menu_path), row, form.edit, |old| {
                Ok(form.item(old))
            })?;
            settings.save_section("user_menu", &items)?;
            i
        };
        self.show_list(group, index);
        Ok(())
    }
    pub(crate) fn form_key(&mut self, key: KeyEvent) {
        let mut form = self.customization.take().expect("open form");
        if crate::control_c(key) || matches!(key.code, KeyCode::Esc | KeyCode::F(10)) {
            return;
        }
        let controls = form.controls();
        let key = if controls.field && matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            key
        } else if let Some(k) = form.state.key(controls, key) {
            k
        } else {
            self.customization = Some(form);
            return;
        };
        match key.code {
            KeyCode::Esc => return,
            KeyCode::Enter if controls.field => (),
            KeyCode::Delete if !controls.field => (),
            _ => {
                if controls.field {
                    form.input(key);
                }
                self.customization = Some(form);
                return;
            }
        }
        if let Err(e) = self.save_form(&form) {
            form.error = status_line(&e.to_string());
            self.customization = Some(form);
        }
    }
}
