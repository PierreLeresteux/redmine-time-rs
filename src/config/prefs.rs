//! Reads and writes the user preferences the Kotlin app stored through `java.util.prefs`, in the same place and
//! format, so that both apps share one configuration.

use std::collections::BTreeMap;
use std::sync::Mutex;

use anyhow::Result;

/// A preferences node: flat string keys and values, as `java.util.prefs.Preferences` holds them.
pub trait PreferenceStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    /// Writes every pair, then flushes; the other keys of the node are kept.
    fn put_all(&self, values: &[(&str, String)]) -> Result<()>;
}

/// The node `path` (such as `com/ps/redmine`) of the current user's Java preferences.
pub fn java_user_node(path: &str) -> Box<dyn PreferenceStore> {
    Box::new(platform::JavaNode::new(path))
}

#[derive(Default)]
pub struct MemoryStore(Mutex<BTreeMap<String, String>>);

impl MemoryStore {
    pub fn with(values: &[(&str, &str)]) -> MemoryStore {
        let map = values
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        MemoryStore(Mutex::new(map))
    }
}

impl PreferenceStore for MemoryStore {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }

    fn put_all(&self, values: &[(&str, String)]) -> Result<()> {
        let mut map = self.0.lock().unwrap();
        for (key, value) in values {
            map.insert(key.to_string(), value.clone());
        }
        Ok(())
    }
}

/// Java's `Preferences.MAX_VALUE_LENGTH`: longer values are refused, as the Kotlin app relied on.
pub const MAX_VALUE_LENGTH: usize = 8 * 1024;

#[cfg(target_os = "macos")]
mod platform {
    //! `MacOSXPreferencesFile` keeps a node in the CFPreferences domain named after the path's first three
    //! components (`com.ps.redmine`), under the key `/com/ps/redmine/`, with child nodes as nested dictionaries.

    use anyhow::{Result, bail};
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFMutableDictionary};
    use core_foundation::propertylist::CFPropertyList;
    use core_foundation::string::CFString;
    use core_foundation_sys::preferences::{
        CFPreferencesAppSynchronize, CFPreferencesCopyAppValue, CFPreferencesSetAppValue,
    };

    use super::PreferenceStore;

    pub struct JavaNode {
        application_id: String,
        root_key: String,
        child_keys: Vec<String>,
    }

    impl JavaNode {
        pub fn new(path: &str) -> JavaNode {
            let components: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
            let split = components.len().min(3);
            JavaNode {
                application_id: components[..split].join("."),
                root_key: format!("/{}/", components[..split].join("/")),
                child_keys: components[split..]
                    .iter()
                    .map(|part| format!("{part}/"))
                    .collect(),
            }
        }

        fn root(&self) -> Option<CFDictionary<CFString, CFType>> {
            let (key, application) = (
                CFString::new(&self.root_key),
                CFString::new(&self.application_id),
            );
            // SAFETY: both strings outlive the call; a non-null result is owned by us (copy rule).
            let value = unsafe {
                CFPreferencesCopyAppValue(
                    key.as_concrete_TypeRef(),
                    application.as_concrete_TypeRef(),
                )
            };
            if value.is_null() {
                return None;
            }
            // SAFETY: a non-null CFPreferences value is a property list, returned with a +1 retain count.
            let list = unsafe { CFPropertyList::wrap_under_create_rule(value) };
            list.downcast_into::<CFDictionary>().map(|dict| unsafe {
                // SAFETY: the dictionaries Java writes map CFString keys to property-list values.
                CFDictionary::wrap_under_get_rule(dict.as_concrete_TypeRef())
            })
        }

        fn node(&self) -> Option<CFDictionary<CFString, CFType>> {
            let mut node = self.root()?;
            for key in &self.child_keys {
                let child = node.find(CFString::new(key))?.downcast::<CFDictionary>()?;
                // SAFETY: as in `root`, Java's child nodes are dictionaries of CFString keys.
                node = unsafe { CFDictionary::wrap_under_get_rule(child.as_concrete_TypeRef()) };
            }
            Some(node)
        }
    }

    fn set(dict: &mut CFMutableDictionary<CFString, CFType>, key: &str, value: CFType) {
        dict.set(CFString::new(key), value);
    }

    fn mutable(
        dict: Option<CFDictionary<CFString, CFType>>,
    ) -> CFMutableDictionary<CFString, CFType> {
        dict.map(|dict| CFMutableDictionary::from(&dict))
            .unwrap_or_default()
    }

    impl PreferenceStore for JavaNode {
        fn get(&self, key: &str) -> Option<String> {
            let node = self.node()?;
            let value = node.find(CFString::new(key))?;
            value.downcast::<CFString>().map(|text| text.to_string())
        }

        fn put_all(&self, values: &[(&str, String)]) -> Result<()> {
            // Rebuild the path of dictionaries from the node up, keeping every other key and child node.
            let mut levels = vec![self.root()];
            for key in &self.child_keys {
                let parent = levels.last().unwrap().clone();
                let child = parent.and_then(|dict| {
                    let child = dict.find(CFString::new(key))?.downcast::<CFDictionary>()?;
                    // SAFETY: see `node`.
                    Some(unsafe { CFDictionary::wrap_under_get_rule(child.as_concrete_TypeRef()) })
                });
                levels.push(child);
            }
            let mut node = mutable(levels.pop().unwrap());
            for (key, value) in values {
                set(&mut node, key, CFString::new(value).into_CFType());
            }
            for key in self.child_keys.iter().rev() {
                let mut parent = mutable(levels.pop().unwrap());
                set(&mut parent, key, node.to_immutable().into_CFType());
                node = parent;
            }
            let root = node.to_immutable();
            let (key, application) = (
                CFString::new(&self.root_key),
                CFString::new(&self.application_id),
            );
            // SAFETY: every reference outlives the calls; CFPreferences retains what it stores.
            let synced = unsafe {
                CFPreferencesSetAppValue(
                    key.as_concrete_TypeRef(),
                    root.as_CFTypeRef(),
                    application.as_concrete_TypeRef(),
                );
                CFPreferencesAppSynchronize(application.as_concrete_TypeRef())
            };
            if synced == 0 {
                bail!("CFPreferences could not save {}", self.application_id);
            }
            Ok(())
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    //! `FileSystemPreferences` keeps a node in `~/.java/.userPrefs/<path>/prefs.xml`.

    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use anyhow::{Context, Result};

    use super::{PreferenceStore, xml};

    pub struct JavaNode {
        file: Option<PathBuf>,
    }

    impl JavaNode {
        pub fn new(path: &str) -> JavaNode {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            JavaNode {
                file: home.map(|home| home.join(".java/.userPrefs").join(path).join("prefs.xml")),
            }
        }

        fn read(&self) -> BTreeMap<String, String> {
            self.file
                .as_ref()
                .and_then(|file| std::fs::read_to_string(file).ok())
                .map(|text| xml::parse_entries(&text))
                .unwrap_or_default()
        }
    }

    impl PreferenceStore for JavaNode {
        fn get(&self, key: &str) -> Option<String> {
            self.read().remove(key)
        }

        fn put_all(&self, values: &[(&str, String)]) -> Result<()> {
            let file = self.file.as_ref().context("no home directory")?;
            let mut entries = self.read();
            for (key, value) in values {
                entries.insert(key.to_string(), value.clone());
            }
            super::private_file::write(file, xml::write_entries(&entries).as_bytes())?;
            Ok(())
        }
    }
}

// Writes a file only its owner can read, as Java's `FileSystemPreferences` keeps `~/.java/.userPrefs` at 0700: it
// holds the API key. The file is renamed into place, so that a crash mid-write cannot empty it.
#[cfg(unix)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod private_file {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    use std::path::Path;

    pub fn write(file: &Path, contents: &[u8]) -> std::io::Result<()> {
        let directory = file.parent().unwrap_or(Path::new("."));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let temporary = directory.join("prefs.tmp");
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(contents)?;
        out.sync_all()?;
        std::fs::rename(&temporary, file)
    }

    #[cfg(test)]
    mod tests {
        use std::os::unix::fs::PermissionsExt as _;

        use super::*;

        fn mode(path: &Path) -> u32 {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        #[test]
        fn the_file_and_the_folders_made_for_it_are_private() {
            let root =
                std::env::temp_dir().join(format!("redmine-time-prefs-{}", std::process::id()));
            let file = root.join("node/prefs.xml");
            write(&file, b"first").unwrap();
            write(&file, b"second").unwrap();
            let modes = (mode(&root), mode(&root.join("node")), mode(&file));
            let left = std::fs::read_dir(root.join("node")).unwrap().count();
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::remove_dir_all(&root).unwrap();
            assert_eq!((0o700, 0o700, 0o600), modes);
            assert_eq!((1, "second"), (left, text.as_str()));
        }
    }
}

#[cfg(windows)]
mod platform {
    //! `WindowsPreferences` keeps a node under `HKCU\Software\JavaSoft\Prefs\<path>`, with Java's own escaping of
    //! names and values (see [`super::windows_names`]).

    use anyhow::Result;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    use super::PreferenceStore;
    use super::windows_names::{from_windows_value, to_windows_name, to_windows_value};

    pub struct JavaNode {
        subkey: String,
    }

    impl JavaNode {
        pub fn new(path: &str) -> JavaNode {
            let parts: Vec<String> = path
                .split('/')
                .filter(|part| !part.is_empty())
                .map(to_windows_name)
                .collect();
            JavaNode {
                subkey: format!("Software\\JavaSoft\\Prefs\\{}", parts.join("\\")),
            }
        }
    }

    impl PreferenceStore for JavaNode {
        fn get(&self, key: &str) -> Option<String> {
            let node = RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey_with_flags(&self.subkey, KEY_READ)
                .ok()?;
            let raw: String = node.get_value(to_windows_name(key)).ok()?;
            Some(from_windows_value(&raw))
        }

        fn put_all(&self, values: &[(&str, String)]) -> Result<()> {
            let (node, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&self.subkey)?;
            for (key, value) in values {
                node.set_value(to_windows_name(key), &to_windows_value(value))?;
            }
            Ok(())
        }
    }
}

/// The XML format of `java.util.prefs` files (`preferences.dtd`, `MAP_XML_VERSION` 1.0).
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
mod xml {
    use std::collections::BTreeMap;

    pub fn parse_entries(text: &str) -> BTreeMap<String, String> {
        let mut entries = BTreeMap::new();
        for tag in text.split("<entry").skip(1) {
            let tag = &tag[..tag.find("/>").unwrap_or(tag.len())];
            if let (Some(key), Some(value)) = (attribute(tag, "key"), attribute(tag, "value")) {
                entries.insert(key, value);
            }
        }
        entries
    }

    fn attribute(tag: &str, name: &str) -> Option<String> {
        let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
        let length = tag[start..].find('"')?;
        Some(unescape(&tag[start..start + length]))
    }

    fn unescape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('&') {
            out.push_str(&rest[..at]);
            let Some(end) = rest[at..].find(';') else {
                out.push_str(&rest[at..]);
                return out;
            };
            let entity = &rest[at + 1..at + end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => entity
                    .strip_prefix("#x")
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            };
            match decoded {
                Some(c) => out.push(c),
                None => out.push_str(&rest[at..=at + end]),
            }
            rest = &rest[at + end + 1..];
        }
        out.push_str(rest);
        out
    }

    fn escape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                c if (c as u32) < 0x20 => out.push_str(&format!("&#{};", c as u32)),
                c => out.push(c),
            }
        }
        out
    }

    pub fn write_entries(entries: &BTreeMap<String, String>) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\n\
             <!DOCTYPE map SYSTEM \"http://java.sun.com/dtd/preferences.dtd\">\n\
             <map MAP_XML_VERSION=\"1.0\">\n",
        );
        for (key, value) in entries {
            out.push_str(&format!(
                "  <entry key=\"{}\" value=\"{}\"/>\n",
                escape(key),
                escape(value)
            ));
        }
        out.push_str("</map>\n");
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn entries_round_trip_through_the_java_xml_format() {
            let mut entries = BTreeMap::new();
            entries.insert(
                "redmine.uri".to_owned(),
                "https://r.example/?a=1&b=2".to_owned(),
            );
            entries.insert(
                "lucca.absenceTargets".to_owned(),
                r#"{"Jour férié":{"issueId":978}}"#.to_owned(),
            );
            assert_eq!(entries, parse_entries(&write_entries(&entries)));
        }

        #[test]
        fn reads_a_file_written_by_java() {
            let text = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\n\
                <!DOCTYPE map SYSTEM \"http://java.sun.com/dtd/preferences.dtd\">\n\
                <map MAP_XML_VERSION=\"1.0\">\n  <entry key=\"redmine.dailyHours\" value=\"7.0\"/>\n\
                <entry key=\"q\" value=\"&quot;x&quot; &lt;y&gt;\"/>\n</map>\n";
            let entries = parse_entries(text);
            assert_eq!(Some(&"7.0".to_owned()), entries.get("redmine.dailyHours"));
            assert_eq!(Some(&"\"x\" <y>".to_owned()), entries.get("q"));
        }
    }
}

/// `WindowsPreferences` escaping: `/` before capitals, `\` for `/`, `//` for `\`, and `/uXXXX` in values for
/// characters outside printable ASCII (names with such characters use another scheme the app never needs).
#[cfg_attr(not(windows), allow(dead_code))]
mod windows_names {
    pub fn to_windows_name(name: &str) -> String {
        escape(name, false)
    }

    pub fn to_windows_value(value: &str) -> String {
        escape(value, true)
    }

    fn escape(text: &str, unicode_escapes: bool) -> String {
        let mut out = String::with_capacity(text.len());
        for unit in text.encode_utf16() {
            match char::from_u32(unit.into()) {
                Some(c) if (0x20..=0x7f).contains(&unit) => match c {
                    '\\' => out.push_str("//"),
                    '/' => out.push('\\'),
                    'A'..='Z' => {
                        out.push('/');
                        out.push(c);
                    }
                    c => out.push(c),
                },
                _ if unicode_escapes => out.push_str(&format!("/u{unit:04x}")),
                _ => out.push(char::from_u32(unit.into()).unwrap_or('?')),
            }
        }
        out
    }

    pub fn from_windows_value(value: &str) -> String {
        let mut units: Vec<u16> = Vec::with_capacity(value.len());
        let chars: Vec<char> = value.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '/' if chars.get(i + 1) == Some(&'/') => {
                    units.push('\\' as u16);
                    i += 2;
                }
                '/' if chars.get(i + 1) == Some(&'u') && i + 6 <= chars.len() => {
                    let hex: String = chars[i + 2..i + 6].iter().collect();
                    match u16::from_str_radix(&hex, 16) {
                        Ok(unit) => units.push(unit),
                        Err(_) => units.extend("/u".encode_utf16().chain(hex.encode_utf16())),
                    }
                    i += 6;
                }
                '/' if chars.get(i + 1).is_some() => {
                    units.extend(chars[i + 1].to_string().encode_utf16());
                    i += 2;
                }
                '\\' => {
                    units.push('/' as u16);
                    i += 1;
                }
                c => {
                    units.extend(c.to_string().encode_utf16());
                    i += 1;
                }
            }
        }
        String::from_utf16_lossy(&units)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn names_escape_capitals_and_slashes_as_java_does() {
            assert_eq!("redmine.api/Key", to_windows_name("redmine.apiKey"));
            assert_eq!("a\\b//c", to_windows_name("a/b\\c"));
        }

        #[test]
        fn values_round_trip_including_accents() {
            let value = r#"{"Jour férié":{"issueSubject":"JOURS FERIES"}} https://x/y"#;
            let stored = to_windows_value(value);
            assert!(stored.contains("/u00e9"), "{stored}");
            assert_eq!(value, from_windows_value(&stored));
        }
    }
}
