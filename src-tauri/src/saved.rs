//! Saves what was found as a table, and reads it again. The columns have the names that WinDirStat uses.
use crate::scan::{Folder, Sum};
use chrono::DateTime;
use serde_json::{json, Value};
use std::collections::HashMap;

const COLUMNS: [&str; 7] = ["Name", "Files", "Folders", "Logical Size", "Physical Size", "Attributes", "Last Change"];
const LETTERS: [(char, u32); 9] =
    [('R', 0x1), ('H', 0x2), ('S', 0x4), ('D', 0x10), ('A', 0x20), ('P', 0x200), ('C', 0x800), ('O', 0x1000), ('E', 0x4000)];

fn letters(attributes: u32, folder: bool) -> String {
    let set = attributes | if folder { 0x10 } else { 0 };
    LETTERS.iter().filter(|(_, bit)| set & bit != 0).map(|(c, _)| c).collect()
}

fn time(seconds: u32) -> String {
    DateTime::from_timestamp(seconds.into(), 0)
        .filter(|_| seconds > 0)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

fn field(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// `start` is the full path of the folder.
pub fn write(folder: &Folder, start: &str, separator: char, as_json: bool) -> String {
    let start = start.trim_end_matches(separator);
    let mut rows = Vec::new();
    let mut row = |path: String, folder: bool, s: Sum| {
        let values = (s.files, s.folders, s.logical, s.size, letters(s.attributes, folder), time(s.changed));
        if as_json {
            let list = [
                json!(path),
                json!(values.0),
                json!(values.1),
                json!(values.2),
                json!(values.3),
                json!(values.4),
                json!(values.5),
            ];
            rows.push(Value::Object(COLUMNS.map(String::from).into_iter().zip(list).collect()).to_string());
        } else {
            let (files, folders, logical, size, attributes, time) = values;
            rows.push(format!("{},{files},{folders},{logical},{size},{attributes},{time}", field(&path)));
        }
    };
    row(format!("{start}{separator}"), true, folder.sum());
    folder.each(&mut Vec::new(), &mut |above, name, folder, sum| {
        let mut path = start.to_string();
        for part in above.iter().chain([&name]) {
            path.push(separator);
            path.push_str(part);
        }
        row(path, folder.is_some(), sum);
    });
    if as_json {
        format!("[\n{}\n]\n", rows.join(",\n"))
    } else {
        // The mark tells a spreadsheet which letters these are.
        format!("\u{feff}{}\r\n{}\r\n", COLUMNS.join(","), rows.join("\r\n"))
    }
}

/// Any table, of which the first row has the names of the columns.
pub fn table_text(rows: &[Vec<String>], as_json: bool) -> String {
    if as_json {
        let Some((names, rows)) = rows.split_first() else { return "[]\n".into() };
        let object =
            |row: &Vec<String>| Value::Object(names.iter().cloned().zip(row.iter().map(|v| json!(v))).collect()).to_string();
        return format!("[\n{}\n]\n", rows.iter().map(object).collect::<Vec<_>>().join(",\n"));
    }
    let line = |row: &Vec<String>| row.iter().map(|v| field(v)).collect::<Vec<_>>().join(",") + "\r\n";
    format!("\u{feff}{}", rows.iter().map(line).collect::<String>())
}

fn table(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Gives the path of the folder that was saved, and what was in it.
pub fn read(text: &str) -> Result<(String, Folder), String> {
    const WRONG: &str = "This file is no saved list.";
    let text = text.trim_start_matches('\u{feff}');
    let rows: Vec<HashMap<String, String>> = if text.trim_start().starts_with('[') {
        let list: Vec<HashMap<String, Value>> = serde_json::from_str(text).map_err(|_| WRONG)?;
        let plain = |v: Value| v.as_str().map_or_else(|| v.to_string(), Into::into);
        list.into_iter().map(|row| row.into_iter().map(|(k, v)| (k, plain(v))).collect()).collect()
    } else {
        let mut rows = table(text).into_iter();
        let names = rows.next().ok_or(WRONG)?;
        rows.map(|row| names.iter().cloned().zip(row).collect()).collect()
    };
    let path = |row: &HashMap<String, String>| row.get("Name").cloned().filter(|_| row.contains_key("Logical Size"));
    let start = rows.first().and_then(path).ok_or(WRONG)?;
    let ends = |c: char| c == '\\' || c == '/';
    let bare = start.trim_end_matches(ends);
    let mut tree = Folder::default();
    for row in &rows[1..] {
        let Some(path) = path(row) else { continue };
        let text = |name: &str| row.get(name).map(String::as_str).unwrap_or_default();
        let number = |name: &str| text(name).parse::<u64>().unwrap_or(0);
        let attributes = text("Attributes");
        // Folders come back by themselves, from the files in them.
        let Some(rest) = path.strip_prefix(bare).filter(|_| !attributes.contains('D')) else { continue };
        let mut parts: Vec<&str> = rest.split(ends).filter(|p| !p.is_empty()).collect();
        let Some(name) = parts.pop() else { continue };
        let sum = Sum {
            size: number("Physical Size"),
            logical: number("Logical Size"),
            changed: DateTime::parse_from_rfc3339(text("Last Change"))
                .ok()
                .and_then(|t| u32::try_from(t.timestamp()).ok())
                .unwrap_or(0),
            attributes: LETTERS.iter().filter(|(c, _)| attributes.contains(*c)).map(|(_, bit)| bit).sum(),
            ..Sum::default()
        };
        tree.add(&parts, name, &sum);
    }
    tree.add_up_all();
    Ok((start, tree))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_back_the_same() {
        let mut tree = Folder::default();
        let sum = |size| Sum { size, logical: size + 1, changed: 1_700_000_000, attributes: 0x22, ..Sum::default() };
        tree.add(&["a", "b"], "x, \"y\".txt", &sum(5));
        tree.add(&["a"], "z", &sum(7));
        tree.add(&[], "top", &sum(9));
        tree.add_up_all();
        for as_json in [false, true] {
            let (start, back) = read(&write(&tree, "C:\\Data", '\\', as_json)).unwrap();
            assert_eq!(start, "C:\\Data\\");
            assert_eq!(back.sum(), tree.sum());
            let inside = back.browse(&["a".into(), "b".into()]).unwrap();
            assert_eq!((inside.items[0].name.as_str(), inside.items[0].attributes), ("x, \"y\".txt", 0x22));
        }
        for wrong in ["", "oops", "[1]", "a,b\n1,2\n"] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }
}
