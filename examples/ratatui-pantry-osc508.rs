//! Pantry checklist exposed to the terminal through Molerat and OSC 508.

use molerat::{
    Molerat,
    accesskit::{self, Action, ActionData},
};
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode},
    layout::{Constraint, Layout, Rect},
    style::Stylize,
    widgets::{Block, List, ListState, Paragraph},
};
use std::io;

const INGREDIENTS: &[&str] = &[
    "Aubergine",
    "Basil",
    "Bell pepper",
    "Courgette",
    "Garlic",
    "Olive oil",
    "Onion",
    "Thyme",
    "Tomato",
];

#[derive(Debug)]
enum Message {
    Filter(String),
    Select(usize),
    Toggle(usize),
    Clear,
    Ignore,
}

#[derive(Debug, Default)]
struct App {
    filter: String,
    packed: Vec<&'static str>,
    list: ListState,
    filter_area: Rect,
    list_area: Rect,
}

impl App {
    /// Ingredients that match the filter.
    fn matches(&self) -> Vec<&'static str> {
        let filter = self.filter.to_lowercase();
        let ingredients = INGREDIENTS.iter().copied();
        ingredients
            .filter(|name| name.to_lowercase().contains(&filter))
            .collect()
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::Filter(filter) => {
                self.filter = filter;
                self.list.select(Some(0));
            }
            Message::Select(index) => self.list.select(Some(index)),
            Message::Toggle(index) => {
                let Some(name) = self.matches().get(index).copied() else {
                    return;
                };
                self.list.select(Some(index));
                if self.packed.contains(&name) {
                    self.packed.retain(|packed| *packed != name);
                } else {
                    self.packed.push(name);
                }
            }
            Message::Clear => self.packed.clear(),
            Message::Ignore => {}
        }
    }

    fn message_for_key(&self, key: KeyCode) -> Message {
        let selected = self.list.selected().unwrap_or_default();
        match key {
            KeyCode::Up => Message::Select(selected.saturating_sub(1)),
            KeyCode::Down if selected + 1 < self.matches().len() => Message::Select(selected + 1),
            KeyCode::Enter => Message::Toggle(selected),
            KeyCode::Delete => Message::Clear,
            KeyCode::Char(character) => Message::Filter(format!("{}{character}", self.filter)),
            KeyCode::Backspace => {
                let mut filter = self.filter.clone();
                filter.pop();
                Message::Filter(filter)
            }
            _ => Message::Ignore,
        }
    }

    fn status(&self) -> String {
        format!("{} of {} packed", self.packed.len(), INGREDIENTS.len())
    }

    fn render(&mut self, frame: &mut Frame<'_>) {
        let [filter_area, list_area, status_area] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let list_block = Block::bordered().title(" Pantry ");
        self.filter_area = filter_area;
        self.list_area = list_block.inner(list_area);

        let filter = Paragraph::new(self.filter.as_str());
        frame.render_widget(
            filter.block(Block::bordered().title(" Filter ")),
            filter_area,
        );
        let items = self.matches().into_iter().map(|name| {
            let mark = if self.packed.contains(&name) {
                "x"
            } else {
                " "
            };
            format!("[{mark}] {name}")
        });
        let list = List::new(items)
            .block(list_block)
            .highlight_symbol("▸ ")
            .highlight_style(ratatui::style::Style::new().yellow().bold());
        frame.render_stateful_widget(list, list_area, &mut self.list);
        frame.render_widget(
            format!(
                "{} • type to filter • enter: pack • del: clear • esc: quit",
                self.status()
            )
            .dark_gray(),
            status_area,
        );
    }

    fn publish(&self, molerat: &mut Molerat<Message>) {
        molerat.publish(|ui| {
            ui.command("clear", "Unpack everything", || Message::Clear);
            ui.text_input("filter", "Filter", &self.filter)
                .on_action(Action::SetValue, |request| match &request.data {
                    Some(ActionData::Value(value)) => Message::Filter(value.to_string()),
                    _ => Message::Ignore,
                })
                .with_accesskit(|node| node.set_bounds(cells(self.filter_area)));
            ui.list_box("pantry", "Pantry", |ui| {
                for (index, name) in self.matches().into_iter().enumerate() {
                    let selected = self.list.selected() == Some(index);
                    ui.list_box_option(name, name)
                        .toggled(self.packed.contains(&name))
                        .selected(selected)
                        .focused(selected)
                        .on_focus(move || Message::Select(index))
                        .on_click(move || Message::Toggle(index))
                        .with_accesskit(|node| {
                            if let Some(row) = self.list_row(index) {
                                node.set_bounds(cells(row));
                            }
                        });
                }
            });
            ui.status("status", self.status());
        });
    }

    /// Where an item of the list is on screen, unless it is scrolled out of view.
    fn list_row(&self, index: usize) -> Option<Rect> {
        let row = index.checked_sub(self.list.offset())?;
        self.list_area.rows().nth(row)
    }
}

/// Converts a Ratatui area to AccessKit bounds, in terminal cells.
fn cells(area: Rect) -> accesskit::Rect {
    accesskit::Rect::new(
        area.left().into(),
        area.top().into(),
        area.right().into(),
        area.bottom().into(),
    )
}

fn run(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let mut app = App::default();
    app.list.select(Some(0));
    let mut molerat = Molerat::<Message>::new_osc508("Pantry");

    loop {
        terminal.draw(|frame| app.render(frame))?;
        app.publish(&mut molerat);

        match event::read()? {
            Event::Key(key) if key.is_press() => match key.code {
                KeyCode::Esc => return Ok(()),
                code => app.update(app.message_for_key(code)),
            },
            Event::Sequence(sequence) => {
                molerat.handle_sequence(&sequence.to_bytes());
            }
            _ => {}
        }
        for message in molerat.messages() {
            app.update(message);
        }
    }
}

fn main() -> io::Result<()> {
    ratatui::run(run)
}
