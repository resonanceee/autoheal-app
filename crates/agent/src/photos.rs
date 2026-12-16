//! Photos the user attaches to an Ask Autoheal message (issue #46): router lights, cables, an error on screen. The app
//! shrinks each one and strips its metadata (EXIF, GPS) before sending (`app/src/lib/photos.ts`); the service only
//! takes what looks like that here, the models get them as image parts of the user's message, and nothing keeps them:
//! not the conversation's memory, History, telemetry or the proxy.

use serde_json::{Value, json};

/// Photos per message.
pub const MAX: usize = 3; // the error in `from_request` says 3
/// One photo's data URL, in characters (about 730 KB of JPEG); the app aims at 700 000 (`photos.ts` `TARGET_CHARS`).
pub const MAX_CHARS: usize = 1_000_000;
const TYPES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];

/// The `images` of a `fix` request: at most `MAX` base64 data URLs of a JPEG, PNG or WebP, each at most `MAX_CHARS`.
/// Anything else (a web address, another type, too many or too big) is refused, never sent on.
pub fn from_request(p: &Value) -> Result<Vec<String>, String> {
    let Some(list) = p.get("images").filter(|v| !v.is_null()) else { return Ok(vec![]) };
    let list = list.as_array().ok_or("images: not a list")?;
    if list.len() > MAX {
        return Err("At most 3 photos per message.".into());
    }
    list.iter().map(|v| v.as_str().filter(|s| valid(s)).map(String::from).ok_or_else(|| "A photo could not be read. Try another one.".to_string())).collect()
}

/// A base64 data URL of an image type the models read, within the size limit.
pub fn valid(s: &str) -> bool {
    let Some((head, data)) = s.strip_prefix("data:").and_then(|r| r.split_once(";base64,")) else { return false };
    s.len() <= MAX_CHARS && TYPES.contains(&head) && !data.is_empty() && data.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
}

/// The user's message for a model: plain text, or the text first and then the photos as Chat Completions image parts
/// (https://openrouter.ai/docs/api_reference/overview, https://openrouter.ai/docs/guides/overview/multimodal/image-understanding).
pub fn user_message(text: &str, images: &[String]) -> Value {
    if images.is_empty() {
        return json!({"role": "user", "content": text});
    }
    let mut parts = vec![json!({"type": "text", "text": text})];
    parts.extend(images.iter().map(|u| json!({"type": "image_url", "image_url": {"url": u}})));
    json!({"role": "user", "content": parts})
}

/// What the conversation keeps of a message's photos: that there were some (the photos themselves go nowhere).
pub fn note(n: usize) -> String {
    match n {
        0 => String::new(),
        1 => " (The user sent a photo with this message.)".into(),
        n => format!(" (The user sent {n} photos with this message.)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JPEG: &str = "data:image/jpeg;base64,/9j/4AAQSkZJRg==";

    #[test]
    fn only_small_image_data_urls_pass() {
        assert_eq!(from_request(&json!({})).unwrap(), Vec::<String>::new());
        assert_eq!(from_request(&json!({"images": null})).unwrap(), Vec::<String>::new());
        assert_eq!(from_request(&json!({"images": [JPEG, "data:image/png;base64,iVBORw0K", "data:image/webp;base64,UklGRg=="]})).unwrap().len(), 3);
        // A web address would make the model's host fetch it; other types and broken base64 are no photo.
        for bad in ["https://example.com/a.jpg", "data:image/svg+xml;base64,PHN2Zz4=", "data:text/html;base64,PGI+", "data:image/jpeg;base64,", "data:image/jpeg;base64,ab\"cd", "data:image/jpeg,raw"] {
            assert!(from_request(&json!({"images": [bad]})).is_err(), "{bad}");
        }
        assert!(from_request(&json!({"images": [JPEG, JPEG, JPEG, JPEG]})).unwrap_err().contains("At most 3"));
        assert!(from_request(&json!({"images": JPEG})).is_err(), "not a list");
        let big = format!("data:image/jpeg;base64,{}", "A".repeat(MAX_CHARS));
        assert!(!valid(&big) && valid(&big[..MAX_CHARS]));
    }

    #[test]
    fn photos_are_image_parts_of_the_users_message() {
        assert_eq!(user_message("hi", &[]), json!({"role": "user", "content": "hi"}));
        let m = user_message("here's the router", &[JPEG.into()]);
        assert_eq!(m["content"][0], json!({"type": "text", "text": "here's the router"}));
        assert_eq!(m["content"][1], json!({"type": "image_url", "image_url": {"url": JPEG}}));
        assert_eq!((note(0).as_str(), note(2).as_str()), ("", " (The user sent 2 photos with this message.)"));
    }
}
