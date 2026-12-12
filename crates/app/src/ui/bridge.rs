//! Routing of assets/bridge.js messages that belong to one component (a composer's pasted files,
//! a tab dropped on it, a selection bubble's pie, a split's new ratio).

use dioxus::prelude::*;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static HANDLERS: RefCell<HashMap<String, Callback<Value>>> = RefCell::new(HashMap::new());
}

/// Receives the bridge messages addressed to `key` while the component is mounted.
pub fn use_bridge_handler(key: String, f: impl FnMut(Value) + 'static) {
    let cb = use_callback(f);
    let k = key.clone();
    use_hook(move || HANDLERS.with(|h| h.borrow_mut().insert(k, cb)));
    use_drop(move || {
        HANDLERS.with(|h| h.borrow_mut().remove(&key));
    });
}

/// Hands a message to the component registered for `key`; false when none is.
pub fn dispatch(key: &str, msg: Value) -> bool {
    let cb = HANDLERS.with(|h| h.borrow().get(key).copied());
    match cb {
        Some(cb) => {
            cb.call(msg);
            true
        }
        None => false,
    }
}

/// How many pixels of the element's right side sit under the window controls; those pixels must
/// not hold buttons. Polled, because position-only changes (split drag) fire no event.
pub fn use_controls_inset(dom_id: String) -> Signal<f64> {
    let mut inset = use_signal(|| 0.0);
    use_future(move || {
        let id = dom_id.clone();
        async move {
            loop {
                let js = format!(
                    "const el = document.getElementById({}); if (!el) return 0; const r = el.getBoundingClientRect(); return r.top < 40 ? Math.max(0, Math.round(r.right - (window.innerWidth - {}))) : 0",
                    crate::runtime::js_str(&id),
                    super::window_controls::WINDOW_CONTROLS_WIDTH
                );
                if let Some(v) = crate::runtime::js_value(js).await.and_then(|v| v.as_f64()) {
                    if v != *inset.peek() {
                        inset.set(v);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
    });
    inset
}
