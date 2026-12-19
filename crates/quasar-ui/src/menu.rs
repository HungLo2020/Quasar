//! Menu bars and context menus.
//!
//! A [`MenuBar`] holds menus of [`MenuItem`]s, each naming a `command`
//! string the host acts on (an editor uses its action names, so a menu
//! click and a script line are the same thing). [`MenuBar::build`] adds
//! the bar's buttons to a parent node and, while a menu is open, its popup
//! as a modal overlay root; [`ContextMenu::build`] adds a popup at a point.
//! `handle` turns the frame's events into [`MenuEvent`]s. Menus change
//! which nodes exist, so the host rebuilds its UI after an event (as
//! retained `quasar-ui` trees are rebuilt when their content changes).
use crate::math::{Edges, Rect, Vec2};
use crate::widget::*;
use crate::{Layer, Ui, UiResult};

/// One menu entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    /// What the host does when it is chosen.
    pub command: String,
    /// Shown right-aligned, for example `Ctrl+S`.
    pub shortcut: Option<String>,
    pub enabled: bool,
    /// A tick mark for toggles.
    pub checked: Option<bool>,
    /// Draw a divider above this item.
    pub separator: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            command: command.into(),
            shortcut: None,
            enabled: true,
            checked: None,
            separator: false,
        }
    }

    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn separated(mut self) -> Self {
        self.separator = true;
        self
    }

    fn text(&self) -> String {
        let tick = match self.checked {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };
        match &self.shortcut {
            Some(s) => format!("{tick}{}    {s}", self.label),
            None => format!("{tick}{}", self.label),
        }
    }
}

/// A titled list of items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub title: String,
    pub items: Vec<MenuItem>,
}

impl Menu {
    pub fn new(title: impl Into<String>, items: Vec<MenuItem>) -> Self {
        Self {
            title: title.into(),
            items,
        }
    }
}

/// What a menu did this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEvent {
    /// An item was chosen; the menu closed.
    Chosen(String),
    /// A menu opened (by index), or another one replaced it.
    Opened(usize),
    /// The open menu closed without a choice.
    Closed,
}

/// Action IDs used by menu buttons start here.
pub const MENU_ACTION_BASE: u64 = 0x4D45_4E55_0000_0000; // "MENU"
const TITLE_BIT: u64 = 0x8000;
const CLOSE: u64 = 0x7FFF;

fn popup_panel(
    ui: &mut Ui,
    at: Vec2,
    width: f32,
    items: &[MenuItem],
    row: f32,
) -> UiResult<NodeId> {
    let height = items.len() as f32 * (row + 2.0)
        + items.iter().filter(|i| i.separator).count() as f32 * 6.0
        + 8.0;
    // A transparent full-screen catcher closes the menu on an outside click.
    let catcher = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Overlay,
        true,
    );
    let close = ui.add_child(
        catcher,
        Widget::Button {
            text: UiText::literal(""),
            action: Some(ActionId::new(MENU_ACTION_BASE | CLOSE)),
        },
        LayoutItem::fill(),
    )?;
    ui.set_style(catcher, Some(crate::NodeStyle::transparent()))?;
    // The catcher is a button only to take the click: it must not paint
    // over the window behind the menu.
    let clear = crate::Color::TRANSPARENT;
    ui.set_colors(
        close,
        Some(crate::WidgetColors {
            background: Some(clear),
            hover: Some(clear),
            active: Some(clear),
            ..Default::default()
        }),
    )?;
    let mut item = LayoutItem::size(Length::Fixed(width), Length::Fixed(height));
    item.offset = at;
    let panel = ui.add_child(
        catcher,
        Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Vertical,
                gap: 2.0,
            },
            padding: Edges::all(4.0),
            clip: true,
            scrollable: false,
        },
        item,
    )?;
    Ok(panel)
}

fn add_items(ui: &mut Ui, panel: NodeId, items: &[MenuItem], row: f32) -> UiResult<()> {
    for (i, item) in items.iter().enumerate() {
        if item.separator {
            ui.add_child(
                panel,
                Widget::Spacer,
                LayoutItem::size(Length::Fill, Length::Fixed(4.0)),
            )?;
        }
        let node = ui.add_child(
            panel,
            Widget::Button {
                text: UiText::literal(item.text()),
                action: Some(ActionId::new(MENU_ACTION_BASE | i as u64)),
            },
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        )?;
        if !item.enabled {
            ui.set_enabled(node, false)?;
        }
    }
    Ok(())
}

fn popup_width(items: &[MenuItem]) -> f32 {
    items
        .iter()
        .map(|i| i.text().chars().count())
        .max()
        .unwrap_or(8) as f32
        * 7.0
        + 32.0
}

/// A menu bar (see the module docs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuBar {
    pub menus: Vec<Menu>,
    /// The open menu.
    pub open: Option<usize>,
    titles: Vec<NodeId>,
}

impl MenuBar {
    pub fn new(menus: Vec<Menu>) -> Self {
        Self {
            menus,
            open: None,
            titles: Vec::new(),
        }
    }

    /// Adds the title buttons to `parent` (a horizontal stack) and, when a
    /// menu is open, its popup below its title. `title_rect` gives the
    /// laid-out rectangle of a title from the previous build (the popup is
    /// placed under it); pass `None` on the first build.
    pub fn build(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        row: f32,
        title_rect: Option<&dyn Fn(NodeId) -> Option<Rect>>,
    ) -> UiResult<()> {
        let old = std::mem::take(&mut self.titles);
        for (i, menu) in self.menus.iter().enumerate() {
            let width = menu.title.chars().count() as f32 * 7.0 + 20.0;
            let node = ui.add_child(
                parent,
                Widget::Button {
                    text: UiText::literal(menu.title.clone()),
                    action: Some(ActionId::new(MENU_ACTION_BASE | TITLE_BIT | i as u64)),
                },
                LayoutItem::size(Length::Fixed(width), Length::Fixed(row)),
            )?;
            self.titles.push(node);
        }
        if let Some(i) = self.open
            && let Some(menu) = self.menus.get(i)
        {
            let at = old
                .get(i)
                .and_then(|n| title_rect.and_then(|f| f(*n)))
                .map(|r| Vec2::new(r.x, r.y + r.height))
                .unwrap_or_else(|| Vec2::new(i as f32 * 60.0, row));
            let panel = popup_panel(ui, at, popup_width(&menu.items), &menu.items, row)?;
            add_items(ui, panel, &menu.items, row)?;
        }
        Ok(())
    }

    /// The title button nodes of the last build.
    pub fn title_nodes(&self) -> &[NodeId] {
        &self.titles
    }

    /// Turns an event into a menu event and updates `open`.
    pub fn handle(&mut self, event: &UiEvent) -> Option<MenuEvent> {
        let UiEvent::Pressed(ActionId(id)) = event else {
            return None;
        };
        if id & 0xFFFF_FFFF_0000_0000 != MENU_ACTION_BASE {
            return None;
        }
        let low = id & 0xFFFF;
        if low == CLOSE {
            self.open = None;
            return Some(MenuEvent::Closed);
        }
        if low & TITLE_BIT != 0 {
            let i = (low & !TITLE_BIT) as usize;
            if self.open == Some(i) {
                self.open = None;
                return Some(MenuEvent::Closed);
            }
            self.open = Some(i);
            return Some(MenuEvent::Opened(i));
        }
        let menu = self.menus.get(self.open?)?;
        let item = menu.items.get(low as usize)?.clone();
        self.open = None;
        item.enabled.then_some(MenuEvent::Chosen(item.command))
    }
}

/// A popup menu at a point (right-click menus).
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenu {
    pub items: Vec<MenuItem>,
    pub at: Vec2,
}

impl ContextMenu {
    pub fn new(items: Vec<MenuItem>, at: Vec2) -> Self {
        Self { items, at }
    }

    /// Adds the popup as a modal overlay root.
    pub fn build(&self, ui: &mut Ui, row: f32) -> UiResult<()> {
        let panel = popup_panel(ui, self.at, popup_width(&self.items), &self.items, row)?;
        add_items(ui, panel, &self.items, row)
    }

    /// `Chosen` or `Closed` for this frame's event; the host drops the menu
    /// after either.
    pub fn handle(&self, event: &UiEvent) -> Option<MenuEvent> {
        let UiEvent::Pressed(ActionId(id)) = event else {
            return None;
        };
        if id & 0xFFFF_FFFF_0000_0000 != MENU_ACTION_BASE {
            return None;
        }
        let low = id & 0xFFFF;
        if low == CLOSE {
            return Some(MenuEvent::Closed);
        }
        let item = self.items.get(low as usize)?;
        Some(if item.enabled {
            MenuEvent::Chosen(item.command.clone())
        } else {
            MenuEvent::Closed
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Theme, UiInput};

    fn bar() -> MenuBar {
        MenuBar::new(vec![
            Menu::new(
                "File",
                vec![
                    MenuItem::new("Save", "scene.save").shortcut("Ctrl+S"),
                    MenuItem::new("Quit", "quit").separated(),
                ],
            ),
            Menu::new("Edit", vec![MenuItem::new("Undo", "undo").enabled(false)]),
        ])
    }

    fn build(bar: &mut MenuBar) -> Ui {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(
            Widget::Panel {
                layout: PanelLayout::Stack {
                    direction: StackDirection::Horizontal,
                    gap: 0.0,
                },
                padding: Edges::ZERO,
                clip: false,
                scrollable: false,
            },
            LayoutItem::size(Length::Fill, Length::Fixed(24.0)),
            Layer::Normal,
            false,
        );
        bar.build(&mut ui, root, 22.0, None).unwrap();
        ui.layout(
            Rect::new(0.0, 0.0, 800.0, 600.0),
            1.0,
            Edges::ZERO,
            &crate::MonospaceMeasure,
        );
        ui
    }

    fn click(ui: &mut Ui, at: Vec2) -> Vec<UiEvent> {
        let m = crate::MonospaceMeasure;
        let r = Rect::new(0.0, 0.0, 800.0, 600.0);
        ui.update(
            &UiInput {
                pointer: Some(at),
                ..Default::default()
            },
            r,
            1.0,
            Edges::ZERO,
            &m,
            0.0,
        );
        ui.update(
            &UiInput {
                pointer: Some(at),
                primary_down: true,
                primary_pressed: true,
                ..Default::default()
            },
            r,
            1.0,
            Edges::ZERO,
            &m,
            0.0,
        );
        ui.update(
            &UiInput {
                pointer: Some(at),
                primary_released: true,
                ..Default::default()
            },
            r,
            1.0,
            Edges::ZERO,
            &m,
            0.0,
        )
        .events
    }

    fn centre(ui: &Ui, id: NodeId) -> Vec2 {
        let r = ui
            .layout_entries()
            .iter()
            .find(|e| e.id == id)
            .unwrap()
            .rect;
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    #[test]
    fn open_choose_and_close_by_clicking() {
        let mut bar = bar();
        let mut ui = build(&mut bar);
        let file = bar.title_nodes()[0];
        let at = centre(&ui, file);
        let events = click(&mut ui, at);
        let opened: Vec<_> = events.iter().filter_map(|e| bar.handle(e)).collect();
        assert_eq!(opened, [MenuEvent::Opened(0)]);
        let mut ui = build(&mut bar);
        // The popup's first item sits under the title.
        let save = ui
            .layout_entries()
            .iter()
            .find(|e| matches!(&ui.node(e.id).unwrap().widget, Widget::Button { text, .. } if text.fallback.starts_with("Save")))
            .map(|e| e.id)
            .unwrap();
        let at = centre(&ui, save);
        let events = click(&mut ui, at);
        let chosen: Vec<_> = events.iter().filter_map(|e| bar.handle(e)).collect();
        assert_eq!(chosen, [MenuEvent::Chosen("scene.save".into())]);
        assert_eq!(bar.open, None);
        // Disabled items do nothing; an outside click closes.
        bar.open = Some(1);
        let mut ui = build(&mut bar);
        let events = click(&mut ui, Vec2::new(700.0, 500.0));
        let closed: Vec<_> = events.iter().filter_map(|e| bar.handle(e)).collect();
        assert_eq!(closed, [MenuEvent::Closed]);
    }

    /// The click catcher behind an open menu is invisible: only the popup
    /// paints, so the window stays visible around it (also when hovered).
    #[test]
    fn an_open_menu_paints_only_its_popup() {
        let mut bar = bar();
        bar.open = Some(0);
        let mut ui = build(&mut bar);
        // Hover the catcher, well away from the popup.
        let _ = click(&mut ui, Vec2::new(700.0, 500.0));
        bar.open = Some(0);
        let mut ui = build(&mut bar);
        let _ = ui.update(
            &UiInput {
                pointer: Some(Vec2::new(700.0, 500.0)),
                ..Default::default()
            },
            Rect::new(0.0, 0.0, 800.0, 600.0),
            1.0,
            Edges::ZERO,
            &crate::MonospaceMeasure,
            0.0,
        );
        let mut paint = Vec::new();
        ui.paint(&crate::MonospaceMeasure, &mut paint);
        let big = paint.iter().any(|c| match c {
            crate::PaintCommand::Rect { rect, color } => {
                color.a > 0 && rect.width >= 400.0 && rect.height >= 300.0
            }
            _ => false,
        });
        assert!(!big, "something paints over the whole window: {paint:?}");
    }

    #[test]
    fn context_menu_reports_choices() {
        let menu = ContextMenu::new(
            vec![
                MenuItem::new("Delete", "node.delete"),
                MenuItem::new("Nope", "x").enabled(false),
            ],
            Vec2::new(100.0, 100.0),
        );
        assert_eq!(
            menu.handle(&UiEvent::Pressed(ActionId::new(MENU_ACTION_BASE))),
            Some(MenuEvent::Chosen("node.delete".into()))
        );
        assert_eq!(
            menu.handle(&UiEvent::Pressed(ActionId::new(MENU_ACTION_BASE | 1))),
            Some(MenuEvent::Closed)
        );
        assert_eq!(menu.handle(&UiEvent::Pressed(ActionId::new(3))), None);
    }
}
