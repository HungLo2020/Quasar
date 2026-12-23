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
use crate::{Layer, TextMeasure, Ui, UiResult};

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
    /// The name of an icon left of the label ([`crate::Icon`]). A checked
    /// item shows its tick there instead.
    pub icon: Option<String>,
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
            icon: None,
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

    pub fn icon(mut self, name: impl Into<String>) -> Self {
        self.icon = Some(name.into());
        self
    }

    pub fn separated(mut self) -> Self {
        self.separator = true;
        self
    }

    /// The item as one line (what screen readers hear).
    fn text(&self) -> String {
        let tick = match self.checked {
            Some(true) => "✓ ",
            Some(false) | None => "",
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

fn popup_panel(ui: &mut Ui, at: Vec2, size: Vec2) -> UiResult<NodeId> {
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
    let mut item = LayoutItem::size(Length::Fixed(size.x), Length::Fixed(size.y));
    item.offset = at;
    let panel = ui.add_child(
        catcher,
        Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Vertical,
                gap: 0.0,
            },
            padding: Edges::all(POPUP_EDGE),
            clip: true,
            scrollable: false,
        },
        item,
    )?;
    let theme = ui.theme().clone();
    ui.set_style(
        panel,
        Some(
            crate::NodeStyle::filled(theme.panel_alt)
                .with_border(1.0, theme.button_hover)
                .with_radius(5.0),
        ),
    )?;
    Ok(panel)
}

/// Space around the items of a popup.
const POPUP_EDGE: f32 = 5.0;
/// Height of a separator line's row.
const SEPARATOR: f32 = 9.0;
/// Room for the check mark left of an item's label.
const CHECK_ROOM: f32 = 26.0;

fn add_items(ui: &mut Ui, panel: NodeId, items: &[MenuItem], row: f32) -> UiResult<()> {
    let theme = ui.theme().clone();
    let absolute = || Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: false,
        scrollable: false,
    };
    for (i, item) in items.iter().enumerate() {
        if item.separator {
            let gap = ui.add_child(
                panel,
                absolute(),
                LayoutItem::size(Length::Fill, Length::Fixed(SEPARATOR)),
            )?;
            ui.set_style(gap, Some(crate::NodeStyle::transparent()))?;
            let line = ui.add_child(
                gap,
                absolute(),
                LayoutItem::size(Length::Fill, Length::Fixed(1.0))
                    .with_anchor(crate::Anchor::Center),
            )?;
            ui.set_style(line, Some(crate::NodeStyle::filled(theme.button_hover)))?;
        }
        // A row: a flat button (click and hover) under the check mark,
        // the label on the left and the shortcut on the right.
        let row_node = ui.add_child(
            panel,
            absolute(),
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        )?;
        ui.set_style(row_node, Some(crate::NodeStyle::transparent()))?;
        let node = ui.add_child(
            row_node,
            Widget::Button {
                text: UiText::literal(item.text()),
                action: Some(ActionId::new(MENU_ACTION_BASE | i as u64)),
            },
            LayoutItem::fill(),
        )?;
        ui.set_style(node, Some(crate::NodeStyle::transparent().with_radius(3.0)))?;
        ui.set_colors(
            node,
            Some(crate::WidgetColors {
                // The button's own text is for screen readers only.
                text: Some(crate::Color::TRANSPARENT),
                background: Some(crate::Color::TRANSPARENT),
                hover: Some(theme.selection),
                active: Some(theme.button_active),
                ..Default::default()
            }),
        )?;
        if !item.enabled {
            ui.set_enabled(node, false)?;
        }
        let text = if item.enabled {
            theme.text
        } else {
            theme.disabled
        };
        if let Some(name) = item.icon.as_ref().filter(|_| item.checked != Some(true)) {
            let icon = ui.add_child(
                row_node,
                Widget::label(UiText::literal(""), crate::TextStyle::Body),
                LayoutItem::anchored(crate::Anchor::Left).with_offset(Vec2::new(5.0, 0.0)),
            )?;
            ui.set_icon(icon, Some(crate::Icon::new(name.as_str()).tinted(text)))?;
        }
        let mut label = |content: String, item: LayoutItem, color: crate::Color| -> UiResult<()> {
            let l = ui.add_child(
                row_node,
                Widget::label(UiText::literal(content), crate::TextStyle::Body),
                item,
            )?;
            ui.set_text_color(l, Some(color))
        };
        if item.checked == Some(true) {
            label(
                "✓".into(),
                LayoutItem::anchored(crate::Anchor::Left).with_offset(Vec2::new(8.0, 0.0)),
                theme.accent,
            )?;
        }
        label(
            item.label.clone(),
            LayoutItem::anchored(crate::Anchor::Left).with_offset(Vec2::new(CHECK_ROOM, 0.0)),
            text,
        )?;
        if let Some(keys) = &item.shortcut {
            label(
                keys.clone(),
                LayoutItem::anchored(crate::Anchor::Right).with_offset(Vec2::new(-10.0, 0.0)),
                theme.dim_text,
            )?;
        }
    }
    Ok(())
}

fn popup_size(ui: &Ui, items: &[MenuItem], row: f32, measure: &dyn TextMeasure) -> Vec2 {
    let width = |text: &str| text_width(ui, text, measure);
    let label = items.iter().map(|i| width(&i.label)).fold(60.0, f32::max);
    let keys = items.iter().filter_map(|i| i.shortcut.as_deref());
    let keys = keys.map(width).fold(0.0, f32::max);
    let gap = if keys > 0.0 { 48.0 } else { 24.0 };
    let separators = items.iter().filter(|i| i.separator).count();
    Vec2::new(
        label + keys + CHECK_ROOM + gap,
        items.len() as f32 * row + separators as f32 * SEPARATOR + POPUP_EDGE * 2.0,
    )
}

fn text_width(ui: &Ui, text: &str, measure: &dyn TextMeasure) -> f32 {
    let size = ui.theme().font_size;
    measure.measure_style(text, crate::TextStyle::Body, size).x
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
    /// placed under it); pass `None` on the first build. `measure` is the
    /// one the `ui` is laid out with.
    pub fn build(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        row: f32,
        measure: &dyn TextMeasure,
        title_rect: Option<&dyn Fn(NodeId) -> Option<Rect>>,
    ) -> UiResult<()> {
        let old = std::mem::take(&mut self.titles);
        for (i, menu) in self.menus.iter().enumerate() {
            let width = text_width(ui, &menu.title, measure) + 20.0;
            let node = ui.add_child(
                parent,
                Widget::Button {
                    text: UiText::literal(menu.title.clone()),
                    action: Some(ActionId::new(MENU_ACTION_BASE | TITLE_BIT | i as u64)),
                },
                LayoutItem::size(Length::Fixed(width), Length::Fixed(row - 4.0))
                    .with_align(crate::Align::Center),
            )?;
            // Flat titles: only the hovered or open one is tinted.
            let theme = ui.theme().clone();
            ui.set_style(node, Some(crate::NodeStyle::transparent().with_radius(4.0)))?;
            let open = self.open == Some(i);
            ui.set_colors(
                node,
                Some(crate::WidgetColors {
                    background: Some(if open {
                        theme.selection
                    } else {
                        crate::Color::TRANSPARENT
                    }),
                    hover: Some(theme.button_hover),
                    active: Some(theme.selection),
                    ..Default::default()
                }),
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
            let size = popup_size(ui, &menu.items, row, measure);
            let panel = popup_panel(ui, at, size)?;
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

/// A popup menu at a point (right-click menus) or beside a button.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenu {
    pub items: Vec<MenuItem>,
    /// It opens below this, or above where there is no room below.
    pub beside: Rect,
}

impl ContextMenu {
    pub fn new(items: Vec<MenuItem>, at: Vec2) -> Self {
        Self::beside(items, Rect::new(at.x, at.y, 0.0, 0.0))
    }

    pub fn beside(items: Vec<MenuItem>, beside: Rect) -> Self {
        Self { items, beside }
    }

    /// Adds the popup as a modal overlay root, kept inside `window` (in
    /// logical units). `measure` is the one the `ui` is laid out with.
    pub fn build(
        &self,
        ui: &mut Ui,
        row: f32,
        window: Rect,
        measure: &dyn TextMeasure,
    ) -> UiResult<()> {
        let size = popup_size(ui, &self.items, row, measure);
        let below = self.beside.bottom();
        let y = if below + size.y <= window.bottom() {
            below
        } else {
            (self.beside.y - size.y).max(window.y)
        };
        let x = self.beside.x.min(window.right() - size.x).max(window.x);
        let panel = popup_panel(ui, Vec2::new(x, y), size)?;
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
        bar.build(&mut ui, root, 22.0, &crate::MonospaceMeasure, None)
            .unwrap();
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

    /// A choice that is not to be had is greyed, and written once.
    #[test]
    fn a_disabled_item_is_written_once() {
        let mut bar = bar();
        bar.open = Some(1);
        let ui = build(&mut bar);
        let paint = ui.paint_list(&crate::MonospaceMeasure);
        let undo = paint.iter().filter(|c| match c {
            crate::PaintCommand::Text { text, color, .. } => text == "Undo" && color.a > 0,
            _ => false,
        });
        assert_eq!(undo.count(), 1);
    }

    #[test]
    fn a_context_menu_stays_in_the_window_and_fits_its_text() {
        let window = Rect::new(0.0, 0.0, 800.0, 600.0);
        let measure = &crate::MonospaceMeasure;
        let long = "A label with many letters";
        let items = vec![
            MenuItem::new("Cut", "cut").shortcut("Ctrl+X"),
            MenuItem::new(long, "x").separated(),
        ];
        let popup = |theme: Theme, beside: Rect| {
            let mut ui = Ui::new(theme);
            let menu = ContextMenu::beside(items.clone(), beside);
            menu.build(&mut ui, 24.0, window, measure).unwrap();
            ui.layout(window, 1.0, Edges::ZERO, measure);
            let mut nodes = ui.layout_entries().iter();
            let popup = |e: &&crate::LayoutEntry| {
                matches!(
                    &ui.node(e.id).unwrap().widget,
                    Widget::Panel { clip: true, .. }
                )
            };
            nodes.find(popup).unwrap().rect
        };
        let theme = Theme::modern();
        let at = |x, y| Rect::new(x, y, 0.0, 0.0);
        let open = popup(theme.clone(), at(100.0, 100.0));
        assert_eq!((open.x, open.y), (100.0, 100.0));
        let corner = popup(theme.clone(), at(790.0, 590.0));
        assert_eq!((corner.right(), corner.bottom()), (800.0, 590.0));
        let button = popup(theme.clone(), Rect::new(10.0, 560.0, 50.0, 20.0));
        assert_eq!((button.x, button.bottom()), (10.0, 560.0));
        let mut large = theme;
        large.font_size *= 2.0;
        let text = measure.measure(&format!("{long}Ctrl+X"), large.font_size).x;
        assert!(popup(large, at(0.0, 0.0)).width > text);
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
