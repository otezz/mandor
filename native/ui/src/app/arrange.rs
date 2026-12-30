//! Dragging sessions and groups to another place in the list.

use rune::{PayloadHover, PointerEvent};
use serde_json::json;

use super::menus::From;
use super::{App, Target};
use crate::sessions::{Edge, Filter, Item, SessionRef};

/// What is being dragged.
pub struct Dragged(pub Target);

impl App {
    /// Whether rows can be dragged: not where they are ordered by their age.
    pub fn arranges(&self) -> bool {
        self.filter != Filter::Recent
    }

    /// Where `moved` would go when dropped on `on`, at `y` of `h`.
    fn edge(moved: &Target, on: &Target, y: f32, h: f32) -> Option<Edge> {
        let half = if y < h / 2.0 {
            Edge::Above
        } else {
            Edge::Below
        };
        match (moved, on) {
            _ if moved == on || moved.place() != on.place() => None,
            (Target::Session(_), Target::Session(_)) => Some(half),
            (Target::Session(_), Target::Group(..)) => Some(Edge::Inside),
            (Target::Group(_, Some(_)), Target::Group(_, Some(_))) => Some(half),
            _ => None,
        }
    }

    /// Marks where it would land.
    pub fn drag_over(&mut self, on: &Target, hover: &PayloadHover) {
        let edge = hover.point().zip(hover.downcast_ref::<Dragged>());
        let edge = edge.and_then(|(at, d)| Self::edge(&d.0, on, at.y, at.h));
        self.carried |= hover.downcast_ref::<Dragged>().is_some_and(|d| d.0 != *on);
        let own = self.landing.as_ref().is_some_and(|(t, _)| t == on);
        if edge.is_some() || own {
            self.landing = edge.map(|edge| (on.clone(), edge));
        }
    }

    pub fn landing(&self, on: &Target) -> Option<Edge> {
        let (target, edge) = self.landing.as_ref()?;
        (target == on).then_some(*edge)
    }

    pub fn drop_on(&mut self, on: &Target, dragged: &Dragged, at: PointerEvent) {
        self.landing = None;
        let moved = &dragged.0;
        // A finger that holds a row picks it up; let go where it was, that asks for its menu.
        if moved == on && self.touch && !self.carried {
            self.open_context(on.clone(), From::Point(at.window_x, at.window_y));
            return;
        }
        let Some(edge) = Self::edge(moved, on, at.y, at.h) else {
            return;
        };
        let place = on.place();
        let Some(section) = self.sections.iter().find(|s| s.place == *place) else {
            return;
        };
        let list = &section.list;
        let (command, args) = match (moved, on) {
            (Target::Session(SessionRef { id, .. }), Target::Session(on)) => {
                let Some((group, before)) = list.session_drop(id, &on.id, edge) else {
                    return;
                };
                let args = json!({ "id": id, "groupId": group, "beforeId": before });
                ("session_move", args)
            }
            (Target::Session(SessionRef { id, .. }), Target::Group(_, group)) => {
                ("session_move", json!({ "id": id, "groupId": group }))
            }
            (Target::Group(_, Some(id)), Target::Group(_, Some(on))) => {
                let Some(before) = list.group_drop(id, on, edge) else {
                    return;
                };
                ("group_move", json!({ "id": id, "beforeId": before }))
            }
            _ => return,
        };
        let into = match on {
            Target::Group(place, id) if command == "session_move" => Some((place, id)),
            _ => None,
        };
        let folded = into.and_then(|(place, id)| {
            let rows = self.items().into_iter();
            let groups = rows.filter_map(|i| match i {
                Item::Group(g) => Some(g),
                _ => None,
            });
            let mut folded = groups.filter(|g| g.collapsed);
            folded.find(|g| g.place == *place && g.id == *id)
        });
        self.act_simply(place, command, args);
        // What was dropped there shall not be out of sight.
        if let Some(group) = folded {
            self.toggle_group(&group);
        }
    }
}
