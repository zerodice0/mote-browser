use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

const QUOTA: usize = 10 * 1024 * 1024;
const SESSION_QUOTA: usize = 100 * 1024 * 1024;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

type Area = BTreeMap<String, Arc<str>>;
type Areas = BTreeMap<String, Arc<Area>>;

#[derive(Default)]
struct Site {
    bytes: usize,
    local: usize,
    used: u64,
}

#[derive(Default)]
pub struct Storage {
    origins: Areas,
    sites: BTreeMap<String, Site>,
    tabs: BTreeMap<u64, usize>,
    bytes: usize,
    clock: u64,
    changed: BTreeSet<String>,
    touched: BTreeSet<String>,
}

pub(crate) struct StorageChanges {
    origins: Vec<(String, Option<Arc<Area>>)>,
    sites: Vec<(String, Option<u64>)>,
}

pub(crate) struct StorageSnapshot {
    origins: Areas,
    used: BTreeMap<String, u64>,
}

pub(crate) enum Stored {
    Empty,
    Value(Option<String>),
    Keys(Vec<String>),
}

impl StorageSnapshot {
    pub(crate) fn apply(&mut self, changes: StorageChanges) {
        for (origin, area) in changes.origins {
            if let Some(area) = area {
                self.origins.insert(origin, area);
            } else {
                self.origins.remove(&origin);
            }
        }
        for (site, used) in changes.sites {
            if let Some(used) = used {
                self.used.insert(site, used);
            } else {
                self.used.remove(&site);
            }
        }
    }

    pub(crate) fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let (temp, mut file) = loop {
            let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let temp = dir.join(format!(".mote-storage-{}-{id}", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp) {
                Ok(file) => break (temp, file),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        };
        let result = (|| {
            let mut out = io::BufWriter::new(&mut file);
            serde_json::to_writer(&mut out, self)?;
            out.flush()?;
            drop(out);
            file.sync_all()?;
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

impl serde::Serialize for StorageSnapshot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Values<'a>(&'a Area);
        impl serde::Serialize for Values<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_map(self.0.iter().map(|(key, value)| (key, value.as_ref())))
            }
        }
        // Keep the legacy origin map format; member order records the last-use order.
        let mut ordered: Vec<_> = self
            .origins
            .iter()
            .map(|(origin, area)| (self.used.get(&site(origin)).copied().unwrap_or_default(), origin, area))
            .collect();
        ordered.sort_unstable_by_key(|(used, origin, _)| (*used, *origin));
        serializer.collect_map(ordered.into_iter().map(|(_, origin, area)| (origin, Values(area))))
    }
}

impl Storage {
    pub fn load(path: impl AsRef<Path>) -> Self {
        fs::File::open(path)
            .ok()
            .and_then(|file| {
                // A JSON string byte can expand to a six-byte escape.
                use io::Read as _;
                let reader = file.take((6 * SESSION_QUOTA + SESSION_QUOTA) as u64);
                let mut json = serde_json::Deserializer::from_reader(io::BufReader::new(reader));
                let storage = serde::Deserializer::deserialize_map(&mut json, ReadStorage).ok()?;
                json.end().ok()?;
                Some(storage)
            })
            .unwrap_or_default()
    }

    pub(crate) fn snapshot(&self) -> StorageSnapshot {
        StorageSnapshot {
            origins: self
                .origins
                .iter()
                .filter(|(origin, _)| !origin.starts_with('\0'))
                .map(|(origin, area)| (origin.clone(), Arc::clone(area)))
                .collect(),
            used: self
                .sites
                .iter()
                .filter(|(_, site)| site.local != 0)
                .map(|(key, site)| (key.clone(), site.used))
                .collect(),
        }
    }

    pub(crate) fn needs_write(&self) -> bool {
        !self.changed.is_empty()
    }

    pub(crate) fn take_changes(&mut self) -> Option<StorageChanges> {
        if !self.needs_write() {
            return None;
        }
        let origins = std::mem::take(&mut self.changed)
            .into_iter()
            .map(|origin| {
                let area = self.origins.get(&origin).cloned();
                (origin, area)
            })
            .collect();
        let sites = std::mem::take(&mut self.touched)
            .into_iter()
            .map(|key| {
                let used = self.sites.get(&key).filter(|site| site.local != 0).map(|site| site.used);
                (key, used)
            })
            .collect();
        Some(StorageChanges { origins, sites })
    }

    pub(crate) fn clear_site(&mut self, host: Option<&str>) -> usize {
        let normalized = host.map(|host| site(&format!("http://{host}")));
        let keys: Vec<_> = self
            .origins
            .keys()
            .filter(|key| normalized.as_ref().is_none_or(|domain| site(key) == *domain))
            .cloned()
            .collect();
        for key in &keys {
            self.drop_origin(key);
        }
        keys.len()
    }

    pub(super) fn tab_key(tab: u64, origin: &str) -> String {
        format!("\0{tab:016x}\0{origin}")
    }

    pub(super) fn drop_tab(&mut self, tab: u64) {
        if !self.tabs.contains_key(&tab) {
            return;
        }
        let prefix = Self::tab_key(tab, "");
        let keys: Vec<_> = self
            .origins
            .range(prefix.clone()..)
            .take_while(|(key, _)| key.starts_with(&prefix))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.drop_origin(&key);
        }
    }

    pub(super) fn apply(&mut self, origin: &str, op: &str, k: String, v: String) -> Result<Stored, &'static str> {
        match op {
            "access" => Ok(Stored::Empty),
            "get" | "keys" => {
                if !origin.starts_with('\0') && self.origins.contains_key(origin) {
                    self.touch(site(origin));
                }
                let area = self.origins.get(origin);
                if op == "get" {
                    Ok(Stored::Value(area.and_then(|a| a.get(&k)).map(|v| v.to_string())))
                } else {
                    Ok(Stored::Keys(area.into_iter().flat_map(|a| a.keys().cloned()).collect()))
                }
            }
            "clear" => {
                self.drop_origin(origin);
                Ok(Stored::Empty)
            }
            "del" => {
                let Some(area) = self.origins.get_mut(origin) else {
                    return Ok(Stored::Empty);
                };
                let Some(value) = area.get(&k) else {
                    return Ok(Stored::Empty);
                };
                let removed = k.len() + value.len();
                if area.len() == 1 {
                    self.drop_origin(origin);
                } else {
                    Arc::make_mut(area).remove(&k);
                    self.modified(origin, &site(origin), tab(origin), removed, 0);
                }
                Ok(Stored::Empty)
            }
            "set" => self.set(origin, k, v, SESSION_QUOTA),
            _ => Err("Invalid storage operation"),
        }
    }

    fn set(&mut self, origin: &str, k: String, v: String, limit: usize) -> Result<Stored, &'static str> {
        let domain = site(origin);
        let tab = tab(origin);
        let area = self.origins.get(origin);
        let previous = area.and_then(|area| area.get(&k));
        if previous.is_some_and(|old| v == old.as_ref()) {
            if tab.is_none() {
                self.touch(domain);
            }
            return Ok(Stored::Empty);
        }
        let old = previous.map_or(0, |value| k.len() + value.len());
        let new = k.len() + v.len() + if area.is_none() { origin.len() } else { 0 };
        let used = self.sites.get(&domain).map_or(0, |site| site.bytes);
        if new > old {
            if used - old + new > QUOTA
                || tab.is_some_and(|id| self.tabs.get(&id).copied().unwrap_or_default() - old + new > QUOTA)
            {
                return Err("QuotaExceededError");
            }
            if self.bytes - old + new > limit && (tab.is_some() || !self.make_room(&domain, new - old, limit)) {
                return Err("QuotaExceededError");
            }
        }
        let area = self.origins.entry(origin.to_owned()).or_default();
        Arc::make_mut(area).insert(k, Arc::from(v));
        self.modified(origin, &domain, tab, old, new);
        Ok(Stored::Empty)
    }

    fn make_room(&mut self, keep: &str, added: usize, limit: usize) -> bool {
        let mut needed = (self.bytes + added).saturating_sub(limit);
        if needed == 0 {
            return true;
        }
        let mut candidates: Vec<_> = self
            .sites
            .iter()
            .filter(|(key, site)| key.as_str() != keep && site.local != 0)
            .map(|(key, site)| (site.used, key.as_str(), site.local))
            .collect();
        candidates.sort_unstable();
        let mut victims = BTreeSet::new();
        for (_, key, bytes) in candidates {
            victims.insert(key);
            needed = needed.saturating_sub(bytes);
            if needed == 0 {
                break;
            }
        }
        if needed != 0 {
            return false;
        }
        let origins: Vec<_> = self
            .origins
            .keys()
            .filter(|key| !key.starts_with('\0') && victims.contains(site(key).as_str()))
            .cloned()
            .collect();
        for origin in origins {
            self.drop_origin(&origin);
        }
        true
    }

    fn touch(&mut self, domain: String) {
        if let Some(site) = self.sites.get_mut(&domain)
            && site.local != 0
        {
            self.clock = self.clock.saturating_add(1);
            site.used = self.clock;
        }
        self.touched.insert(domain);
    }

    fn modified(&mut self, origin: &str, domain: &str, tab: Option<u64>, old: usize, new: usize) {
        self.account(domain, tab, old, new);
        if tab.is_none() {
            self.changed.insert(origin.to_owned());
            self.touch(domain.to_owned());
        }
    }

    fn account(&mut self, domain: &str, tab: Option<u64>, old: usize, new: usize) {
        self.bytes = self.bytes - old + new;
        let site = self.sites.entry(domain.to_owned()).or_default();
        site.bytes = site.bytes - old + new;
        if let Some(tab) = tab {
            let used = self.tabs.entry(tab).or_default();
            *used = *used - old + new;
            if *used == 0 {
                self.tabs.remove(&tab);
            }
        } else {
            site.local = site.local - old + new;
        }
        if site.bytes == 0 {
            self.sites.remove(domain);
        }
    }

    fn drop_origin(&mut self, origin: &str) {
        if let Some(area) = self.origins.remove(origin) {
            self.modified(origin, &site(origin), tab(origin), area_size(origin, &area), 0);
        }
    }
}

struct ReadStorage;
impl<'de> serde::de::Visitor<'de> for ReadStorage {
    type Value = Storage;

    fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("an origin storage map")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Storage, A::Error> {
        let mut storage = Storage::default();
        while let Some((origin, values)) = map.next_entry::<String, BTreeMap<String, String>>()? {
            if origin.starts_with('\0') || storage.origins.contains_key(&origin) {
                continue;
            }
            let domain = site(&origin);
            let bytes = origin.len() + values.iter().map(|(key, value)| key.len() + value.len()).sum::<usize>();
            let used = storage.sites.get(&domain).map_or(0, |site| site.bytes);
            if values.is_empty() || used + bytes > QUOTA || !storage.make_room(&domain, bytes, SESSION_QUOTA) {
                storage.changed.insert(origin);
                continue;
            }
            storage.account(&domain, None, 0, bytes);
            storage.touch(domain);
            storage
                .origins
                .insert(origin, Arc::new(values.into_iter().map(|(key, value)| (key, Arc::from(value))).collect()));
        }
        storage.touched.clear();
        Ok(storage)
    }
}

fn tab(key: &str) -> Option<u64> {
    key.strip_prefix('\0').and_then(|key| key.split_once('\0')).and_then(|(tab, _)| u64::from_str_radix(tab, 16).ok())
}

fn site(key: &str) -> String {
    let origin = key.rsplit_once('\0').map_or(key, |(_, origin)| origin);
    if let Ok(url) = url::Url::parse(origin)
        && let Some(host) = url.host_str()
    {
        let host = host.trim_end_matches('.');
        return psl::domain_str(host).unwrap_or(host).to_owned();
    }
    origin.to_owned()
}

fn area_size(origin: &str, area: &Area) -> usize {
    origin.len() + area.iter().map(|(key, value)| key.len() + value.len()).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(storage: &mut Storage, origin: &str, value: impl Into<String>) -> Result<Stored, &'static str> {
        storage.apply(origin, "set", "k".into(), value.into())
    }

    fn get(storage: &mut Storage, origin: &str) -> Option<String> {
        let Stored::Value(value) = storage.apply(origin, "get", "k".into(), String::new()).unwrap() else {
            unreachable!()
        };
        value
    }

    #[test]
    fn registrable_domain_quota_spans_subdomains_and_releases_on_clear() {
        let mut storage = Storage::default();
        let first = "https://a.example.com.";
        let second = "https://b.example.com";
        put(&mut storage, first, "x".repeat(QUOTA - first.len() - 1)).unwrap();
        assert!(put(&mut storage, second, "y").is_err());
        assert!(put(&mut storage, first, "x".repeat(QUOTA)).is_err());
        assert!(get(&mut storage, first).unwrap().starts_with('x'));
        assert_eq!(storage.clear_site(Some("example.com")), 1);
        put(&mut storage, second, "y").unwrap();
    }

    #[test]
    fn tab_storage_is_bounded_separately_and_excluded_from_disk() {
        let mut storage = Storage::default();
        let first = Storage::tab_key(1, "https://example.com");
        let same_tab = Storage::tab_key(1, "https://example.org");
        let second_tab = Storage::tab_key(2, "https://example.com");
        put(&mut storage, &first, "x".repeat(QUOTA - first.len() - 1)).unwrap();
        assert!(put(&mut storage, &same_tab, "y").is_err());
        assert!(put(&mut storage, &second_tab, "y").is_err());
        assert!(storage.take_changes().is_none());
        assert_eq!(serde_json::to_string(&storage.snapshot()).unwrap(), "{}");
        storage.drop_tab(1);
        assert_eq!(get(&mut storage, &first), None);
        put(&mut storage, &second_tab, "y").unwrap();
    }

    #[test]
    fn overflow_evicts_the_least_recently_used_site_as_a_unit_across_restarts() {
        let mut storage = Storage::default();
        let hot = "https://active.test";
        let cold = "https://example.com";
        let cold_child = "https://sub.example.com";
        put(&mut storage, hot, "hot").unwrap();
        put(&mut storage, cold, "cold").unwrap();
        put(&mut storage, cold_child, "child").unwrap();
        assert_eq!(get(&mut storage, hot).as_deref(), Some("hot"));
        let disk = serde_json::to_string(&storage.snapshot()).unwrap();
        let mut loaded =
            serde::Deserializer::deserialize_map(&mut serde_json::Deserializer::from_str(&disk), ReadStorage).unwrap();
        let limit = loaded.bytes;
        loaded.set("https://new.test", "k".into(), "new".into(), limit).unwrap();
        assert_eq!(get(&mut loaded, cold), None);
        assert_eq!(get(&mut loaded, cold_child), None);
        assert_eq!(get(&mut loaded, hot).as_deref(), Some("hot"));
        assert_eq!(get(&mut loaded, "https://new.test").as_deref(), Some("new"));
    }

    #[test]
    fn disk_changes_do_not_share_mutations_or_leave_deleted_values() {
        let mut storage = Storage::default();
        let site = "https://example.com";
        let mut disk = storage.snapshot();
        put(&mut storage, site, "first").unwrap();
        let first = storage.take_changes().unwrap();
        put(&mut storage, site, "second").unwrap();
        disk.apply(first);
        assert_eq!(serde_json::to_string(&disk).unwrap(), r#"{"https://example.com":{"k":"first"}}"#);
        disk.apply(storage.take_changes().unwrap());
        assert_eq!(serde_json::to_string(&disk).unwrap(), r#"{"https://example.com":{"k":"second"}}"#);
        storage.clear_site(Some("example.com"));
        disk.apply(storage.take_changes().unwrap());
        assert_eq!(serde_json::to_string(&disk).unwrap(), "{}");
        assert!(storage.take_changes().is_none());
    }
}
