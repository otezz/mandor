//! The running backend: its state, and the events that clients hear.

use std::sync::{Arc, PoisonError, RwLock};

use serde::Serialize;

type Hear = Arc<dyn Fn(&str) + Send + Sync>;

struct Listener {
    id: u64,
    event: &'static str,
    hear: Hear,
}

#[derive(Default)]
struct Listeners {
    last: u64,
    all: Vec<Listener>,
}

/// A handle on it, cheap to clone.
#[derive(Clone, Default)]
pub struct App(Arc<Inner>);

#[derive(Default)]
struct Inner {
    parts: Parts,
    listeners: RwLock<Listeners>,
}

/// Something that [`App::state`] finds by its type.
pub trait Part {
    #[doc(hidden)]
    fn of(parts: &Parts) -> &Self;
}

macro_rules! parts {
    ($($name:ident: $kind:ty,)*) => {
        #[derive(Default)]
        pub struct Parts { $($name: $kind,)* }
        $(impl Part for $kind {
            fn of(parts: &Parts) -> &Self { &parts.$name }
        })*
    };
}

parts! {
    pty: crate::pty::PtyState,
    chat: crate::chat::ChatState,
    store: crate::store::StoreState,
    approvals: crate::session_tools::Approvals,
    viewing: crate::client_api::Viewing,
    carried_on: crate::client_api::CarriedOn,
    published: crate::runtime::Published,
    links: crate::machine_link::Links,
    program: crate::restart::Program,
    when_idle: crate::restart::WhenIdle,
    limits: crate::limits::Known,
    at_work: crate::cut_off::AtWork,
    on_the_way: crate::unsent::OnTheWay,
    pushes: crate::push::Pushes,
    outbox: crate::outbox::Outbox,
}

impl App {
    /// With a store that is only in memory.
    #[cfg(test)]
    pub fn with(pushes: crate::push::Pushes, store: serde_json::Value) -> Self {
        let parts = Parts {
            pushes,
            store: crate::store::StoreState::holding(store),
            ..Parts::default()
        };
        Self(Arc::new(Inner {
            parts,
            ..Inner::default()
        }))
    }

    pub fn state<T: Part>(&self) -> &T {
        T::of(&self.0.parts)
    }

    /// Tells every listener. The payload reaches them as JSON.
    pub fn emit(&self, event: &str, payload: impl Serialize) {
        let hear: Vec<Hear> = {
            let listeners = self.0.listeners.read();
            let listeners = listeners.unwrap_or_else(PoisonError::into_inner);
            let of_it = listeners.all.iter().filter(|l| l.event == event);
            of_it.map(|l| l.hear.clone()).collect()
        };
        if hear.is_empty() {
            return;
        }
        match serde_json::to_string(&payload) {
            Ok(payload) => hear.iter().for_each(|hear| hear(&payload)),
            Err(e) => eprintln!("[mandor] {event}: {e}"),
        }
    }

    /// Calls `hear` on each `event`, on the thread that emits it, until `unlisten`.
    pub fn listen(&self, event: &'static str, hear: impl Fn(&str) + Send + Sync + 'static) -> u64 {
        let listeners = self.0.listeners.write();
        let mut listeners = listeners.unwrap_or_else(PoisonError::into_inner);
        listeners.last += 1;
        let id = listeners.last;
        let hear = Arc::new(hear);
        listeners.all.push(Listener { id, event, hear });
        id
    }

    pub fn unlisten(&self, id: u64) {
        let listeners = self.0.listeners.write();
        let mut listeners = listeners.unwrap_or_else(PoisonError::into_inner);
        listeners.all.retain(|l| l.id != id);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    #[test]
    fn events_reach_their_listeners_until_they_leave() {
        let app = App::default();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let note = |name: &'static str| {
            let heard = heard.clone();
            move |payload: &str| heard.lock().unwrap().push(format!("{name} {payload}"))
        };
        let first = app.listen("a", note("first"));
        app.listen("a", note("second"));
        app.listen("b", note("other"));
        app.emit("a", json!({ "n": 1 }));
        app.unlisten(first);
        app.clone().emit("a", "x");
        app.emit("c", ());
        let heard = heard.lock().unwrap();
        assert_eq!(
            *heard,
            ["first {\"n\":1}", "second {\"n\":1}", "second \"x\""]
        );
    }

    #[test]
    fn a_listener_may_leave_while_it_hears() {
        let app = App::default();
        let (own, id) = (app.clone(), Arc::new(Mutex::new(0)));
        let left = id.clone();
        *id.lock().unwrap() = app.listen("a", move |_| own.unlisten(*left.lock().unwrap()));
        app.emit("a", ());
        assert!(app.0.listeners.read().unwrap().all.is_empty());
    }
}
