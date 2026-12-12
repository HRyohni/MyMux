//! LOCAL SHIM: `mymux_core::pie` is still empty in this branch, so the settings part of
//! src/shared/pie.ts is ported here (the pie menu itself lives in assets/bridge.js).
//! Replace with the core version once it lands.

use serde::{Deserialize, Serialize};

/// A question sent straight away from the pie menu. `name` is the wedge label, `text` what is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAsk {
    pub id: String,
    pub name: String,
    pub text: String,
}

pub fn default_quick_asks() -> Vec<QuickAsk> {
    vec![
        QuickAsk { id: "explain".into(), name: "wtf is this".into(), text: "WTF is this? Explain it to me in short.".into() },
        QuickAsk { id: "where".into(), name: "where can i see/test".into(), text: "Where can I see or test this?".into() },
    ]
}

pub const MAX_QUICK_ASKS: usize = 8;
