use accesskit::{
    Action, ActionData, ActionRequest, Live, Node, NodeId, Role, ScrollUnit, Toggled, TreeId,
    TreeUpdate,
};
use osc508::{ActionKind, ActionName, Bounds, Checked, Client, CustomAction, Element, Tree};
use std::collections::{HashMap, HashSet};

/// AccessKit actions that OSC 508 has a name for.
///
/// Custom actions are listed separately on each node, so they are not included here.
const ACTIONS: &[(Action, ActionName)] = &[
    (Action::Click, ActionName::Click),
    (Action::Focus, ActionName::Focus),
    (Action::Expand, ActionName::Expand),
    (Action::Collapse, ActionName::Collapse),
    (Action::Increment, ActionName::Increment),
    (Action::Decrement, ActionName::Decrement),
    (Action::ScrollIntoView, ActionName::ScrollIntoView),
    (Action::ScrollUp, ActionName::ScrollUp),
    (Action::ScrollDown, ActionName::ScrollDown),
    (Action::ShowContextMenu, ActionName::ShowContextMenu),
    (Action::SetValue, ActionName::SetValue),
];

/// Connects a Molerat tree to the terminal the application runs in.
///
/// This is a small wrapper around the upstream [`osc508::Client`], which sends the tree as escape
/// sequences and keeps track of what has changed since the last one. See the
/// [OSC 508 specification] for details about sessions, updates, and actions.
///
/// [OSC 508 specification]: https://osc508.github.io/spec/
#[derive(Debug)]
pub(crate) struct Osc508 {
    /// The application's session with the terminal.
    client: Client,
    /// The published semantic tree.
    nodes: Nodes,
    /// The latest tree, for when the terminal asks for it between updates.
    latest: Option<Tree>,
}

impl Osc508 {
    /// Asks the terminal whether it supports OSC 508.
    ///
    /// The answer arrives through [`Osc508::handle_sequence`] and starts the session.
    pub(crate) fn start(application: &str) -> Self {
        Self {
            client: Client::start(application),
            nodes: Nodes::default(),
            latest: None,
        }
    }

    /// Sends what has changed in the semantic tree.
    pub(crate) fn update(&mut self, update: &TreeUpdate) {
        if let Some(tree) = self.nodes.apply(update) {
            self.latest = Some(tree);
            self.publish();
        }
    }

    /// Sends the latest tree if the terminal wants it and does not have it yet.
    fn publish(&self) {
        if let Some(tree) = &self.latest {
            // The terminal keeps the previous tree if this one exceeds its limits.
            let _ = self.client.publish(tree);
        }
    }

    /// Handles a sequence from the terminal and returns whether it belongs to OSC 508.
    pub(crate) fn handle_sequence(&self, sequence: &[u8]) -> bool {
        let handled = self.client.feed(sequence);
        if handled {
            self.publish();
        }
        handled
    }

    /// Ends the session until [`Osc508::resume`] is called.
    pub(crate) fn suspend(&self) {
        self.client.suspend();
    }

    /// Starts a new session. The terminal asks for the latest tree if something reads it.
    pub(crate) fn resume(&self) {
        self.client.resume();
    }

    /// Drains action requests received through [`Osc508::handle_sequence`].
    pub(crate) fn drain_actions(&self) -> Vec<ActionRequest> {
        let actions = self.client.drain_actions();
        actions.into_iter().filter_map(action_request).collect()
    }
}

/// The AccessKit nodes that make up the current semantic tree.
#[derive(Debug, Default)]
struct Nodes {
    /// The root node, once a tree has been published.
    root: Option<NodeId>,
    /// Nodes indexed by their AccessKit IDs.
    nodes: HashMap<NodeId, Node>,
}

impl Nodes {
    /// Applies an AccessKit update and converts the resulting tree.
    fn apply(&mut self, update: &TreeUpdate) -> Option<Tree> {
        if let Some(tree) = &update.tree {
            self.root = Some(tree.root);
        }
        self.nodes.extend(update.nodes.iter().cloned());

        let mut visited = HashSet::new();
        let root = self.element(self.root?, None, &mut visited);
        self.nodes.retain(|id, _| visited.contains(id));
        Some(Tree {
            root: root?,
            focus: key(update.focus),
            ..Tree::default()
        })
    }

    /// Converts a node and its descendants, leaving out hidden ones.
    ///
    /// `set_size` is the number of items in the parent, which AccessKit keeps on the container and
    /// OSC 508 on each item.
    fn element(
        &self,
        id: NodeId,
        set_size: Option<usize>,
        visited: &mut HashSet<NodeId>,
    ) -> Option<Element> {
        let node = self.nodes.get(&id)?;
        if !visited.insert(id) {
            return None;
        }
        let child_set_size = node.size_of_set().unwrap_or(node.children().len());
        let children = node
            .children()
            .iter()
            .filter_map(|child| self.element(*child, Some(child_set_size), visited))
            .collect();
        if node.is_hidden() {
            return None;
        }

        let role = role(node.role());
        let toggled = node.toggled();
        let is_button = role == osc508::Role::Button;
        let position = node.position_in_set();
        let mut element = Element {
            children,
            label: node.label().map(str::to_owned),
            value: node.value().map(str::to_owned),
            description: node.description().map(str::to_owned),
            placeholder: node.placeholder().map(str::to_owned),
            lang: node.language().map(str::to_owned),
            selected: node.is_selected(),
            checked: toggled.filter(|_| !is_button).map(checked),
            pressed: toggled
                .filter(|_| is_button)
                .map(|toggled| toggled != Toggled::False),
            expanded: node.is_expanded(),
            busy: node.is_busy(),
            disabled: node.is_disabled(),
            required: node.is_required(),
            invalid: node.invalid().is_some(),
            secret: node.role() == Role::PasswordInput,
            multiline: node.role() == Role::MultilineTextInput,
            multiselectable: node.is_multiselectable(),
            readonly: node.is_read_only(),
            num: node.numeric_value(),
            min: node.min_numeric_value(),
            max: node.max_numeric_value(),
            step: node.numeric_value_step(),
            // AccessKit counts these two from zero, and OSC 508 from one.
            pos: position.map(|position| position + 1),
            level: node.level().map(|level| level + 1),
            size: position.and(set_size),
            rows: node.row_count(),
            cols: node.column_count(),
            row: node.row_index(),
            col: node.column_index(),
            live: node.live().map(live),
            bounds: node.bounds().map(|bounds| Bounds {
                col: bounds.x0 as u16,
                row: bounds.y0 as u16,
                cols: bounds.width() as u16,
                rows: bounds.height() as u16,
            }),
            labelled_by: keys(node.labelled_by()),
            described_by: keys(node.described_by()),
            controls: keys(node.controls()),
            active_descendant: node.active_descendant().map(key),
            ..Element::new(role, key(id))
        };
        if !node.is_disabled() {
            element.actions = ACTIONS
                .iter()
                .filter(|(action, _)| node.supports_action(*action))
                .map(|(_, name)| *name)
                .collect();
            element.custom_actions = node
                .custom_actions()
                .iter()
                .filter_map(|action| {
                    Some(CustomAction {
                        // Molerat counts from zero, and OSC 508 from one.
                        id: u16::try_from(action.id.checked_add(1)?).ok()?,
                        label: action.description.to_string(),
                    })
                })
                .collect();
        }
        Some(element)
    }
}

/// Returns the key that identifies a node in an OSC 508 tree.
fn key(id: NodeId) -> String {
    id.0.to_string()
}

/// Returns the keys of related nodes.
fn keys(ids: &[NodeId]) -> Vec<String> {
    ids.iter().copied().map(key).collect()
}

/// Converts an OSC 508 action to the AccessKit request that Molerat routes to the application.
fn action_request(action: osc508::Action) -> Option<ActionRequest> {
    let (action_kind, data) = match action.kind {
        ActionKind::Click => (Action::Click, None),
        ActionKind::Focus => (Action::Focus, None),
        ActionKind::Expand => (Action::Expand, None),
        ActionKind::Collapse => (Action::Collapse, None),
        ActionKind::Increment => (Action::Increment, None),
        ActionKind::Decrement => (Action::Decrement, None),
        ActionKind::ScrollIntoView => (Action::ScrollIntoView, None),
        ActionKind::ScrollUp => (
            Action::ScrollUp,
            Some(ActionData::ScrollUnit(ScrollUnit::Page)),
        ),
        ActionKind::ScrollDown => (
            Action::ScrollDown,
            Some(ActionData::ScrollUnit(ScrollUnit::Page)),
        ),
        ActionKind::ShowContextMenu => (Action::ShowContextMenu, None),
        ActionKind::SetValue(text) => (Action::SetValue, Some(ActionData::Value(text.into()))),
        ActionKind::SetNumber(number) => (Action::SetValue, Some(ActionData::NumericValue(number))),
        // Molerat counts from zero, and OSC 508 from one.
        ActionKind::Custom(id) => (
            Action::CustomAction,
            Some(ActionData::CustomAction(i32::from(id).checked_sub(1)?)),
        ),
        _ => return None,
    };
    Some(ActionRequest {
        action: action_kind,
        target_tree: TreeId::ROOT,
        target_node: NodeId(action.key.parse().ok()?),
        data,
    })
}

/// Converts a toggle state.
fn checked(toggled: Toggled) -> Checked {
    match toggled {
        Toggled::False => Checked::False,
        Toggled::True => Checked::True,
        Toggled::Mixed => Checked::Mixed,
    }
}

/// Converts a live-region setting.
fn live(live: Live) -> osc508::Live {
    match live {
        Live::Off => osc508::Live::Off,
        Live::Polite => osc508::Live::Polite,
        Live::Assertive => osc508::Live::Assertive,
    }
}

/// Converts a role to the closest one in OSC 508, which uses the names from ARIA.
fn role(role: Role) -> osc508::Role {
    match role {
        // The window is the terminal's, so the application is a group inside it.
        Role::Window | Role::Application | Role::Group | Role::Form | Role::Details => {
            osc508::Role::Group
        }
        Role::Region
        | Role::Main
        | Role::Navigation
        | Role::Search
        | Role::Banner
        | Role::Complementary
        | Role::ContentInfo => osc508::Role::Region,
        Role::Heading => osc508::Role::Heading,
        Role::Paragraph | Role::Blockquote => osc508::Role::Paragraph,
        Role::Label | Role::TextRun | Role::Caption | Role::Legend => osc508::Role::Text,
        Role::Splitter => osc508::Role::Separator,
        Role::Toolbar => osc508::Role::Toolbar,
        Role::Document | Role::Article => osc508::Role::Document,
        Role::Log => osc508::Role::Log,
        Role::Status => osc508::Role::Status,
        Role::Alert => osc508::Role::Alert,
        Role::Timer => osc508::Role::Timer,
        Role::Figure => osc508::Role::Figure,
        Role::Image | Role::Canvas => osc508::Role::Image,
        Role::Note | Role::Comment => osc508::Role::Note,
        Role::Code => osc508::Role::Code,
        Role::Terminal => osc508::Role::Terminal,
        Role::Button | Role::DefaultButton | Role::DisclosureTriangle => osc508::Role::Button,
        Role::Link => osc508::Role::Link,
        Role::CheckBox => osc508::Role::Checkbox,
        Role::RadioButton => osc508::Role::Radio,
        Role::RadioGroup => osc508::Role::RadioGroup,
        Role::Switch => osc508::Role::Switch,
        Role::TextInput
        | Role::MultilineTextInput
        | Role::PasswordInput
        | Role::EmailInput
        | Role::NumberInput
        | Role::PhoneNumberInput
        | Role::UrlInput
        | Role::DateInput
        | Role::DateTimeInput
        | Role::WeekInput
        | Role::MonthInput
        | Role::TimeInput => osc508::Role::Textbox,
        Role::SearchInput => osc508::Role::Searchbox,
        Role::ComboBox | Role::EditableComboBox => osc508::Role::Combobox,
        Role::Slider => osc508::Role::Slider,
        Role::SpinButton => osc508::Role::SpinButton,
        Role::ProgressIndicator => osc508::Role::ProgressBar,
        Role::Meter => osc508::Role::Meter,
        Role::ScrollBar => osc508::Role::Scrollbar,
        Role::List | Role::DescriptionList => osc508::Role::List,
        Role::ListItem => osc508::Role::ListItem,
        Role::ListBox | Role::MenuListPopup => osc508::Role::Listbox,
        Role::ListBoxOption | Role::MenuListOption => osc508::Role::Option,
        Role::Menu => osc508::Role::Menu,
        Role::MenuBar => osc508::Role::MenuBar,
        Role::MenuItem => osc508::Role::MenuItem,
        Role::MenuItemCheckBox => osc508::Role::MenuItemCheckbox,
        Role::MenuItemRadio => osc508::Role::MenuItemRadio,
        Role::TabList => osc508::Role::TabList,
        Role::Tab => osc508::Role::Tab,
        Role::TabPanel => osc508::Role::TabPanel,
        Role::Tree => osc508::Role::Tree,
        Role::TreeItem => osc508::Role::TreeItem,
        Role::Table => osc508::Role::Table,
        Role::Grid | Role::TreeGrid | Role::ListGrid => osc508::Role::Grid,
        Role::Row => osc508::Role::Row,
        Role::RowGroup => osc508::Role::RowGroup,
        Role::Cell => osc508::Role::Cell,
        Role::GridCell => osc508::Role::GridCell,
        Role::ColumnHeader => osc508::Role::ColumnHeader,
        Role::RowHeader => osc508::Role::RowHeader,
        Role::Dialog => osc508::Role::Dialog,
        Role::AlertDialog => osc508::Role::AlertDialog,
        Role::Tooltip => osc508::Role::Tooltip,
        _ => osc508::Role::Generic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Molerat, Ui};
    use accesskit::Rect;

    /// Publishes a tree and returns the handle with the tree the terminal would receive.
    fn publish<M>(build: impl FnOnce(&mut Ui<'_, M>)) -> (Molerat<M>, Tree) {
        let mut molerat = Molerat::new("Kitchen");
        molerat.publish(build);
        let Some(tree) = molerat
            .last_update()
            .and_then(|update| Nodes::default().apply(update))
        else {
            panic!("a tree should have been published");
        };
        (molerat, tree)
    }

    /// Sends an action to an element the way a terminal would.
    fn act<M>(molerat: &mut Molerat<M>, element: &Element, kind: ActionKind) -> Vec<M> {
        if let Some(request) = action_request(osc508::Action::new(&element.key, kind)) {
            molerat.handle_action(request);
        }
        molerat.messages().collect()
    }

    #[test]
    fn converts_structure_and_state() {
        let (_, tree) = publish::<()>(|ui| {
            ui.checkbox("salt", "Salt", true);
            ui.button("mute", "Mute").toggled(true);
            ui.progress("oven", "Oven", 90.0, 0.0, 180.0);
            ui.status("status", "Preheating")
                .with_accesskit(|node| node.set_bounds(Rect::new(1.0, 2.0, 11.0, 3.0)));
            ui.node("pin", Role::PasswordInput).value("1234");
        });

        assert_eq!(tree.root.role, osc508::Role::Group);
        assert_eq!(tree.root.label.as_deref(), Some("Kitchen"));
        assert_eq!(tree.focus, tree.root.key);
        let [salt, mute, oven, status, pin] = &tree.root.children[..] else {
            panic!("every node should have been converted");
        };
        assert_eq!(salt.checked, Some(Checked::True));
        assert_eq!((mute.pressed, mute.checked), (Some(true), None));
        assert_eq!(
            (oven.num, oven.min, oven.max),
            (Some(90.0), Some(0.0), Some(180.0))
        );
        assert_eq!(status.live, Some(osc508::Live::Polite));
        let bounds = Bounds {
            col: 1,
            row: 2,
            cols: 10,
            rows: 1,
        };
        assert_eq!(status.bounds, Some(bounds));
        assert!(pin.secret);
    }

    #[test]
    fn counts_positions_from_one_and_puts_the_size_on_each_item() {
        let (_, tree) = publish::<()>(|ui| {
            ui.list_box("recipes", "Recipes", |ui| {
                ui.list_box_option("first", "Ratatouille");
                ui.list_box_option("second", "Confit byaldi").focused(true);
            });
            ui.list_box("visible", "Visible part of a longer list", |ui| {
                ui.list_box_option("tenth", "Soup")
                    .with_accesskit(|node| node.set_position_in_set(9));
            })
            .with_accesskit(|node| node.set_size_of_set(50));
        });

        let [recipes, visible] = &tree.root.children[..] else {
            panic!("both lists should have been converted");
        };
        let positions = |list: &Element| {
            let items = list.children.iter();
            items.map(|item| (item.pos, item.size)).collect::<Vec<_>>()
        };
        assert_eq!(positions(recipes), [(Some(1), Some(2)), (Some(2), Some(2))]);
        assert_eq!(positions(visible), [(Some(10), Some(50))]);
        assert_eq!(recipes.size, None);
        assert_eq!(tree.focus, recipes.children[1].key);
    }

    #[test]
    fn leaves_out_hidden_nodes_and_actions_of_disabled_ones() {
        let (_, tree) = publish(|ui| {
            ui.group("advanced", "Advanced", |ui| {
                ui.text("secret", "Secret");
            })
            .hidden(true);
            ui.button("serve", "Serve")
                .disabled(true)
                .on_click(|| ())
                .custom_action("garnish", "Garnish", || ());
        });

        let [serve] = &tree.root.children[..] else {
            panic!("only the button should be exposed");
        };
        assert!(serve.disabled);
        assert!(serve.actions.is_empty());
        assert!(serve.custom_actions.is_empty());
    }

    #[test]
    fn routes_actions_to_application_messages() {
        #[derive(Debug, PartialEq)]
        enum Message {
            Serve,
            Filter(Option<ActionData>),
            Reset,
        }

        let (mut molerat, tree) = publish(|ui| {
            ui.button("serve", "Serve").on_click(|| Message::Serve);
            ui.text_input("filter", "Filter", "")
                .on_action(Action::SetValue, |request| {
                    Message::Filter(request.data.clone())
                });
            ui.command("reset", "Reset", || Message::Reset);
        });
        let [serve, filter] = &tree.root.children[..] else {
            panic!("both controls should have been converted");
        };
        assert_eq!(serve.actions, [ActionName::Click]);
        assert_eq!(filter.actions, [ActionName::SetValue]);
        let [reset] = &tree.root.custom_actions[..] else {
            panic!("the command should be on the root");
        };
        assert_eq!((reset.id, reset.label.as_str()), (1, "Reset"));

        assert_eq!(
            act(&mut molerat, serve, ActionKind::Click),
            [Message::Serve]
        );
        assert_eq!(
            act(&mut molerat, filter, ActionKind::SetValue("egg".into())),
            [Message::Filter(Some(ActionData::Value("egg".into())))]
        );
        assert_eq!(
            act(&mut molerat, filter, ActionKind::SetNumber(3.0)),
            [Message::Filter(Some(ActionData::NumericValue(3.0)))]
        );
        assert_eq!(
            act(&mut molerat, &tree.root, ActionKind::Custom(reset.id)),
            [Message::Reset]
        );
    }

    #[test]
    fn applies_partial_updates_and_forgets_removed_nodes() {
        let (molerat, _) = publish::<()>(|ui| {
            ui.group("steps", "Steps", |ui| {
                ui.text("chop", "Chop");
                ui.text("fry", "Fry");
            });
        });
        let Some(update) = molerat.last_update() else {
            panic!("a tree should have been published");
        };
        let mut nodes = Nodes::default();
        nodes.apply(update);

        let (steps_id, mut steps) = update.nodes[1].clone();
        let chop_id = steps.children()[0];
        steps.set_children([chop_id]);
        let tree = nodes.apply(&TreeUpdate {
            nodes: vec![(steps_id, steps)],
            tree: None,
            tree_id: TreeId::ROOT,
            focus: chop_id,
        });

        let Some(tree) = tree else {
            panic!("the rest of the tree should have been kept");
        };
        assert_eq!(tree.focus, key(chop_id));
        assert_eq!(tree.root.children[0].children.len(), 1);
        assert_eq!(nodes.nodes.len(), 3);
    }
}
