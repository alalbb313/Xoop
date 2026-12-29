//! Settings are declared as a tree each frame. Taffy resolves the original
//! block/flex sizing, including nested scrolling and anchored popups. CPUI
//! measures the text, presents the widgets and runs the window event loop.
mod bitmap;
mod color;
mod events;
mod geometry;
mod layout;
#[cfg(target_os = "macos")]
mod mac_text;
mod style;

use super::{App, Window};
pub(crate) use bitmap::*;
pub(crate) use color::*;
pub(crate) use cpui::FontWeight;
pub(crate) use events::*;
pub(crate) use geometry::*;
use std::{collections::HashMap, sync::Arc};
pub(crate) use style::*;

pub type SharedString = String;
pub type AnyElement = Div;
pub type Img = Div;
pub type Stateful<T> = T;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum ElementId {
    Name(String),
    Index(usize),
    Row(&'static str, usize),
}
impl From<String> for ElementId {
    fn from(v: String) -> Self {
        Self::Name(v)
    }
}
impl From<&str> for ElementId {
    fn from(v: &str) -> Self {
        Self::Name(v.to_owned())
    }
}
impl From<usize> for ElementId {
    fn from(v: usize) -> Self {
        Self::Index(v)
    }
}
impl From<(&'static str, usize)> for ElementId {
    fn from((name, i): (&'static str, usize)) -> Self {
        Self::Row(name, i)
    }
}

pub trait IntoElement {
    fn into_any_element(self) -> Div;
}

impl IntoElement for Div {
    fn into_any_element(self) -> Div {
        self
    }
}
impl IntoElement for String {
    fn into_any_element(self) -> Div {
        Div {
            content: Content::Text(self),
            ..div()
        }
    }
}
impl IntoElement for &str {
    fn into_any_element(self) -> Div {
        self.to_owned().into_any_element()
    }
}
impl IntoElement for &String {
    fn into_any_element(self) -> Div {
        self.as_str().into_any_element()
    }
}

type Widget = Box<dyn FnOnce(&mut cpui::Ui<'_>, Bounds)>;
#[derive(Default)]
enum Content {
    #[default]
    Empty,
    Text(String),
    Image(Arc<Image>),
    Widget(Widget),
}

#[derive(Default)]
pub struct Div {
    children: Vec<Div>,
    content: Content,
    id: Option<ElementId>,
    node: Option<taffy::NodeId>,
    layout: taffy::Style,
    visual: cpui::Style,
    text: TextStyle,
    bg: Option<Background>,
    border: Option<Rgba>,
    edges: taffy::Rect<f32>,
    hover: Option<Hover>,
    group: Option<&'static str>,
    group_hover: Option<(&'static str, Hover)>,
    cursor: Option<cpui::CursorIcon>,
    occlude: bool,
    hot: std::cell::Cell<bool>,
    priority: u8,
    scroll: Option<ScrollHandle>,
    bounds: Bounds,
    clip: Bounds,
    events: Events,
}

pub fn div() -> Div {
    Div {
        layout: taffy::Style {
            display: taffy::Display::Block,
            ..Default::default()
        },
        ..Div::default()
    }
}

pub fn deferred(d: Div) -> Div {
    d.with_priority(1)
}
pub fn img(image: Arc<Image>) -> Img {
    Div {
        content: Content::Image(image),
        ..div()
    }
}
pub fn widget(draw: impl FnOnce(&mut cpui::Ui<'_>, Bounds) + 'static) -> Div {
    Div {
        content: Content::Widget(Box::new(draw)),
        ..div()
    }
}
pub fn paint(draw: impl FnOnce(&mut cpui::Painter<'_>, Bounds) + 'static) -> Div {
    widget(move |ui, b| {
        ui.canvas(b.size.width, b.size.height).paint(|p| draw(p, b));
    })
}

impl Div {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }
    pub fn children<T: IntoElement>(mut self, children: impl IntoIterator<Item = T>) -> Self {
        self.children
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }
    pub fn when(self, enabled: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if enabled { f(self) } else { self }
    }
    pub fn when_some<T>(self, value: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match value {
            Some(v) => f(self, v),
            None => self,
        }
    }
    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }
    pub fn group(mut self, name: &'static str) -> Self {
        self.group = Some(name);
        self
    }
    pub fn group_hover(mut self, name: &'static str, f: impl FnOnce(Hover) -> Hover) -> Self {
        self.group_hover = Some((name, f(Hover::default())));
        self
    }
    pub fn hover(mut self, f: impl FnOnce(Hover) -> Hover) -> Self {
        self.hover = Some(f(Hover::default()));
        self
    }
    pub fn occlude(mut self) -> Self {
        self.occlude = true;
        self
    }
    pub fn block_mouse_except_scroll(self) -> Self {
        self.occlude()
    }
    pub fn track_scroll(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }
    fn is_hovered(&self, point: Point) -> bool {
        self.bounds.contains(point) && self.clip.contains(point)
    }
}

#[derive(Default)]
pub struct Surface {
    events: EventState,
    scrolls: HashMap<ElementId, ScrollHandle>,
    #[cfg(test)]
    visible_centers: HashMap<ElementId, Point>,
}

#[cfg(test)]
impl Surface {
    // Retain only coordinates, not the frame's widgets or event handlers.
    fn measure_controls(&mut self, node: &Div) {
        if let Some(id) = &node.id {
            let bounds = node.bounds.intersect(node.clip);
            if bounds.size.width > 0. && bounds.size.height > 0. {
                self.visible_centers.insert(id.clone(), bounds.center());
            }
        }
        for child in &node.children {
            self.measure_controls(child);
        }
    }

    pub(super) fn control_center(&self, id: &str) -> Point {
        *self
            .visible_centers
            .get(&ElementId::from(id))
            .unwrap_or_else(|| panic!("Control is not visible: {id}"))
    }
}

pub fn surface(
    root: impl IntoElement,
    ui: &mut cpui::Ui<'_>,
    state: &mut Surface,
    w: &mut Window,
    app: &mut App,
) {
    let mut root = root.into_any_element();
    let (width, height) = ui.window_size();
    let viewport = Bounds::new(point(0., 0.), size(width, height));
    let scale = ui.scale_factor();

    ui.container(cpui::Style::stack().fill()).children(|ui| {
        // Track the whole settings area, even where no native widget would
        // normally request a frame on pointer movement.
        ui.canvas(width, height).track_pointer().paint(|p| {
            root.layout(p, viewport, &mut state.scrolls, scale);
        });
        #[cfg(test)]
        {
            state.visible_centers.clear();
            state.measure_controls(&root);
        }
        dispatch_and_present(ui, root, &mut state.events, w, app);
        state.events.present_overlay(ui);
    });
}
