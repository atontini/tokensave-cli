//! Search tools, fill their schema fields, and inspect the resulting JSON.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use crate::theme::Theme;

mod constants {
    pub(super) const MAX_FIELD_BYTES: usize = 4096;
}

/// One input declared by the tool's schema.
pub struct ToolField {
    pub name: String,
    pub kind: String,
    pub description: String,
    pub required: bool,
}

/// The metadata needed to display and invoke a visible tool.
pub struct ToolEntry {
    pub name: String,
    pub description: String,
    pub read_only: bool,
    pub fields: Vec<ToolField>,
}

/// A tool catalog for one selected project.
pub struct ToolCatalog {
    pub project: String,
    pub tools: Vec<ToolEntry>,
}

/// A tool response for inspection in the terminal.
pub struct ToolOutput {
    pub is_error: bool,
    pub truncated: bool,
    pub json: String,
}

/// A catalog load or one explicit tool invocation.
pub enum ToolRequest<'a> {
    Catalog,
    /// Parse and check arguments without running the tool.
    Validate {
        name: &'a str,
        values: &'a [(String, String)],
    },
    Run {
        name: &'a str,
        values: &'a [(String, String)],
        confirmed: bool,
    },
}

/// Completed response from the host.
pub enum ToolUpdate {
    Catalog(ToolCatalog),
    /// Parsed arguments, formatted as JSON for review.
    Validated(String),
    Result(ToolOutput),
}

#[derive(Default)]
enum Step {
    #[default]
    Loading,
    Browse,
    Filter,
    Form,
    Edit(String),
    Validate(Vec<(String, String)>),
    Confirm {
        arguments: String,
        offset: u16,
    },
    Run {
        values: Vec<(String, String)>,
        confirmed: bool,
    },
    Result(u16),
}

#[derive(Default)]
pub(crate) struct ToolView {
    step: Step,
    catalog: Option<ToolCatalog>,
    filter: String,
    row: usize,
    tool: usize,
    field: usize,
    values: Vec<Option<String>>,
    result: Option<ToolOutput>,
    error: Option<String>,
}

impl ToolView {
    pub(crate) fn captures_keys(&self) -> bool {
        matches!(
            &self.step,
            Step::Filter
                | Step::Edit(_)
                | Step::Validate(_)
                | Step::Confirm { .. }
                | Step::Run { .. }
        )
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(&self.step, Step::Run { .. })
    }

    pub(crate) fn is_committing(&self) -> bool {
        matches!(
            &self.step,
            Step::Run {
                confirmed: true,
                ..
            }
        )
    }

    pub(crate) fn cancel_read(&mut self, key: KeyEvent) -> bool {
        if matches!(
            &self.step,
            Step::Run {
                confirmed: false,
                ..
            }
        ) && key.kind == KeyEventKind::Press
            && matches!(key.code, KeyCode::Esc)
        {
            self.step = Step::Form;
            return true;
        }
        false
    }

    pub(crate) fn poll(
        &mut self,
        mut load: impl FnMut(ToolRequest<'_>) -> Option<Result<ToolUpdate, String>>,
    ) -> bool {
        let request = match &self.step {
            Step::Loading => ToolRequest::Catalog,
            Step::Validate(values) => {
                let Some(tool) = self.active_tool() else {
                    return false;
                };
                ToolRequest::Validate {
                    name: &tool.name,
                    values,
                }
            }
            Step::Run { values, confirmed } => {
                let Some(tool) = self.active_tool() else {
                    return false;
                };
                ToolRequest::Run {
                    name: &tool.name,
                    values,
                    confirmed: *confirmed,
                }
            }
            _ => return false,
        };
        let Some(update) = load(request) else {
            return false;
        };
        self.error = None;
        match update {
            Ok(ToolUpdate::Catalog(catalog)) => {
                self.catalog = Some(catalog);
                self.row = 0;
                self.step = Step::Browse;
            }
            Ok(ToolUpdate::Validated(arguments)) => {
                self.step = Step::Confirm {
                    arguments,
                    offset: 0,
                };
            }
            Ok(ToolUpdate::Result(result)) => {
                self.result = Some(result);
                self.step = Step::Result(0);
            }
            Err(error) => {
                self.error = Some(error);
                self.step = if matches!(&self.step, Step::Loading) {
                    Step::Browse
                } else {
                    Step::Form
                };
            }
        }
        true
    }

    fn active_tool(&self) -> Option<&ToolEntry> {
        self.catalog.as_ref()?.tools.get(self.tool)
    }

    fn matching_tools(&self) -> Vec<usize> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let needle = self.filter.to_lowercase();
        catalog
            .tools
            .iter()
            .enumerate()
            .filter(|(_, tool)| {
                tool.name.contains(&needle) || tool.description.to_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub(crate) fn handle(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        match &mut self.step {
            Step::Browse => self.browse(key.code),
            Step::Form => self.form(key.code),
            Step::Filter => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
                    self.step = Step::Browse;
                } else if edit_text(&mut self.filter, key.code) {
                    self.row = 0;
                } else {
                    return false;
                }
                true
            }
            Step::Edit(value) => {
                match key.code {
                    KeyCode::Esc => self.step = Step::Form,
                    KeyCode::Enter => {
                        self.values[self.field] = Some(std::mem::take(value));
                        self.step = Step::Form;
                    }
                    code => return edit_text(value, code),
                }
                true
            }
            Step::Confirm { offset, .. } => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('n' | 'N') => self.step = Step::Form,
                    KeyCode::Char('y' | 'Y') if key.kind == KeyEventKind::Press => self.run(true),
                    KeyCode::Up => *offset = offset.saturating_sub(1),
                    KeyCode::Down => *offset = offset.saturating_add(1),
                    _ => return false,
                }
                true
            }
            Step::Result(offset) => {
                match key.code {
                    KeyCode::Esc => {
                        self.result = None;
                        self.step = Step::Form;
                    }
                    KeyCode::Up => *offset = offset.saturating_sub(1),
                    KeyCode::Down => *offset = offset.saturating_add(1),
                    KeyCode::Home => *offset = 0,
                    KeyCode::End => *offset = u16::MAX,
                    _ => return false,
                }
                true
            }
            Step::Loading | Step::Validate(_) | Step::Run { .. } => false,
        }
    }

    fn browse(&mut self, code: KeyCode) -> bool {
        let matches = self.matching_tools();
        match code {
            KeyCode::Char('/') => self.step = Step::Filter,
            KeyCode::Esc => {
                self.filter.clear();
                self.row = 0;
            }
            KeyCode::Char('r' | 'R') => self.step = Step::Loading,
            KeyCode::Up => self.row = self.row.saturating_sub(1),
            KeyCode::Down => self.row = (self.row + 1).min(matches.len().saturating_sub(1)),
            KeyCode::Enter => {
                let Some(index) = matches.get(self.row) else {
                    return false;
                };
                self.tool = *index;
                self.field = 0;
                self.values = vec![None; self.active_tool().map_or(0, |tool| tool.fields.len())];
                self.error = None;
                self.step = Step::Form;
            }
            _ => return false,
        }
        true
    }

    fn form(&mut self, code: KeyCode) -> bool {
        let Some(tool) = self.active_tool() else {
            return false;
        };
        match code {
            KeyCode::Esc => {
                self.error = None;
                self.step = Step::Browse;
            }
            KeyCode::Up => self.field = self.field.saturating_sub(1),
            KeyCode::Down => self.field = (self.field + 1).min(tool.fields.len().saturating_sub(1)),
            KeyCode::Delete => {
                if let Some(value) = self.values.get_mut(self.field) {
                    *value = None;
                }
            }
            KeyCode::Enter if !tool.fields.is_empty() => {
                self.error = None;
                self.step = Step::Edit(self.values[self.field].clone().unwrap_or_default());
            }
            KeyCode::F(5) => {
                if let Some((field, _)) = tool
                    .fields
                    .iter()
                    .zip(&self.values)
                    .find(|(field, value)| field.required && value.is_none())
                {
                    self.error = Some(format!("Required: {}", field.name));
                } else if tool.read_only {
                    self.run(false);
                } else {
                    self.step = Step::Validate(self.set_values());
                }
            }
            _ => return false,
        }
        true
    }

    fn run(&mut self, confirmed: bool) {
        self.step = Step::Run {
            values: self.set_values(),
            confirmed,
        };
    }

    fn set_values(&self) -> Vec<(String, String)> {
        self.active_tool()
            .into_iter()
            .flat_map(|tool| tool.fields.iter().zip(&self.values))
            .filter_map(|(field, value)| {
                value
                    .as_ref()
                    .map(|value| (field.name.clone(), value.clone()))
            })
            .collect()
    }

    pub(crate) fn render(&mut self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let [title, body, notice, footer] = Layout::vertical([
            Constraint::Length(u16::from(area.height > 2)),
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 4)),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let (heading, controls) = match &self.step {
            Step::Loading => ("Loading the tool catalog...".to_owned(), ""),
            Step::Browse => (
                if self.filter.is_empty() {
                    format!("Tools | {} matches", self.matching_tools().len())
                } else {
                    format!("{} matches | {}", self.matching_tools().len(), self.filter)
                },
                "/ Filter  Enter Open  R Reload",
            ),
            Step::Filter => (
                format!("Filter: {}", self.filter),
                "Type to filter  Enter Done",
            ),
            Step::Form => (self.tool_title(), "Enter Edit  Del Unset  F5 Run"),
            Step::Edit(_) => (self.tool_title(), "Enter Save  Esc Cancel"),
            Step::Validate(_) => ("Checking arguments...".to_owned(), ""),
            Step::Confirm { .. } => (
                "Confirm tool with write effects".to_owned(),
                "Y Run  Esc Cancel  Up/Down",
            ),
            Step::Run { confirmed, .. } => (
                "Tool running...".to_owned(),
                if *confirmed { "" } else { "Esc Cancel" },
            ),
            Step::Result(_) => {
                let label = if self.result.as_ref().is_some_and(|result| result.is_error) {
                    "Tool error"
                } else {
                    "Tool result"
                };
                let heading = if self.result.as_ref().is_some_and(|result| result.truncated) {
                    format!("{label} | Display truncated")
                } else {
                    label.to_owned()
                };
                (heading, "Up/Down  Esc Back")
            }
        };
        frame.render_widget(Paragraph::new(Line::styled(heading, theme.accent())), title);
        frame.render_widget(Paragraph::new(controls), footer);
        if let Some(error) = &self.error {
            let target = if self.catalog.is_none() { body } else { notice };
            frame.render_widget(
                Paragraph::new(Line::styled(error, theme.warning())).wrap(Wrap { trim: true }),
                target,
            );
        } else if let Some(catalog) = &self.catalog
            && matches!(&self.step, Step::Browse | Step::Form)
        {
            frame.render_widget(
                Paragraph::new(format!("Project: {}", catalog.project)),
                notice,
            );
        }
        if body.width == 0 || body.height == 0 {
            return;
        }
        match &self.step {
            Step::Browse | Step::Filter => self.render_catalog(frame, body, theme),
            Step::Form => self.render_form(frame, body, theme),
            Step::Edit(value) => {
                if let Some(field) = self
                    .active_tool()
                    .and_then(|tool| tool.fields.get(self.field))
                {
                    let lines = vec![
                        Line::styled(format!("{} ({})", field.name, field.kind), theme.accent()),
                        Line::raw(field.description.as_str()),
                        Line::raw(format!("> {value}")),
                    ];
                    let editor = Paragraph::new(lines).wrap(Wrap { trim: false });
                    let tail = editor
                        .line_count(body.width)
                        .saturating_sub(usize::from(body.height));
                    frame.render_widget(
                        editor.scroll((u16::try_from(tail).unwrap_or(u16::MAX), 0)),
                        body,
                    );
                }
            }
            Step::Confirm { arguments, offset } => {
                if let Some(tool) = self.active_tool() {
                    let mut lines = vec![Line::raw(tool.name.as_str())];
                    if let Some(catalog) = &self.catalog {
                        lines.push(Line::raw(format!("Project: {}", catalog.project)));
                    }
                    lines.extend(arguments.lines().map(Line::raw));
                    let scrolled = scroll_text(frame, body, lines, *offset);
                    if let Step::Confirm { offset, .. } = &mut self.step {
                        *offset = scrolled;
                    }
                }
            }
            Step::Result(offset) => {
                if let Some(result) = &self.result {
                    let lines = result.json.lines().map(Line::raw).collect();
                    let offset = scroll_text(frame, body, lines, *offset);
                    self.step = Step::Result(offset);
                }
            }
            Step::Loading | Step::Run { .. } if title.height == 0 => {
                let label = if self.is_running() {
                    "Tool running..."
                } else {
                    "Loading the tool catalog..."
                };
                frame.render_widget(Paragraph::new(label), body);
            }
            _ => {}
        }
    }

    fn tool_title(&self) -> String {
        self.active_tool().map_or_else(String::new, |tool| {
            let mode = if tool.read_only {
                "Read-only"
            } else {
                "May write"
            };
            format!("{} | {mode}", tool.name)
        })
    }

    fn render_catalog(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let Some(catalog) = &self.catalog else {
            return;
        };
        let matches = self.matching_tools();
        let height = usize::from(area.height);
        let first = self.row.saturating_sub(height.saturating_sub(1));
        let lines: Vec<_> = matches
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(row, index)| {
                let tool = &catalog.tools[*index];
                let first_line = tool.description.lines().next().unwrap_or_default();
                list_line(
                    row == self.row,
                    format!("{}  {first_line}", tool.name),
                    theme,
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_form(&self, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
        let Some(tool) = self.active_tool() else {
            return;
        };
        if tool.fields.is_empty() {
            frame.render_widget(
                Paragraph::new(tool.description.as_str()).wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        let [form, hint] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(u16::from(area.height > 1)),
        ])
        .areas(area);
        let height = usize::from(form.height);
        let first = self.field.saturating_sub(height.saturating_sub(1));
        let lines: Vec<_> = tool
            .fields
            .iter()
            .zip(&self.values)
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(index, (field, value))| {
                let required = if field.required { "*" } else { "" };
                let value = value.as_deref().unwrap_or("<unset>");
                list_line(
                    self.field == index,
                    format!("{}{required} ({})  {value}", field.name, field.kind),
                    theme,
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), form);
        if let Some(field) = tool.fields.get(self.field) {
            frame.render_widget(Paragraph::new(field.description.as_str()), hint);
        }
    }
}

fn edit_text(value: &mut String, code: KeyCode) -> bool {
    match code {
        KeyCode::Backspace => {
            value.pop();
        }
        KeyCode::Char(character)
            if value.len() + character.len_utf8() <= constants::MAX_FIELD_BYTES =>
        {
            value.push(character);
        }
        _ => return false,
    }
    true
}

fn list_line(selected: bool, text: String, theme: Theme) -> Line<'static> {
    if selected {
        Line::styled(format!("> {text}"), theme.selected())
    } else {
        Line::raw(format!("  {text}"))
    }
}

fn scroll_text(frame: &mut Frame<'_>, area: Rect, lines: Vec<Line<'_>>, offset: u16) -> u16 {
    let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
    let last = paragraph
        .line_count(area.width)
        .saturating_sub(usize::from(area.height));
    let offset = offset.min(u16::try_from(last).unwrap_or(u16::MAX));
    frame.render_widget(paragraph.scroll((offset, 0)), area);
    offset
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn fixture() -> ToolView {
        let mut view = ToolView::default();
        assert!(view.poll(|request| {
            assert!(matches!(request, ToolRequest::Catalog));
            Some(Ok(ToolUpdate::Catalog(ToolCatalog {
                project: "demo-project".to_owned(),
                tools: vec![
                    ToolEntry {
                        name: "tokensave_status".to_owned(),
                        description: "Index status".to_owned(),
                        read_only: true,
                        fields: vec![],
                    },
                    ToolEntry {
                        name: "tokensave_str_replace".to_owned(),
                        description: "Change a file".to_owned(),
                        read_only: false,
                        fields: vec![ToolField {
                            name: "path".to_owned(),
                            kind: "string".to_owned(),
                            description: "File to change".to_owned(),
                            required: true,
                        }],
                    },
                ],
            })))
        }));
        view
    }

    fn press(view: &mut ToolView, code: KeyCode) {
        assert!(view.handle(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    #[test]
    fn schema_inputs_are_reviewed_before_writes() {
        let mut view = fixture();
        press(&mut view, KeyCode::Char('/'));
        for character in "replace".chars() {
            press(&mut view, KeyCode::Char(character));
        }
        press(&mut view, KeyCode::Enter);
        press(&mut view, KeyCode::Enter);
        press(&mut view, KeyCode::F(5));
        assert!(
            view.error
                .as_ref()
                .is_some_and(|error| error.contains("path"))
        );
        assert!(!view.poll(|_| panic!("missing required field must not run")));
        press(&mut view, KeyCode::Enter);
        for character in "demo.rs".chars() {
            press(&mut view, KeyCode::Char(character));
        }
        press(&mut view, KeyCode::Enter);
        press(&mut view, KeyCode::F(5));
        assert!(!view.handle(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)));
        assert!(view.poll(|request| {
            assert!(matches!(request, ToolRequest::Validate { .. }));
            Some(Err("Parameter path is invalid".to_owned()))
        }));
        assert!(view.error.is_some());
        assert!(!view.poll(|_| panic!("invalid arguments must not reach confirmation")));
        let validate = |view: &mut ToolView| {
            press(view, KeyCode::F(5));
            assert!(view.poll(|request| {
                let ToolRequest::Validate { name, values } = request else {
                    panic!("expected validation before confirmation");
                };
                assert_eq!(name, "tokensave_str_replace");
                assert_eq!(values, [("path".to_owned(), "demo.rs".to_owned())]);
                Some(Ok(ToolUpdate::Validated(
                    "{\n  \"path\": \"demo.rs\"\n}".to_owned(),
                )))
            }));
        };
        validate(&mut view);
        for width in [36, 90] {
            let mut terminal = Terminal::new(TestBackend::new(width, 10)).unwrap();
            terminal
                .draw(|frame| view.render(frame, frame.area(), Theme::Monochrome))
                .unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(screen.contains("demo-project"));
            assert!(screen.contains("\"path\": \"demo.rs\""));
            assert!(screen.contains("Y Run"));
        }
        assert!(!view.poll(|_| panic!("review must not run the tool")));
        press(&mut view, KeyCode::Esc);
        assert!(!view.poll(|_| panic!("cancellation must not run the tool")));
        validate(&mut view);
        press(&mut view, KeyCode::Char('y'));
        assert!(view.is_committing());
        assert!(view.poll(|request| {
            let ToolRequest::Run {
                name,
                values,
                confirmed,
            } = request
            else {
                panic!("expected tool invocation");
            };
            assert_eq!(name, "tokensave_str_replace");
            assert!(confirmed);
            assert_eq!(values, [("path".to_owned(), "demo.rs".to_owned())]);
            Some(Ok(ToolUpdate::Result(ToolOutput {
                is_error: false,
                truncated: false,
                json: "{}".to_owned(),
            })))
        }));
        assert!(!view.is_committing());
    }

    #[test]
    fn running_read_only_tools_can_be_cancelled() {
        let mut view = fixture();
        press(&mut view, KeyCode::Enter);
        press(&mut view, KeyCode::F(5));
        assert!(view.is_running());
        assert!(!view.is_committing());
        assert!(view.cancel_read(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!view.is_running());
    }
}
