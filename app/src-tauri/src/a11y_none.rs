//! Phones: no `ui` tool (a11y.rs is desktop only). The desktop commands that ask for it still compile there, unused.
use serde_json::Value;

pub struct End {
    pub took: bool,
    pub auth: bool,
}

pub fn supported() -> bool {
    false
}

pub fn end() -> End {
    End { took: false, auth: false }
}

pub async fn handle(_: Value) -> Value {
    Value::Null
}

pub(crate) fn macos_major() -> Option<u32> {
    None
}
