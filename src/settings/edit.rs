//! Changes single keys in config.toml text, keeping everything else (the
//! user's comments, order and own themes) exactly as it was.

/// `text` with `key = value` set inside `[table]` ("" = top level).
/// `value` is already TOML (`true`, `250`, `"glass"`, `["a"]`).
pub fn set_value(text: &str, table: &str, key: &str, value: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let entry = format!("{key} = {value}");
    let is_header = |l: &str| l.trim_start().starts_with('[') && l.contains(']');
    // The table's line range: after its header up to the next header.
    let start = if table.is_empty() {
        Some(0)
    } else {
        lines.iter().position(|l| {
            let head = l.split('#').next().unwrap_or("").trim();
            head.strip_prefix('[').and_then(|s| s.strip_suffix(']')).is_some_and(|s| name(s) == table)
        }).map(|i| i + 1)
    };
    let Some(start) = start else {
        let mut out = text.to_string();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(nl);
        }
        if !out.trim().is_empty() {
            out.push_str(nl);
        }
        out.push_str(&format!("[{table}]{nl}{entry}{nl}"));
        return out;
    };
    let mut end = start;
    let mut found = None;
    while end < lines.len() && !is_header(&lines[end]) {
        if let Some(k) = key_of(&lines[end]) {
            if k == key {
                found = Some(end);
                break;
            }
            end = value_end(&lines, end);
        }
        end += 1;
    }
    match found {
        Some(i) => {
            let last = value_end(&lines, i);
            let indent: String = lines[i].chars().take_while(|c| c.is_whitespace()).collect();
            lines.splice(i..=last, [format!("{indent}{entry}")]);
        }
        None => {
            // After the table's last non-blank line (top level: before the first table).
            let at = if table.is_empty() {
                end
            } else {
                (start..end).rev().find(|&i| !lines[i].trim().is_empty()).map_or(start, |i| i + 1)
            };
            lines.insert(at, entry);
        }
    }
    let mut out = lines.join(nl);
    out.push_str(nl);
    out
}

// Settings writes simple names, which TOML also allows in quotes.
fn name(s: &str) -> &str {
    let s = s.trim();
    ['"', '\''].into_iter().find_map(|q| s.strip_prefix(q)?.strip_suffix(q)).unwrap_or(s)
}

/// The key a `key = value` line sets, if it is one.
fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with('#') || t.starts_with('[') {
        return None;
    }
    Some(name(t.split_once('=')?.0))
}

/// The last line of the value starting on line `i` (multi-line arrays).
fn value_end(lines: &[String], i: usize) -> usize {
    let mut depth = 0i32;
    for (j, l) in lines.iter().enumerate().skip(i) {
        let v = if j == i { l.split_once('=').map_or("", |x| x.1) } else { l.as_str() };
        let mut quote = None;
        let mut chars = v.chars();
        while let Some(c) = chars.next() {
            if let Some(q) = quote {
                if q == '"' && c == '\\' {
                    chars.next();
                } else if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '"' | '\'' => quote = Some(c),
                '#' => break,
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 {
            return j;
        }
    }
    i
}

/// Why a setting wasn't saved.
#[derive(Debug)]
pub enum SaveError {
    /// The file can't be read or written: Browline was put where only
    /// administrators may write, say.
    Disk(String),
    /// The settings file would be wrong, or already is.
    Refused(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Disk(e) | SaveError::Refused(e) => f.write_str(e),
        }
    }
}

/// Sets one key in config.toml on disk (the island reloads it by itself).
/// Refuses a change the config would reject; returns the new config.
pub fn save_key(table: &str, key: &str, value: &str) -> Result<crate::config::Config, SaveError> {
    save_keys(table, &[(key, value)])
}

/// One key as it should be: its table, its name, and the value as TOML.
pub type Change = (String, String, String);

/// What was in the file before a change: `None` where the key was not there.
pub type Before = Vec<(String, String, Option<String>)>;

/// Sets several keys of one table at once.
pub fn save_keys(table: &str, keys: &[(&str, &str)]) -> Result<crate::config::Config, SaveError> {
    let all: Vec<Change> = keys.iter().map(|(k, v)| (table.to_string(), k.to_string(), v.to_string())).collect();
    save_all(&all).map(|(c, _)| c)
}

/// Sets keys of any tables at once; the new config, and how to go back.
pub fn save_all(all: &[Change]) -> Result<(crate::config::Config, Before), SaveError> {
    write_with(|old| {
        let bar: Vec<(&str, &str)> = all.iter().filter(|(t, ..)| t == "taskbar").map(|(_, k, v)| (k.as_str(), v.as_str())).collect();
        let more = first_taskbar(old, &bar);
        let more = more.into_iter().map(|(k, v)| ("taskbar".to_string(), k.to_string(), v.to_string()));
        let all: Vec<Change> = all.iter().cloned().chain(more).collect();
        let before = all.iter().map(|(t, k, _)| (t.clone(), k.clone(), value_of(old, t, k))).collect();
        (all.iter().fold(old.to_string(), |text, (t, k, v)| set_value(&text, t, k, v)), before)
    })
}

/// Puts back what a change replaced, and nothing else of the file. Gives
/// back how to do that change again.
pub fn put_back(was: &Before) -> Result<(crate::config::Config, Before), SaveError> {
    write_with(|old| {
        let before = was.iter().map(|(t, k, _)| (t.clone(), k.clone(), value_of(old, t, k))).collect();
        let text = was.iter().rev().fold(old.to_string(), |text, (t, k, v)| match v {
            Some(v) => set_value(&text, t, k, v),
            None => without(&text, t, k),
        });
        (text, before)
    })
}

/// Where `[table]`'s lines start and end, and where `key` is among them.
fn find_key(lines: &[String], table: &str, key: &str) -> Option<usize> {
    let mut here = table.is_empty();
    let mut i = 0;
    while i < lines.len() {
        let head = lines[i].split('#').next().unwrap_or("").trim();
        if let Some(t) = head.strip_prefix('[').and_then(|s| s.strip_suffix(']')).filter(|_| key_of(&lines[i]).is_none()) {
            here = name(t) == table && !t.starts_with('[');
        } else if let Some(k) = key_of(&lines[i]) {
            if here && k == key {
                return Some(i);
            }
            i = value_end(lines, i);
        }
        i += 1;
    }
    None
}

/// `key`'s value in `[table]` as it is written, if it is.
fn value_of(text: &str, table: &str, key: &str) -> Option<String> {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    find_key(&lines, table, key)?;
    let all = text.parse::<toml::Table>().ok()?;
    let at = if table.is_empty() { &all } else { table.split('.').try_fold(&all, |t, part| t.get(name(part))?.as_table())? };
    at.get(key).map(|v| v.to_string())
}

/// `text` without `key` in `[table]`.
fn without(text: &str, table: &str, key: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if let Some(i) = find_key(&lines, table, key) {
        let last = value_end(&lines, i);
        lines.drain(i..=last);
    }
    let mut out = lines.join(nl);
    if !out.is_empty() {
        out.push_str(nl);
    }
    out
}

/// Reads the file, changes it with `change`, and writes it whole.
fn write_with(change: impl FnOnce(&str) -> (String, Before)) -> Result<(crate::config::Config, Before), SaveError> {
    let path = crate::config::config_path();
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Locked or damaged: writing now would lose every other setting.
        Err(e) => return Err(SaveError::Disk(format!("can't read the settings: {e}"))),
    };
    let (new, before) = change(&old);
    let cfg = crate::config::parse(&new).map_err(|e| {
        let keys: Vec<String> = before.iter().map(|(t, k, _)| format!("{t}.{k}")).collect();
        SaveError::Refused(format!("refused {}: {e}", keys.join(", ")))
    })?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, &new).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| SaveError::Disk(format!("save failed: {e}")))?;
    Ok((cfg, before))
}

/// Switched on without a shape of its own yet, the taskbar gets the glasses
/// and their clock. One that is on keeps the shape it has always had.
fn first_taskbar(old: &str, keys: &[(&str, &str)]) -> Vec<(&'static str, &'static str)> {
    let on = keys.contains(&("enabled", "true"));
    let off = keys.contains(&("enabled", "false"));
    if !on && !off {
        return Vec::new();
    }
    let all = old.parse::<toml::Table>().unwrap_or_default();
    let has = |k: &str| all.get("taskbar").and_then(|t| t.get(k)).is_some() || keys.iter().any(|(key, _)| *key == k);
    let was_on = all.get("taskbar").and_then(|t| t.get("enabled")).and_then(|v| v.as_bool()) == Some(true);
    match (has("shape"), was_on) {
        (false, true) => vec![("shape", "\"notch\"")],
        (false, false) if on => {
            let new = [("shape", "\"frame\""), ("clock", "true"), ("battery", "\"panel\"")];
            new.into_iter().filter(|(k, _)| !has(k)).collect()
        }
        _ => Vec::new(),
    }
}

/// A TOML basic string.
pub fn toml_string(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => write!(out, "\\u{:04X}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A one-line TOML array of strings.
pub fn toml_array(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|s| toml_string(s)).collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_a_key_in_its_table_and_keeps_comments() {
        let t = "# mine\n[island]\n# delay\nhover_delay_ms = 250 # fast\nshape = \"hanging\"\n";
        assert_eq!(
            set_value(t, "island", "hover_delay_ms", "400"),
            "# mine\n[island]\n# delay\nhover_delay_ms = 400\nshape = \"hanging\"\n"
        );
    }

    #[test]
    fn what_was_there_is_put_back_and_the_rest_stays() {
        let t = "# mine\ntheme = \"glass\"\npanels = [\n  \"music\",\n  \"tools\",\n]\n[island]\nidle = 'both' # as I like it\n[taskbar]\nenabled = false\n";
        assert_eq!(value_of(t, "", "theme").as_deref(), Some("\"glass\""));
        assert_eq!(value_of(t, "", "panels").as_deref(), Some("[\"music\", \"tools\"]"));
        assert_eq!(value_of(t, "island", "idle").as_deref(), Some("\"both\""));
        assert_eq!(value_of(t, "", "idle"), None, "another table's");
        assert_eq!(value_of(t, "island", "enabled"), None);
        assert_eq!(without(t, "", "idle"), t);
        assert_eq!(without(t, "", "panels"), t.replace("panels = [\n  \"music\",\n  \"tools\",\n]\n", ""));
        assert_eq!(without(&set_value(t, "taskbar", "shape", "\"frame\""), "taskbar", "shape"), t);
        assert_eq!(without("a = 1", "", "a"), "");
    }

    #[test]
    fn a_taskbar_switched_on_anew_gets_the_glasses_and_another_keeps_its_shape() {
        let on = [("enabled", "true")];
        let glasses = ("shape", "\"frame\"");
        let panel = ("battery", "\"panel\"");
        assert_eq!(first_taskbar("", &on), [glasses, ("clock", "true"), panel]);
        assert_eq!(first_taskbar("[taskbar]\nclock = false\nenabled = false\n", &on), [glasses, panel]);
        assert!(first_taskbar("[taskbar]\nshape = \"island\"\n", &on).is_empty());
        assert_eq!(first_taskbar("[taskbar]\nenabled = true\n", &[("enabled", "false")]), [("shape", "\"notch\"")], "and still has it when it comes back");
        assert!(first_taskbar("", &[("enabled", "false")]).is_empty());
        assert!(first_taskbar("[taskbar]\nenabled = true\n", &[("zoom", "false")]).is_empty());
    }

    #[test]
    fn key_names_must_match_exactly() {
        let t = "[island]\nhover_delay_ms_x = 1\n";
        assert_eq!(set_value(t, "island", "hover_delay_ms", "2"), "[island]\nhover_delay_ms_x = 1\nhover_delay_ms = 2\n");
    }

    #[test]
    fn inserts_into_an_existing_table_before_the_next_one() {
        let t = "[island]\nshape = \"hanging\"\n\n[popups]\nmic = true\n";
        assert_eq!(
            set_value(t, "island", "dodge", "\"off\""),
            "[island]\nshape = \"hanging\"\ndodge = \"off\"\n\n[popups]\nmic = true\n"
        );
    }

    #[test]
    fn appends_a_missing_table() {
        assert_eq!(set_value("theme = \"glass\"\n", "music", "lyrics", "true"), "theme = \"glass\"\n\n[music]\nlyrics = true\n");
        assert_eq!(set_value("", "music", "lyrics", "true"), "[music]\nlyrics = true\n");
    }

    #[test]
    fn top_level_keys_go_before_the_first_table() {
        let t = "# hi\n[island]\nshape = \"hanging\"\n";
        assert_eq!(set_value(t, "", "theme", "\"black\""), "# hi\ntheme = \"black\"\n[island]\nshape = \"hanging\"\n");
        let t2 = "theme = \"glass\"\n[island]\n";
        assert_eq!(set_value(t2, "", "theme", "\"light\""), "theme = \"light\"\n[island]\n");
    }

    #[test]
    fn a_multi_line_array_is_replaced_whole() {
        let t = "panels = [\n  \"music\",\n  \"clipboard\",\n]\n[island]\n";
        assert_eq!(set_value(t, "", "panels", "[\"music\"]"), "panels = [\"music\"]\n[island]\n");
    }

    #[test]
    fn windows_line_endings_are_kept() {
        let t = "[island]\r\nshape = \"hanging\"\r\n";
        assert_eq!(set_value(t, "island", "shape", "\"floating\""), "[island]\r\nshape = \"floating\"\r\n");
    }

    #[test]
    fn toml_strings_are_escaped() {
        assert_eq!(toml_string(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(toml_array(&["music".into(), "taskmgr".into()]), "[\"music\", \"taskmgr\"]");
    }

    #[test]
    fn a_comment_does_not_cause_a_duplicate_table() {
        let t = "[music] # player = auto\nlyrics = false\n";
        assert_eq!(set_value(t, "music", "lyrics", "true"), "[music] # player = auto\nlyrics = true\n");
    }

    #[test]
    fn matching_keys_in_a_neighbouring_table_are_left_alone() {
        let t = "[a]\n[b] # x = 2\nx = 2\n";
        assert_eq!(set_value(t, "a", "x", "1"), "[a]\nx = 1\n[b] # x = 2\nx = 2\n");
    }

    #[test]
    fn a_spaced_header_stays_as_written() {
        let t = "[  island\t]  # layout\r\n  dodge = true\r\n";
        assert_eq!(set_value(t, "island", "dodge", "false"), "[  island\t]  # layout\r\n  dodge = false\r\n");
    }

    #[test]
    fn quoted_keys_and_table_names_can_be_changed() {
        let t = "['music']\n\"lyrics\" = false\n'player' = 'auto'\n";
        let t = set_value(t, "music", "lyrics", "true");
        assert_eq!(set_value(&t, "music", "player", "'new'"), "['music']\nlyrics = true\nplayer = 'new'\n");
    }

    #[test]
    fn literal_paths_do_not_end_an_array_early() {
        let t = "paths = [\n  'D:\\music]#demo',\n  'other',\n]\nkeep = true\n";
        assert_eq!(set_value(t, "", "paths", "[]"), "paths = []\nkeep = true\n");
    }

    #[test]
    fn escaped_quotes_and_backslashes_do_not_change_bracket_depth() {
        let t = "items = [\n  \"a\\\"]\",\n  \"tail\\\\\", # ]\n]\nkeep = 1\n";
        assert_eq!(set_value(t, "", "items", "[]"), "items = []\nkeep = 1\n");
    }

    #[test]
    fn nested_array_rows_are_not_table_headers() {
        let t = "[a]\nrows = [\n  [1, 2],\n  [3, 4],\n]\nx = 2\n[b]\nx = 7\n";
        assert_eq!(set_value(t, "a", "x", "5"), t.replacen("x = 2", "x = 5", 1));
    }

    #[test]
    fn pasted_line_breaks_and_control_bytes_round_trip_as_escapes() {
        assert_eq!(toml_string("a\r\nb\tc"), r#""a\r\nb\tc""#);
        assert_eq!(toml_string("café\u{0}\u{7f}"), r#""café\u0000\u007F""#);
        assert_eq!(toml_array(&["a\nb".into()]), r#"["a\nb"]"#);
    }
}
