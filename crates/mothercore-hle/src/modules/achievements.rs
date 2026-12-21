//! The achievements the title unlocks, offline: no Xbox service and no
//! network. The unlock handler records the achievement's id and the unix
//! time of its unlock to `achievements.json` under the runtime's persistent
//! local data (`MOTHERCORE_DATA_DIR`), each id firing its overlay toast only
//! on the first unlock.
//!
//! The title's own way to say an unlock is its Xbox Live achievements
//! progress call (`POST https://achievements.xboxlive.com/...`, the XSAPI
//! v2 update whose body carries ids and percent complete, the same shape
//! PengVIn answers for this title). The runtime cannot receive it yet (it
//! has no HTTP client layer for the title), so `xsapi_update` and
//! `xsapi_list` stand ready for that route and the tests drive them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Where the record lives, under the runtime's persistent local data.
fn store_path() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        mothercore_core::Config::load()
            .map(|c| c.data_dir.join("achievements.json"))
            .unwrap_or_else(|_| std::env::temp_dir().join("mothercore-achievements.json"))
    })
}

/// The unlocked achievements: id to the unix time (seconds) of its unlock.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Store {
    unlocked: BTreeMap<String, i64>,
}

/// The title unlocked achievement `id`: recorded once, the toast queued
/// once, `true` at the first call for it.
pub fn unlock(id: u64, label: Option<&str>) -> bool {
    unlock_in(store_path(), id, label, true)
}

pub(crate) fn unlock_in(path: &Path, id: u64, label: Option<&str>, toast: bool) -> bool {
    let mut store = load_from(path);
    let key = id.to_string();
    if store.unlocked.contains_key(&key) {
        return false;
    }
    store.unlocked.insert(key, unix_now());
    save_to(path, &store)
        .unwrap_or_else(|e| tracing::warn!(error = %e, path = %path.display(), "achievements: the record could not be saved"));
    tracing::info!(id, "achievements: unlocked (offline)");
    if toast {
        mothercore_gpu::overlay::achievement_unlocked(id, label);
    }
    true
}

/// Answers the title's achievements progress update: an unlock at 100
/// percent, nothing changed then `304`, an unreadable body `400`.
pub fn xsapi_update(body: &[u8]) -> (u16, &'static str) {
    xsapi_update_in(store_path(), body)
}

pub(crate) fn xsapi_update_in(path: &Path, body: &[u8]) -> (u16, &'static str) {
    let updates = parse_updates(body);
    if updates.is_empty() {
        return (400, "{}");
    }
    let mut store = load_from(path);
    let mut changed = false;
    for (id, pct) in updates {
        if pct < 100 || store.unlocked.contains_key(&id) {
            continue;
        }
        store.unlocked.insert(id.clone(), unix_now());
        changed = true;
        tracing::info!(id = %id, "achievements: unlocked (offline)");
        mothercore_gpu::overlay::achievement_unlocked(id.parse().unwrap_or(0), Some(&id));
    }
    if changed {
        save_to(path, &store)
            .unwrap_or_else(|e| tracing::warn!(error = %e, path = %path.display(), "achievements: the record could not be saved"));
        (200, "{}")
    } else {
        (304, "")
    }
}

/// Answers the title's achievements list call with what is unlocked.
pub fn xsapi_list() -> (u16, String) {
    xsapi_list_in(store_path())
}

pub(crate) fn xsapi_list_in(path: &Path) -> (u16, String) {
    let store = load_from(path);
    let mut list = String::new();
    for (id, at) in &store.unlocked {
        if !list.is_empty() {
            list.push(',');
        }
        list.push_str(&format!(
            "{{\"id\":\"{id}\",\"name\":\"Achievement no. {id}\",\"description\":\"\",\"lockedDescription\":\"\",\
             \"isSecret\":false,\"platforms\":[\"XboxSeries\"],\"achievementType\":\"Persistent\",\
             \"participationType\":\"Individual\",\"productId\":\"\",\"estimatedTime\":\"00:00:00\",\
             \"deeplink\":null,\"isRevoked\":false,\"mediaAssets\":[],\"progressState\":\"Achieved\",\
             \"progression\":{{\"timeUnlocked\":\"{}\",\"requirements\":[]}},\
             \"rewards\":[{{\"name\":null,\"description\":null,\"value\":\"0\",\"type\":\"Gamerscore\",\
             \"mediaAsset\":null,\"valueType\":\"Int\"}}]}}",
            iso8601(*at)
        ));
    }
    (
        200,
        format!(
            "{{\"achievements\":[{list}],\"pagingInfo\":{{\"continuationToken\":null,\"totalRecords\":{}}}}}",
            store.unlocked.len()
        ),
    )
}

fn load_from(path: &Path) -> Store {
    match std::fs::read(path) {
        Ok(bytes) => parse_store(&bytes),
        Err(_) => Store::default(),
    }
}

fn save_to(path: &Path, store: &Store) -> std::io::Result<()> {
    // The bytes go to a side file and take the record's name by a rename, so
    // a crash mid-write cannot leave a broken record.
    let side = path.with_extension("json.tmp");
    std::fs::write(&side, store_json(store))?;
    std::fs::rename(&side, path)
}

fn store_json(store: &Store) -> String {
    let mut out = String::from("{\"unlocked\":{");
    for (i, (id, at)) in store.unlocked.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(id);
        out.push_str("\":");
        out.push_str(&at.to_string());
    }
    out.push_str("}}");
    out
}

/// The store's own shape, `{"unlocked":{"<id>":<unix seconds>}}`, read back.
fn parse_store(bytes: &[u8]) -> Store {
    let mut store = Store::default();
    let text = String::from_utf8_lossy(bytes);
    let b = text.as_bytes();
    let Some(start) = find(b, b"\"unlocked\"").and_then(|p| find(&b[p..], b"{").map(|j| p + j + 1)) else {
        return store;
    };
    let mut i = start;
    loop {
        i = skip_ws(b, i);
        if i >= b.len() || b[i] != b'"' {
            break;
        }
        let Some((key, next)) = quoted(b, i) else {
            break;
        };
        i = skip_ws(b, next);
        if i >= b.len() || b[i] != b':' {
            break;
        }
        i = skip_ws(b, i + 1);
        let (at, next) = number(b, i);
        store.unlocked.insert(key, at);
        i = skip_ws(b, next);
        if i < b.len() && b[i] == b',' {
            i += 1;
        }
    }
    store
}

/// The achievement progress updates in `body`: an id and its percent each,
/// from leaf objects like `{"id":"5","percentComplete":100}` (the wrapper's
/// `achievements` array and a single object both parse).
pub(crate) fn parse_updates(body: &[u8]) -> Vec<(String, u32)> {
    let text = String::from_utf8_lossy(body);
    let b = text.as_bytes();
    let mut updates = Vec::new();
    let mut i = 0;
    while let Some(open) = find(&b[i.min(b.len())..], b"{") {
        let start = i + open;
        let Some(len) = object_len(b, start) else {
            break;
        };
        // Only leaf objects carry an entry: one holding another object is
        // the wrapper, whose pieces come around on their own.
        let obj = &text[start + 1..start + len - 1];
        if !obj.contains('{') && let Some((id, pct)) = entry_of(obj) {
            updates.push((id, pct));
        }
        // One past the brace, so a wrapper's nested objects are scanned too.
        i = start + 1;
    }
    updates
}

fn entry_of(obj: &str) -> Option<(String, u32)> {
    let id = id_value(obj, &["id", "AchievementId", "achievementId"])?;
    let pct = number_value(obj, &["percentComplete", "PercentComplete", "percent_complete"])? as u32;
    Some((id, pct.min(100)))
}

fn object_len(b: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = start;
    while j < b.len() {
        match b[j] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j - start + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The achievement's id at one of `keys`: the title sends a quoted string
/// or a bare number, both accepted.
fn id_value(obj: &str, keys: &[&str]) -> Option<String> {
    let b = obj.as_bytes();
    for key in keys {
        let Some(p) = find(b, format!("\"{key}\"").as_bytes()) else {
            continue;
        };
        let mut i = skip_ws(b, p + key.len() + 2);
        if i >= b.len() || b[i] != b':' {
            continue;
        }
        i = skip_ws(b, i + 1);
        if i < b.len() && b[i] == b'"' {
            return quoted(b, i).map(|(v, _)| v);
        }
        if i < b.len() && (b[i].is_ascii_digit() || b[i] == b'-') {
            let (n, _) = number(b, i);
            return Some(n.to_string());
        }
    }
    None
}

fn number_value(obj: &str, keys: &[&str]) -> Option<i64> {
    let b = obj.as_bytes();
    for key in keys {
        let Some(p) = find(b, format!("\"{key}\"").as_bytes()) else {
            continue;
        };
        let i = skip_ws(b, p + key.len() + 2);
        if i >= b.len() || b[i] != b':' {
            continue;
        }
        return Some(number(b, skip_ws(b, i + 1)).0);
    }
    None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && (b[i] as char).is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// The quoted string at `i`: its text (escapes taken literally) and the
/// index past its closing quote.
fn quoted(b: &[u8], i: usize) -> Option<(String, usize)> {
    let mut j = i + 1;
    let mut out = String::new();
    while j < b.len() {
        match b[j] {
            b'"' => return Some((out, j + 1)),
            b'\\' => {
                j += 1;
                if j < b.len() {
                    out.push(b[j] as char);
                }
            }
            _ => out.push(b[j] as char),
        }
        j += 1;
    }
    None
}

fn number(b: &[u8], i: usize) -> (i64, usize) {
    let mut j = i;
    let negative = j < b.len() && b[j] == b'-';
    if negative {
        j += 1;
    }
    let start = j;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    let value = String::from_utf8_lossy(&b[start..j]).parse::<i64>().unwrap_or(0);
    (if negative { -value } else { value }, j)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`, the shape Xbox answers with.
fn iso8601(at: i64) -> String {
    let days = at.div_euclid(86_400);
    let secs = at.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's civil_from_days: days from 1970-01-01 to a date.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    /// The overlay's toast queue is one for the process: the tests that
    /// queue toasts or count them hold this, so they do not race.
    static TOAST_LOCK: Mutex<()> = Mutex::new(());

    fn temp_store(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("mothercore-achievements-test-{tag}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn the_first_unlock_records_and_toasts_and_the_next_is_kept_back() {
        let _guard = TOAST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_store("first");
        mothercore_gpu::overlay::achievement_toasts_clear();
        assert!(unlock_in(&path, 41, Some("Wheels up"), true));
        assert_eq!(mothercore_gpu::overlay::achievement_toasts_pending(), 1);
        // The same id again: kept back, no second toast.
        assert!(!unlock_in(&path, 41, Some("Wheels up"), true));
        assert_eq!(mothercore_gpu::overlay::achievement_toasts_pending(), 1);
        // Another id would fire.
        assert!(unlock_in(&path, 42, None, false));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"41\":") && text.contains("\"42\":"));
    }

    #[test]
    fn the_record_reloads_from_disk() {
        let path = temp_store("reload");
        let mut store = Store::default();
        store.unlocked.insert("7".into(), 1_766_328_000);
        store.unlocked.insert("19".into(), 1_766_329_400);
        save_to(&path, &store).unwrap();
        let read = load_from(&path);
        assert_eq!(read, store);
        // The store's own text parses to the same thing.
        assert_eq!(parse_store(store_json(&store).as_bytes()), store);
        // A missing or empty file is a fresh store.
        assert_eq!(load_from(&path.with_extension("absent")), Store::default());
        assert_eq!(parse_store(b""), Store::default());
    }

    #[test]
    fn an_update_at_100_unlocks_and_progress_alone_does_not() {
        let _guard = TOAST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_store("update");
        // Progress below 100 parses but changes nothing.
        assert_eq!(xsapi_update_in(&path, br#"{"achievements":[{"id":"5","percentComplete":40}]}"#), (304, ""));
        assert_eq!(load_from(&path), Store::default());
        // At 100 it unlocks.
        assert_eq!(xsapi_update_in(&path, br#"{"achievements":[{"id":"5","percentComplete":100}]}"#), (200, "{}"));
        assert!(load_from(&path).unlocked.contains_key("5"));
        // The same update again: nothing changed.
        assert_eq!(xsapi_update_in(&path, br#"{"achievements":[{"id":"5","percentComplete":100}]}"#), (304, ""));
        // The single-object shape and the other key spellings parse too.
        assert_eq!(xsapi_update_in(&path, br#"{"AchievementId":9,"PercentComplete":100}"#), (200, "{}"));
        assert!(load_from(&path).unlocked.contains_key("9"));
        // An unreadable body is a bad request.
        assert_eq!(xsapi_update_in(&path, b"not json"), (400, "{}"));
    }

    #[test]
    fn the_list_answers_the_unlocks() {
        let path = temp_store("list");
        unlock_in(&path, 41, None, false);
        let (code, body) = xsapi_list_in(&path);
        assert_eq!(code, 200);
        assert!(body.contains("\"id\":\"41\"") && body.contains("\"totalRecords\":1"));
        assert!(body.contains("timeUnlocked") && body.contains('Z'));
    }

    #[test]
    fn the_times_read_as_xbox_answers_them() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(-1), "1969-12-31T23:59:59Z");
        assert_eq!(iso8601(1_766_328_000), "2025-12-21T14:40:00Z");
    }
}
