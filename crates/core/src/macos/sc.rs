//! SystemConfiguration dynamic store (what `scutil` shows), read as JSON. Keys and values are
//! configd's own identifiers, never localized text.

use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFString, CFType};
use objc2_system_configuration::SCDynamicStore;
use serde_json::{Map, Value};

fn store() -> Option<objc2_core_foundation::CFRetained<SCDynamicStore>> {
    unsafe { SCDynamicStore::new(None, &CFString::from_static_str("autoheal"), None, std::ptr::null_mut()) }
}

/// CF property list -> JSON. Data and dates (DHCP packets, timestamps) become null: nothing here needs them.
pub fn to_json(v: &CFType) -> Value {
    if let Some(s) = v.downcast_ref::<CFString>() {
        Value::String(s.to_string())
    } else if let Some(b) = v.downcast_ref::<CFBoolean>() {
        Value::Bool(b.as_bool())
    } else if let Some(n) = v.downcast_ref::<CFNumber>() {
        n.as_i64().map(Value::from).or_else(|| n.as_f64().map(Value::from)).unwrap_or(Value::Null)
    } else if let Some(a) = v.downcast_ref::<CFArray>() {
        let a: &CFArray<CFType> = unsafe { a.cast_unchecked() };
        Value::Array(a.iter().map(|x| to_json(&x)).collect())
    } else if let Some(d) = v.downcast_ref::<CFDictionary>() {
        let d: &CFDictionary<CFType, CFType> = unsafe { d.cast_unchecked() };
        let (k, vs) = d.to_vecs();
        let m: Map<String, Value> = k.iter().zip(vs.iter()).filter_map(|(k, v)| Some((k.downcast_ref::<CFString>()?.to_string(), to_json(v)))).collect();
        Value::Object(m)
    } else {
        Value::Null
    }
}

/// Value of a dynamic store key (`State:/Network/Global/IPv4`, `Setup:/Network/Service/<id>/DNS`), Null if absent.
pub fn get(key: &str) -> Value {
    let s = store();
    SCDynamicStore::value(s.as_deref(), &CFString::from_str(key)).map_or(Value::Null, |v| to_json(&v))
}

/// Keys matching a regex(3) pattern.
pub fn keys(pattern: &str) -> Vec<String> {
    let s = store();
    let Some(a) = SCDynamicStore::key_list(s.as_deref(), &CFString::from_str(pattern)) else { return vec![] };
    let a: &CFArray<CFType> = unsafe { a.cast_unchecked() };
    a.iter().filter_map(|k| Some(k.downcast_ref::<CFString>()?.to_string())).collect()
}

/// The effective (merged, primary service) proxy settings, as apps see them.
pub fn proxies() -> Value {
    let s = store();
    SCDynamicStore::proxies(s.as_deref()).map_or(Value::Null, |d| to_json(&d))
}

/// (name, uid) of the user at the login window / desktop; None at the login screen.
pub fn console_user() -> Option<(String, u32)> {
    let s = store();
    let mut uid: libc::uid_t = 0;
    let name = unsafe { SCDynamicStore::console_user(s.as_deref(), &mut uid, std::ptr::null_mut()) }?.to_string();
    (name != "loginwindow" && !name.is_empty()).then_some((name, uid))
}

/// The network service (Network settings entry) bound to a BSD interface such as en0.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

pub fn service_for(bsd: &str) -> Option<Service> {
    keys("Setup:/Network/Service/[^/]+/Interface").into_iter().find_map(|k| {
        if get(&k)["DeviceName"] != bsd {
            return None;
        }
        let id = k.split('/').nth(3)?.to_string();
        let s = get(&format!("Setup:/Network/Service/{id}"));
        let name = s["UserDefinedName"].as_str().unwrap_or("Wi-Fi").to_string();
        // A service switched off in Network settings carries __INACTIVE__.
        Some(Service { enabled: s.get("__INACTIVE__").is_none(), id, name })
    })
}
