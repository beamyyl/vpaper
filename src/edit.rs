//! Changing colors in config files, and only colors. Each color is a *field*: a pattern that finds
//! its line (in the right [section], skipping comments) with the value as the pattern's first
//! group. Setting a field replaces just that value, keeping the rest of the line, the file's
//! layout and everything else as it was; a missing field is added. Before a field is first
//! touched, its original values are recorded, so they can be put back exactly.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq)]
pub enum Section {
    /// anywhere in the file
    Any,
    /// before the first [header]
    Top,
    Named(String),
    /// the first of these that the file has; if none, the last one is made
    FirstOf(Vec<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Append {
    /// never add it: only change it where the file already has it
    No,
    /// this line, in the field's section
    Line(String),
    /// a string key in a JSON object file
    Json(String),
}

/// A field's new value.
#[derive(Clone)]
pub enum Value {
    Set(String),
    /// made from each occurrence's original value (the recorded one, so applying twice works
    /// from what the user had, not from what vpaper wrote)
    Map(std::rc::Rc<dyn Fn(&str) -> String>),
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Value::Set(v) => write!(f, "Set({v:?})"),
            Value::Map(_) => write!(f, "Map(..)"),
        }
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Set(s)
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Set(s.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct Field {
    /// unique in its file
    pub id: String,
    pub section: Section,
    /// regex for a whole line; group 1 is the value
    pub pattern: String,
    pub value: Value,
    pub append: Append,
}

#[derive(Clone, Debug)]
pub enum Plan {
    Fields {
        path: PathBuf,
        fields: Vec<Field>,
        /// the file has [sections]
        headers: bool,
        /// what starts a comment line
        comments: Vec<String>,
        /// make the file if it doesn't exist
        create: bool,
    },
    /// a file that is vpaper's entirely (a theme file, a generated colorscheme)
    Whole { path: PathBuf, content: String },
}

impl Plan {
    pub fn path(&self) -> &Path {
        match self {
            Plan::Fields { path, .. } | Plan::Whole { path, .. } => path,
        }
    }
}

/// What vpaper did to a file, so it can be undone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FileRecord {
    /// vpaper made the file
    #[serde(default)]
    pub created: bool,
    /// a whole file's earlier content
    #[serde(default)]
    pub original: Option<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, FieldRecord>,
    /// [sections] vpaper added
    #[serde(default)]
    pub added_sections: Vec<String>,
    /// the topmost folder vpaper made for the file, if it made any
    #[serde(default)]
    pub created_dir: Option<PathBuf>,
    #[serde(default)]
    pub headers: bool,
    #[serde(default)]
    pub comments: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FieldRecord {
    /// None: anywhere; "": before the first header; else that section
    pub section: Option<String>,
    pub pattern: String,
    /// the values it had, one per occurrence; empty: it wasn't there (vpaper added it)
    pub originals: Vec<String>,
    #[serde(default)]
    pub json_key: Option<String>,
}

/// A file as lines, with its sections.
struct Doc {
    lines: Vec<String>,
    trailing_newline: bool,
    headers: bool,
    comments: Vec<String>,
}

impl Doc {
    fn new(text: &str, headers: bool, comments: &[String]) -> Doc {
        Doc {
            lines: text.lines().map(String::from).collect(),
            trailing_newline: text.ends_with('\n') || text.is_empty(),
            headers,
            comments: comments.to_vec(),
        }
    }

    fn text(&self) -> String {
        let mut s = self.lines.join("\n");
        if self.trailing_newline && !self.lines.is_empty() {
            s.push('\n');
        }
        s
    }

    fn header(&self, i: usize) -> Option<&str> {
        if !self.headers {
            return None;
        }
        let t = self.lines[i].trim();
        (t.starts_with('[') && t.ends_with(']') && t.len() >= 2).then(|| t[1..t.len() - 1].trim())
    }

    fn is_comment(&self, i: usize) -> bool {
        let t = self.lines[i].trim_start();
        self.comments.iter().any(|c| t.starts_with(c.as_str()))
    }

    /// the section each line is in ("" before the first header)
    fn sections(&self) -> Vec<String> {
        let mut cur = String::new();
        (0..self.lines.len())
            .map(|i| {
                if let Some(h) = self.header(i) {
                    cur = h.to_string();
                }
                cur.clone()
            })
            .collect()
    }

    fn has_section(&self, name: &str) -> bool {
        (0..self.lines.len()).any(|i| self.header(i) == Some(name))
    }

    /// the lines a field is on, and where its value is in each
    fn find(&self, section: &Option<String>, re: &Regex) -> Vec<(usize, std::ops::Range<usize>)> {
        let secs = self.sections();
        (0..self.lines.len())
            .filter(|&i| self.header(i).is_none() && !self.is_comment(i))
            .filter(|&i| match section {
                None => true,
                Some(s) => secs[i] == *s,
            })
            .filter_map(|i| re.captures(&self.lines[i]).and_then(|c| c.get(1)).map(|m| (i, m.range())))
            .collect()
    }

    /// Add a line at the end of a section (making the section if needed). Returns whether a
    /// section was made.
    fn insert(&mut self, section: &Option<String>, line: String) -> bool {
        let secs = self.sections();
        let last_in = |want: &str| -> Option<usize> {
            (0..self.lines.len()).filter(|&i| secs[i] == want && (!self.lines[i].trim().is_empty() || self.header(i).is_some())).max()
        };
        match section {
            None => {
                self.lines.push(line);
                false
            }
            Some(s) if s.is_empty() => {
                // before the first header, after the last line up there
                let first_header = (0..self.lines.len()).find(|&i| self.header(i).is_some());
                match (first_header, last_in("")) {
                    (Some(_), Some(i)) => self.lines.insert(i + 1, line),
                    (Some(h), None) => self.lines.insert(h, line),
                    (None, _) => self.lines.push(line),
                }
                false
            }
            Some(s) => match last_in(s).filter(|_| self.has_section(s)) {
                Some(i) => {
                    self.lines.insert(i + 1, line);
                    false
                }
                None => {
                    if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
                        self.lines.push(String::new());
                    }
                    self.lines.push(format!("[{s}]"));
                    self.lines.push(line);
                    true
                }
            },
        }
    }
}

fn compile(p: &str) -> anyhow::Result<Regex> {
    Regex::new(p).map_err(|e| anyhow::anyhow!("bad pattern {p}: {e}"))
}

fn resolve(section: &Section, doc: &Doc) -> Option<String> {
    match section {
        Section::Any => None,
        Section::Top => Some(String::new()),
        Section::Named(s) => Some(s.clone()),
        Section::FirstOf(v) => Some(v.iter().find(|s| doc.has_section(s)).or(v.last()).cloned().unwrap_or_default()),
    }
}

/// What happened to a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Changed,
    Unchanged,
    /// the file isn't there, and this app only changes existing files
    NoFile,
    /// the file has none of the colors this app knows how to change
    NothingToChange,
}

/// mkdir -p the file's folder, remembering the topmost one it had to make
fn make_parent(path: &Path, rec: &mut FileRecord) -> anyhow::Result<()> {
    let Some(dir) = path.parent() else { return Ok(()) };
    if !dir.exists() {
        let mut top = dir;
        while let Some(up) = top.parent().filter(|u| !u.exists()) {
            top = up;
        }
        if rec.created_dir.is_none() {
            rec.created_dir = Some(top.to_path_buf());
        }
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

/// Apply a plan, recording originals into `rec` the first time each field is touched.
pub fn apply(plan: &Plan, rec: &mut FileRecord) -> anyhow::Result<Outcome> {
    match plan {
        Plan::Whole { path, content } => {
            let old = std::fs::read_to_string(path).ok();
            if rec.original.is_none() && !rec.created {
                match &old {
                    Some(o) => rec.original = Some(o.clone()),
                    None => rec.created = true,
                }
            }
            if old.as_deref() == Some(content.as_str()) {
                return Ok(Outcome::Unchanged);
            }
            make_parent(path, rec)?;
            std::fs::write(path, content)?;
            Ok(Outcome::Changed)
        }
        Plan::Fields { path, fields, headers, comments, create } => {
            let old = match std::fs::read_to_string(path) {
                Ok(t) => Some(t),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(anyhow::anyhow!("{}: {e}", path.display())),
            };
            if old.is_none() && !create {
                return Ok(Outcome::NoFile);
            }
            if old.is_none() && rec.fields.is_empty() {
                rec.created = true;
            }
            rec.headers = *headers;
            rec.comments = comments.clone();
            let text = old.clone().unwrap_or_default();
            let mut doc = Doc::new(&text, *headers, comments);
            let mut json_adds: Vec<(String, String)> = vec![];
            let mut touched = false;
            for f in fields {
                let re = compile(&f.pattern)?;
                let section = match rec.fields.get(&f.id) {
                    Some(r) => r.section.clone(),
                    None => resolve(&f.section, &doc),
                };
                let found = doc.find(&section, &re);
                if found.is_empty() && f.append == Append::No {
                    continue;
                }
                touched = true;
                rec.fields.entry(f.id.clone()).or_insert_with(|| FieldRecord {
                    section: section.clone(),
                    pattern: f.pattern.clone(),
                    originals: found.iter().map(|(i, r)| doc.lines[*i][r.clone()].to_string()).collect(),
                    json_key: match &f.append {
                        Append::Json(k) => Some(k.clone()),
                        _ => None,
                    },
                });
                if found.is_empty() {
                    match &f.append {
                        Append::Line(l) => {
                            if doc.insert(&section, l.clone())
                                && let Some(s) = &section
                                && !rec.added_sections.contains(s)
                            {
                                rec.added_sections.push(s.clone());
                            }
                        }
                        Append::Json(k) => {
                            if let Value::Set(v) = &f.value {
                                json_adds.push((k.clone(), v.clone()))
                            }
                        }
                        Append::No => {}
                    }
                } else {
                    let originals = rec.fields[&f.id].originals.clone();
                    for (k, (i, r)) in found.into_iter().enumerate() {
                        let l = &doc.lines[i];
                        let v = match &f.value {
                            Value::Set(v) => v.clone(),
                            Value::Map(m) => m(originals.get(k).map(String::as_str).unwrap_or(&l[r.clone()])),
                        };
                        doc.lines[i] = format!("{}{}{}", &l[..r.start], v, &l[r.end..]);
                    }
                }
            }
            if !touched {
                return Ok(Outcome::NothingToChange);
            }
            let mut new = doc.text();
            if !json_adds.is_empty() {
                let mut v: serde_json::Value = if new.trim().is_empty() { serde_json::json!({}) } else { serde_json::from_str(&new)? };
                let obj = v.as_object_mut().ok_or_else(|| anyhow::anyhow!("{}: not a JSON object", path.display()))?;
                for (k, val) in json_adds {
                    obj.insert(k, val.into());
                }
                new = serde_json::to_string_pretty(&v)? + "\n";
            }
            if old.as_deref() == Some(new.as_str()) {
                return Ok(Outcome::Unchanged);
            }
            make_parent(path, rec)?;
            std::fs::write(path, new)?;
            Ok(Outcome::Changed)
        }
    }
}

/// Put back what `rec` says the file had: original values where vpaper changed them, no lines
/// where it added them, no file where it made it. Anything else in the file stays as it is now.
pub fn restore(path: &Path, rec: &FileRecord) -> anyhow::Result<()> {
    if rec.created {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        // and the folders made for it, if nothing else has been put in them since
        if let Some(top) = &rec.created_dir {
            let mut dir = path.parent();
            while let Some(d) = dir.filter(|d| d.starts_with(top)) {
                if std::fs::remove_dir(d).is_err() {
                    break;
                }
                dir = d.parent();
            }
        }
        return Ok(());
    }
    if let Some(orig) = &rec.original {
        std::fs::write(path, orig)?;
        return Ok(());
    }
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(()) };
    let mut doc = Doc::new(&text, rec.headers, &rec.comments);
    let mut json_removes = vec![];
    let mut drop_lines: Vec<usize> = vec![];
    for f in rec.fields.values() {
        let re = compile(&f.pattern)?;
        let found = doc.find(&f.section, &re);
        if f.originals.is_empty() {
            match &f.json_key {
                Some(k) => json_removes.push(k.clone()),
                None => drop_lines.extend(found.iter().map(|(i, _)| *i)),
            }
        } else {
            for ((i, r), orig) in found.into_iter().zip(&f.originals) {
                let l = &doc.lines[i];
                doc.lines[i] = format!("{}{}{}", &l[..r.start], orig, &l[r.end..]);
            }
        }
    }
    drop_lines.sort_unstable();
    drop_lines.dedup();
    for i in drop_lines.into_iter().rev() {
        doc.lines.remove(i);
    }
    // sections vpaper made, now empty: gone, with the blank line before them
    for s in &rec.added_sections {
        let secs = doc.sections();
        let Some(h) = (0..doc.lines.len()).find(|&i| doc.header(i) == Some(s.as_str())) else { continue };
        let empty = (h + 1..doc.lines.len()).take_while(|&i| secs[i] == *s && doc.header(i).is_none()).all(|i| doc.lines[i].trim().is_empty());
        if empty {
            let end = (h + 1..doc.lines.len()).find(|&i| doc.header(i).is_some()).unwrap_or(doc.lines.len());
            doc.lines.drain(h..end);
            if h > 0 && h <= doc.lines.len() && doc.lines[h - 1].trim().is_empty() {
                doc.lines.remove(h - 1);
            }
        }
    }
    let mut new = doc.text();
    if !json_removes.is_empty()
        && let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&new)
        && let Some(obj) = v.as_object_mut()
    {
        for k in json_removes {
            obj.remove(&k);
        }
        new = serde_json::to_string_pretty(&v)? + "\n";
    }
    if new != text {
        std::fs::write(path, new)?;
    }
    Ok(())
}

// patterns for the usual shapes of config lines

/// `key = "value"` / `key = 'value'` (TOML strings: the quotes are part of the value, comments
/// after it aren't)
pub fn toml(key: &str) -> String {
    format!(r#"^\s*{}\s*=\s*("[^"]*"|'[^']*')"#, regex::escape(key))
}

/// `key = value` / `key=value`
pub fn ini(key: &str) -> String {
    format!(r"^\s*{}\s*=\s*(.*?)\s*$", regex::escape(key))
}

/// `key value`
pub fn spaced(key: &str) -> String {
    format!(r"^\s*{}\s+(.*?)\s*$", regex::escape(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vpaper-edit-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("file");
        std::fs::write(&p, text).unwrap();
        p
    }

    fn field(id: &str, section: Section, pattern: String, value: &str, append: Append) -> Field {
        Field { id: id.into(), section, pattern, value: value.into(), append }
    }

    #[test]
    fn toml_like_sections() {
        let text = "[font]\nsize = 11\n\n[colors.primary]\nbackground = \"#1a1b26\" # tokyo\nforeground = \"#c0caf5\"\n\n[env]\nTERM = \"x\"\n";
        let p = tmp("toml", text);
        let plan = Plan::Fields {
            path: p.clone(),
            fields: vec![
                field("bg", Section::Named("colors.primary".into()), ini("background"), "\"#000000\"", Append::Line("background = \"#000000\"".into())),
                field("red", Section::Named("colors.normal".into()), ini("red"), "\"#ff0000\"", Append::Line("red = \"#ff0000\"".into())),
                field("cur", Section::Named("colors.primary".into()), ini("cursor"), "\"#ffffff\"", Append::Line("cursor = \"#ffffff\"".into())),
            ],
            headers: true,
            comments: vec!["#".into()],
            create: false,
        };
        let mut rec = FileRecord::default();
        assert_eq!(apply(&plan, &mut rec).unwrap(), Outcome::Changed);
        let out = std::fs::read_to_string(&p).unwrap();
        // the value changed, the comment after it stayed... as part of the value: so check the start
        assert!(out.contains("background = \"#000000\""), "{out}");
        assert!(out.contains("size = 11") && out.contains("TERM = \"x\""));
        assert!(out.contains("[colors.normal]\nred = \"#ff0000\""), "{out}");
        assert!(out.contains("foreground = \"#c0caf5\"\ncursor = \"#ffffff\""), "added at the end of its section: {out}");
        // a second apply doesn't record over the originals
        let plan2 = match &plan {
            Plan::Fields { path, fields, headers, comments, create } => Plan::Fields {
                path: path.clone(),
                fields: fields.iter().map(|f| Field { value: "\"#111111\"".into(), ..f.clone() }).collect(),
                headers: *headers,
                comments: comments.clone(),
                create: *create,
            },
            _ => unreachable!(),
        };
        apply(&plan2, &mut rec).unwrap();
        assert_eq!(rec.fields["bg"].originals, vec!["\"#1a1b26\" # tokyo"]);
        // the user changes the font meanwhile
        let edited = std::fs::read_to_string(&p).unwrap().replace("size = 11", "size = 14");
        std::fs::write(&p, edited).unwrap();
        restore(&p, &rec).unwrap();
        let back = std::fs::read_to_string(&p).unwrap();
        assert_eq!(back, text.replace("size = 11", "size = 14"), "colors back, the new font kept");
    }

    #[test]
    fn repeated_keys_and_comments() {
        let text = "focus-ring {\n    active-color \"#7aa2f7\"\n    // active-color \"#ignored\"\n}\nborder {\n    active-color \"#24283b\"\n}\n";
        let p = tmp("kdl", text);
        let plan = Plan::Fields {
            path: p.clone(),
            fields: vec![field("a", Section::Any, r#"^\s*active-color\s+"(.*?)"\s*$"#.into(), "#ff00ff", Append::No)],
            headers: false,
            comments: vec!["//".into()],
            create: false,
        };
        let mut rec = FileRecord::default();
        apply(&plan, &mut rec).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert_eq!(out.matches("#ff00ff").count(), 2);
        assert!(out.contains("// active-color \"#ignored\""));
        restore(&p, &rec).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
    }

    #[test]
    fn missing_files() {
        let dir = std::env::temp_dir().join(format!("vpaper-edit-{}-new", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sub/conf");
        let mk = |create| Plan::Fields {
            path: p.clone(),
            fields: vec![field("x", Section::Any, spaced("background"), "#000000", Append::Line("background #000000".into()))],
            headers: false,
            comments: vec!["#".into()],
            create,
        };
        let mut rec = FileRecord::default();
        assert_eq!(apply(&mk(false), &mut rec).unwrap(), Outcome::NoFile);
        assert_eq!(apply(&mk(true), &mut rec).unwrap(), Outcome::Changed);
        assert!(rec.created);
        restore(&p, &rec).unwrap();
        assert!(!p.exists());
        assert!(!dir.join("sub").exists(), "the folder it made is gone");
        assert!(dir.exists(), "the one that was there stays");
        // a file with none of the colors, and nothing to add
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "width: 500;\n").unwrap();
        let plan = Plan::Fields {
            path: p.clone(),
            fields: vec![field("x", Section::Any, ini("bg"), "#000", Append::No)],
            headers: false,
            comments: vec![],
            create: false,
        };
        assert_eq!(apply(&plan, &mut FileRecord::default()).unwrap(), Outcome::NothingToChange);
    }

    #[test]
    fn top_section_and_added_sections() {
        let text = "font=Iosevka\n\n[mode=do-not-disturb]\ninvisible=1\n";
        let p = tmp("mako", text);
        let plan = Plan::Fields {
            path: p.clone(),
            fields: vec![
                field("bg", Section::Top, ini("background-color"), "#000000", Append::Line("background-color=#000000".into())),
                field("x", Section::Named("colors".into()), ini("text"), "ffffffff", Append::Line("text=ffffffff".into())),
            ],
            headers: true,
            comments: vec!["#".into()],
            create: false,
        };
        let mut rec = FileRecord::default();
        apply(&plan, &mut rec).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.starts_with("font=Iosevka\nbackground-color=#000000\n"), "{out}");
        assert!(out.ends_with("[colors]\ntext=ffffffff\n"), "{out}");
        restore(&p, &rec).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
    }

    #[test]
    fn json() {
        let text = "{\n  \"api_id\": 1,\n  \"api_hash\": \"x\"\n}";
        let p = tmp("json", text);
        let plan = Plan::Fields {
            path: p.clone(),
            fields: vec![field("cs", Section::Any, r#"^\s*"colorscheme"\s*:\s*"(.*?)""#.into(), "#ff0000:#00ff00", Append::Json("colorscheme".into()))],
            headers: false,
            comments: vec![],
            create: false,
        };
        let mut rec = FileRecord::default();
        apply(&plan, &mut rec).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["colorscheme"], "#ff0000:#00ff00");
        assert_eq!(v["api_id"], 1);
        // again: now it's a line, changed in place
        apply(&plan, &mut rec).unwrap();
        restore(&p, &rec).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v.get("colorscheme").is_none());
        assert_eq!(v["api_hash"], "x");
    }

    #[test]
    fn mapped_values_start_from_the_originals() {
        let text = "a = 1\nb = 1\na = 5\n";
        let p = tmp("map", text);
        let plan = Plan::Fields {
            path: p.clone(),
            fields: vec![Field {
                id: "a".into(),
                section: Section::Any,
                pattern: ini("a"),
                value: Value::Map(std::rc::Rc::new(|v: &str| (v.parse::<i32>().unwrap() * 10).to_string())),
                append: Append::No,
            }],
            headers: false,
            comments: vec![],
            create: false,
        };
        let mut rec = FileRecord::default();
        apply(&plan, &mut rec).unwrap();
        apply(&plan, &mut rec).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 10\nb = 1\na = 50\n");
        restore(&p, &rec).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
    }

    #[test]
    fn whole_files() {
        let p = tmp("whole", "old theme\n");
        let plan = Plan::Whole { path: p.clone(), content: "new theme\n".into() };
        let mut rec = FileRecord::default();
        apply(&plan, &mut rec).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new theme\n");
        restore(&p, &rec).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "old theme\n");
    }
}
