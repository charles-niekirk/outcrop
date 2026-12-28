//! Words: looked up by key, so that they can be translated.

use std::{
    collections::hash_map::Entry,
    fmt::{self, Write as _},
    fs::File,
    io::Read as _,
    path::{Path, PathBuf},
};

use outcrop_types::{Error, Result};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::de::{Deserializer, MapAccess, Visitor};

/// Limits that keep a damaged or hostile pack from using unbounded memory.
const MAX_FILE_BYTES: u64 = 1 << 20;
const MAX_KEY_BYTES: usize = 128;
const MAX_TEXT_BYTES: usize = 4096;
/// Keys that have been reported as missing. Beyond this many, others go unreported.
const MAX_MISSING: usize = 1024;

/// The language that every pack has to have. What another one lacks is taken from it.
const FALLBACK: &str = "en";

/// Something to write on the screen. A `&str` becomes the text of that key.
///
/// ```
/// use outcrop_ui::{Text, key, raw};
/// let play: Text = "menu.play".into();
/// // With `"menu.players": "{0} of {1} players"`:
/// let players = key("menu.players").with(&[3.into(), 8.into()]);
/// // What the player has typed is not looked up.
/// let world = raw("My world");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Text<'a> {
    pub(crate) source: Source<'a>,
    args: &'a [Arg<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source<'a> {
    Key(&'a str),
    Raw(&'a str),
}

/// What goes into the place of `{0}` to `{9}` in a text.
#[derive(Clone, Copy, Debug)]
pub enum Arg<'a> {
    Number(i64),
    /// As it is, such as the name of a world.
    Raw(&'a str),
    /// The text of this key.
    Key(&'a str),
}

/// The text of a key.
pub const fn key(key: &str) -> Text<'_> {
    Text {
        source: Source::Key(key),
        args: &[],
    }
}

/// Text that is the same in every language: names that players chose, and numbers.
pub const fn raw(text: &str) -> Text<'_> {
    Text {
        source: Source::Raw(text),
        args: &[],
    }
}

impl<'a> Text<'a> {
    /// Fills in `{0}`, `{1}` and so on. Only for the text of a key.
    pub const fn with(self, args: &'a [Arg<'a>]) -> Self {
        Self {
            source: self.source,
            args,
        }
    }
}

impl<'a> From<&'a str> for Text<'a> {
    fn from(text: &'a str) -> Self {
        key(text)
    }
}

impl From<i64> for Arg<'_> {
    fn from(number: i64) -> Self {
        Self::Number(number)
    }
}

impl From<i32> for Arg<'_> {
    fn from(number: i32) -> Self {
        Self::Number(number.into())
    }
}

/// The texts of one language.
#[derive(Clone, Debug, Default)]
pub struct Lang {
    texts: FxHashMap<Box<str>, Box<str>>,
    missing: FxHashSet<Box<str>>,
}

impl Lang {
    /// Reads `lang/<language>.ron` of every pack, and `lang/en.ron` for what is missing there. A
    /// pack without that file is fine.
    pub fn load(packs: &[PathBuf], language: &str) -> Result<Self> {
        // It becomes part of a path and may come from a settings file.
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if language.is_empty() || language.len() > 16 || !language.chars().all(is_name) {
            return Err(Error::Content {
                file: "lang".to_owned(),
                message: format!("{language:?} is not the name of a language"),
            });
        }
        let mut lang = Self::default();
        let mut found = false;
        for name in [language, FALLBACK] {
            let mut texts = FxHashMap::default();
            for pack in packs {
                let path = pack.join("lang").join(name).with_extension("ron");
                if path.try_exists().map_err(|e| io_error(&path, e))? {
                    read(&path, &mut texts)?;
                    found = true;
                }
            }
            for (key, text) in texts {
                lang.texts.entry(key).or_insert(text);
            }
            if language == FALLBACK {
                break;
            }
        }
        if !found {
            tracing::warn!("no pack has texts, so their keys are shown");
        }
        Ok(lang)
    }

    /// Adds the texts of a RON map, as it is in a file. `name` is for error messages.
    pub fn add(&mut self, name: &str, ron: &str) -> Result<()> {
        parse(name, ron, &mut self.texts)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.texts.get(key).map(AsRef::as_ref)
    }

    /// All keys and texts, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.texts.iter().map(|(key, text)| (&**key, &**text))
    }

    /// The text of the key, or the key itself, which gets noticed.
    fn look_up<'a>(&'a mut self, key: &'a str) -> &'a str {
        match self.texts.get(key) {
            Some(text) => text,
            None => {
                if self.missing.len() < MAX_MISSING && !self.missing.contains(key) {
                    tracing::warn!("no text for the key {key:?}");
                    self.missing.insert(key.into());
                }
                key
            }
        }
    }

    /// Writes the text with everything filled in behind what is in `out`.
    pub(crate) fn write(&mut self, text: Text<'_>, out: &mut String) {
        let template = match text.source {
            Source::Raw(raw) => return out.push_str(raw),
            Source::Key(key) => key,
        };
        if text.args.is_empty() {
            return out.push_str(self.look_up(template));
        }
        // An argument may be looked up while the template is read, so the template goes by
        // position in `out`: it is put there first and taken away again at the end.
        let start = out.len();
        out.push_str(self.look_up(template));
        let end = out.len();
        let mut at = start;
        while at < end {
            let rest = &out.as_bytes()[at..end];
            let arg = match rest {
                [b'{', digit @ b'0'..=b'9', b'}', ..] => text.args.get(usize::from(digit - b'0')),
                _ => None,
            };
            match arg {
                Some(&Arg::Number(number)) => {
                    // Writing to a string cannot fail.
                    let _ = write!(out, "{number}");
                }
                Some(&Arg::Raw(raw)) => out.push_str(raw),
                Some(&Arg::Key(key)) => out.push_str(self.look_up(key)),
                None => {
                    let next = out[at..end].chars().next();
                    let next = next.expect("`at` is before `end` and between two characters");
                    out.push(next);
                    at += next.len_utf8();
                    continue;
                }
            }
            at += 3;
        }
        out.drain(start..end);
    }
}

fn io_error(path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

fn content_error(file: &str, message: impl Into<String>) -> Error {
    Error::Content {
        file: file.to_owned(),
        message: message.into(),
    }
}

/// The bytes of a file of a pack, if there are at most `limit`.
pub(crate) fn read_bytes(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let name = path.display().to_string();
    // Checked before opening: a pipe would block and a device never ends.
    let info = std::fs::metadata(path).map_err(|e| io_error(path, e))?;
    if !info.is_file() {
        return Err(content_error(&name, "not a file"));
    }
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io_error(path, e))?;
    if bytes.len() as u64 > limit {
        return Err(content_error(&name, format!("larger than {limit} bytes")));
    }
    Ok(bytes)
}

type Texts = FxHashMap<Box<str>, Box<str>>;

fn read(path: &Path, into: &mut Texts) -> Result<()> {
    let name = path.display().to_string();
    let bytes = read_bytes(path, MAX_FILE_BYTES)?;
    let text = String::from_utf8(bytes).map_err(|_| content_error(&name, "not valid UTF-8"))?;
    parse(&name, &text, into)
}

fn parse(name: &str, ron: &str, into: &mut Texts) -> Result<()> {
    let entries: Entries = ron::from_str(ron)
        .map_err(|e| content_error(name, format!("{} at {}", e.code, e.span.start)))?;
    for (key, text) in entries.0 {
        let is_key = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.".contains(c);
        if key.is_empty() || key.len() > MAX_KEY_BYTES || !key.chars().all(is_key) {
            let message = format!(
                "key {key:?}: a key is 1 to {MAX_KEY_BYTES} of `a`-`z`, `0`-`9`, `_` and `.`"
            );
            return Err(content_error(name, message));
        }
        if text.len() > MAX_TEXT_BYTES {
            let message = format!("key {key:?}: the text is longer than {MAX_TEXT_BYTES} bytes");
            return Err(content_error(name, message));
        }
        match into.entry(key.into()) {
            Entry::Vacant(slot) => slot.insert(text.into()),
            Entry::Occupied(slot) => {
                let message = format!("key {:?} has a text already", slot.key());
                return Err(content_error(name, message));
            }
        };
    }
    Ok(())
}

/// A map that keeps repeated keys, which a map type would silently merge.
struct Entries(Vec<(String, String)>);

impl<'de> serde::Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntriesVisitor;

        impl<'de> Visitor<'de> for EntriesVisitor {
            type Value = Entries;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map from key to text, `{ \"menu.play\": \"Play\", }`")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }

        deserializer.deserialize_map(EntriesVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn lang(ron: &str) -> Lang {
        let mut lang = Lang::default();
        lang.add("test", ron).unwrap();
        lang
    }

    fn written(lang: &mut Lang, text: Text<'_>) -> String {
        // It writes behind what is there.
        let mut out = "> ".to_owned();
        lang.write(text, &mut out);
        out.strip_prefix("> ").unwrap().to_owned()
    }

    #[test]
    fn arguments_are_filled_in_wherever_they_stand() {
        let mut lang = lang(
            r#"{ "a": "{1} of {0}, ünd {1}", "mode": "Mode: {0}", "free": "Creative {0}", "odd": "{2} {x} {" }"#,
        );
        let args = [8.into(), Arg::Raw("{0}")];
        assert_eq!(
            written(&mut lang, key("a").with(&args)),
            "{0} of 8, ünd {0}"
        );
        // The text of an argument is not a template.
        let mode = [Arg::Key("free")];
        assert_eq!(
            written(&mut lang, key("mode").with(&mode)),
            "Mode: Creative {0}"
        );
        // What nothing is given for stays, so that the mistake can be seen.
        assert_eq!(written(&mut lang, key("odd").with(&args)), "{2} {x} {");
        assert_eq!(written(&mut lang, raw("mode")), "mode");
    }

    #[test]
    fn a_missing_key_shows_itself_and_is_remembered_once() {
        let mut lang = Lang::default();
        for _ in 0..3 {
            assert_eq!(written(&mut lang, "no.such.key".into()), "no.such.key");
        }
        assert_eq!(lang.missing.len(), 1);
        for i in 0..2 * MAX_MISSING {
            written(&mut lang, key(&format!("no.{i}")));
        }
        assert_eq!(lang.missing.len(), MAX_MISSING);
    }

    #[test]
    fn mistakes_name_the_file_and_the_key() {
        let long = format!("{{ \"a\": \"{}\" }}", "x".repeat(MAX_TEXT_BYTES + 1));
        for (ron, expected) in [
            (r#"{ "a": "1", "a": "2" }"#, "\"a\" has a text already"),
            (r#"{ "A b": "1" }"#, "\"A b\""),
            (r#"{ "": "1" }"#, "a key is"),
            (r#"{ "a": 1 }"#, "at 1:7"),
            ("[1", "test"),
            (long.as_str(), "longer than"),
        ] {
            let error = Lang::default().add("test", ron).unwrap_err().to_string();
            assert!(error.contains("test"), "{error}");
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn another_language_falls_back_to_english() {
        let root = tempfile::tempdir().unwrap();
        let packs = ["one", "two"].map(|pack| root.path().join(pack));
        let file = |pack: &Path, name: &str, text: &str| {
            std::fs::create_dir_all(pack.join("lang")).unwrap();
            std::fs::write(pack.join("lang").join(name), text).unwrap();
        };
        file(&packs[0], "en.ron", r#"{ "yes": "Yes", "no": "No" }"#);
        file(&packs[0], "de.ron", r#"{ "yes": "Ja" }"#);
        // One without any is fine.
        let lang = Lang::load(&packs, "de").unwrap();
        assert_eq!(lang.get("yes"), Some("Ja"));
        assert_eq!(lang.get("no"), Some("No"));
        assert_eq!(Lang::load(&packs, "en").unwrap().get("yes"), Some("Yes"));

        file(&packs[1], "en.ron", r#"{ "no": "Nope" }"#);
        assert!(Lang::load(&packs, "en").is_err(), "two packs, one key");
        for name in ["", "../en", "en/", "a.b", &"a".repeat(17)] {
            assert!(Lang::load(&packs, name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_file_that_is_too_large_or_not_text_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        let packs = [root.path().to_owned()];
        let file = root.path().join("lang/en.ron");
        std::fs::create_dir(root.path().join("lang")).unwrap();
        for bytes in [vec![b' '; MAX_FILE_BYTES as usize + 1], vec![0xFF, 0xFE]] {
            std::fs::write(&file, bytes).unwrap();
            let error = Lang::load(&packs, "en").unwrap_err().to_string();
            assert!(error.contains("en.ron"), "{error}");
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(Lang::load(&packs, "en").is_err());
    }

    proptest! {
        #[test]
        fn no_file_makes_it_panic(ron in ".{0,200}", entry in "[a-z{}0-9 é\"\\\\]{0,40}") {
            let _ = Lang::default().add("test", &ron);
            let mut lang = Lang::default();
            if lang.add("test", &format!("{{ \"a\": {entry:?} }}")).is_ok() {
                written(&mut lang, key("a").with(&[Arg::Key("a"), 5.into()]));
            }
        }
    }
}
