//! Reads and changes single settings in `server.properties`, leaving the rest of the file as it was.

/// The value of `key`. The game takes the last one when there are more.
pub fn get(file: &[u8], key: &str) -> Option<String> {
    file.split(|byte| *byte == b'\n')
        .filter_map(|line| value_of(line, key))
        .next_back()
        .map(|value| unescape(&String::from_utf8_lossy(value)))
}

/// The file with `key` set to `value`. Bytes, since older versions of the game don't write UTF-8.
pub fn set(file: &[u8], key: &str, value: &str) -> Vec<u8> {
    let setting = format!("{key}={}", escape(value)).into_bytes();
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut found = false;
    for line in file.split(|byte| *byte == b'\n') {
        if value_of(line, key).is_none() {
            lines.push(line.to_vec());
        } else if !found {
            found = true;
            lines.push(setting.clone());
        }
    }
    if !found {
        // After the last line, whether or not it ended.
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines.push(setting);
        lines.push(Vec::new());
    }

    lines.join(&b'\n')
}

fn value_of<'a>(line: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let line = line.trim_ascii();
    let rest = line.strip_prefix(key.as_bytes())?.trim_ascii_start();

    Some(
        rest.strip_prefix(b"=")
            .or_else(|| rest.strip_prefix(b":"))?
            .trim_ascii_start(),
    )
}

fn escape(value: &str) -> String {
    let mut escaped = String::new();
    let mut units = [0; 2];
    for (at, char) in value.chars().enumerate() {
        match char {
            '\\' => escaped.push_str(r"\\"),
            ' ' if at == 0 => escaped.push_str(r"\ "),
            ' '..='~' => escaped.push(char),
            _ => {
                for unit in char.encode_utf16(&mut units) {
                    escaped.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    escaped
}

fn unescape(value: &str) -> String {
    let mut units: Vec<u16> = Vec::new();
    let mut chars = value.chars();
    let mut buffer = [0; 2];
    while let Some(char) = chars.next() {
        let char = if char == '\\' {
            match chars.next() {
                Some('u') => {
                    let code: String = chars.by_ref().take(4).collect();
                    units.push(u16::from_str_radix(&code, 16).unwrap_or(0xfffd));
                    continue;
                }
                Some(char) => char,
                None => break,
            }
        } else {
            char
        };
        units.extend_from_slice(char.encode_utf16(&mut buffer));
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_change_without_touching_the_rest() {
        let file = b"#Minecraft\nmotd=\xe9t\xe9\nlevel-name = world\nlevel-seed=\n";
        assert_eq!(get(file, "level-name").as_deref(), Some("world"));
        assert_eq!(get(file, "level-seed").as_deref(), Some(""));
        assert_eq!(get(file, "level"), None);
        assert_eq!(
            set(file, "level-name", "new"),
            b"#Minecraft\nmotd=\xe9t\xe9\nlevel-name=new\nlevel-seed=\n"
        );
        assert_eq!(set(b"a=1", "b", "2"), b"a=1\nb=2\n");
        assert_eq!(set(b"a=1\n", "b", "2"), b"a=1\nb=2\n");
        assert_eq!(set(b"", "b", "2"), b"b=2\n");
        assert_eq!(set(b"b=1\nb=3", "b", "2"), b"b=2");
    }

    #[test]
    fn values_come_back_as_they_were() {
        for value in ["plain", " led", r"C:\x", "Zoë 🌍", "a=b:c#d"] {
            assert_eq!(get(&set(b"", "k", value), "k").as_deref(), Some(value));
        }
    }
}
