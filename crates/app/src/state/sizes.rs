//! Remembered split ratios, keyed by the id of the split (or pane) whose panels were resized.
//! Each entry maps panel ids to their share in percent, like react-resizable-panels saved them.

use crate::storage;
use std::cell::RefCell;
use std::collections::BTreeMap;

pub type Sizes = BTreeMap<String, f64>;

const KEY: &str = "mymux.sizes";
/// Entries kept at most; ids of closed panes are never reused, so old ones are dropped by age.
const LIMIT: usize = 200;

thread_local! {
    static CACHE: RefCell<Vec<(String, Sizes)>> = RefCell::new(
        storage::get_json::<BTreeMap<String, Sizes>>(KEY).map(|m| m.into_iter().collect()).unwrap_or_default(),
    );
}

pub fn saved_sizes(id: &str) -> Option<Sizes> {
    CACHE.with(|c| c.borrow().iter().find(|(k, _)| k == id).map(|(_, s)| s.clone()))
}

pub fn save_sizes(id: &str, sizes: Sizes) {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        // Re-inserting moves the id to the end, so the oldest untouched ids are the first to go.
        c.retain(|(k, _)| k != id);
        c.push((id.to_string(), sizes));
        let extra = c.len().saturating_sub(LIMIT);
        c.drain(..extra);
        let body: Vec<String> = c.iter().map(|(k, v)| format!("{}:{}", serde_json::json!(k), serde_json::json!(v))).collect();
        storage::set(KEY, &format!("{{{}}}", body.join(",")));
    });
}
