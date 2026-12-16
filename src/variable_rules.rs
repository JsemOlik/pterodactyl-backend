//! Checks a server's variable values against its egg's Laravel-style rules, like `required|string|max:20`.
//!
//! Eggs are shared between panels, so the rules keep Laravel's meaning: `max:20` limits a string to 20 characters,
//! but a number to 20 when the rules also say `numeric` or `integer`. Rules this panel doesn't know are skipped
//! rather than locking the server's owner out of every change.

use std::collections::HashMap;

use laravel::validation::InvalidInput;
use regex::Regex;

use crate::models::EggVariable;

/// The value each variable should have after a change: the sent value when there is one (and `editable` allows
/// changing it), or else `current`. Every value is checked, so a bad stored value surfaces too. Errors are keyed
/// `environment.{NAME}`.
pub fn resolve_environment(
    variables: &[EggVariable],
    sent: &HashMap<String, String>,
    current: impl Fn(&EggVariable) -> String,
    editable: impl Fn(&EggVariable) -> bool,
) -> Result<Vec<(u64, String)>, InvalidInput> {
    let mut errors = InvalidInput::new();
    let mut values = Vec::new();

    for variable in variables {
        let value = match sent.get(&variable.env_variable) {
            Some(value) if editable(variable) => value.clone(),
            _ => current(variable),
        };
        if let Err(message) = check(&variable.rules, &variable.name, &value) {
            errors.add(format!("environment.{}", variable.env_variable), message);
        }
        values.push((variable.id, value));
    }

    if errors.is_empty() { Ok(values) } else { Err(errors) }
}

/// Checks `value` against `rules`. The error names the variable, like Laravel's messages do.
pub fn check(rules: &str, name: &str, value: &str) -> Result<(), String> {
    let rules = parse(rules);
    let has = |rule: &str| rules.iter().any(|(key, _)| key == rule);
    let numeric = has("numeric") || has("integer") || has("int");

    if value.trim().is_empty() {
        return if has("required") {
            Err(format!("The {name} field is required."))
        } else {
            Ok(())
        };
    }

    for (rule, argument) in &rules {
        let arguments: Vec<&str> = argument.split(',').map(str::trim).collect();
        let fails = |message: String| Err::<(), String>(message);

        match rule.as_str() {
            "numeric" if number(value).is_none() => return fails(format!("The {name} field must be a number.")),
            "integer" | "int" if integer(value).is_none() => {
                return fails(format!("The {name} field must be an integer."));
            }
            // Laravel only takes 0 and 1 from a form; "true" and "false" are what admins actually type.
            "boolean" if !matches!(value, "0" | "1" | "true" | "false") => {
                return fails(format!("The {name} field must be true or false."));
            }
            "in" if !arguments.contains(&value) => return fails(format!("The selected {name} is invalid.")),
            "not_in" if arguments.contains(&value) => return fails(format!("The selected {name} is invalid.")),
            "alpha_num" if !value.chars().all(char::is_alphanumeric) => {
                return fails(format!("The {name} field must only contain letters and numbers."));
            }
            "alpha_dash" if !value.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') => {
                return fails(format!(
                    "The {name} field must only contain letters, numbers, dashes, and underscores."
                ));
            }
            "url" if !is_url(value) => return fails(format!("The {name} field must be a valid URL.")),
            "digits" | "digits_between" => {
                let length = value.chars().count();
                let (low, high) = bounds(rule, &arguments);
                if !value.chars().all(|c| c.is_ascii_digit()) || !within(length as f64, low, high) {
                    return fails(match rule.as_str() {
                        "digits" => format!("The {name} field must be {} digits.", argument),
                        _ => format!(
                            "The {name} field must be between {} and {} digits.",
                            arguments[0],
                            arguments.get(1).unwrap_or(&"")
                        ),
                    });
                }
            }
            "min" | "max" | "between" | "size" | "gt" => {
                let (low, high) = bounds(rule, &arguments);
                let (size, unit) = if numeric {
                    (number(value).unwrap_or(f64::NAN), "")
                } else {
                    (value.chars().count() as f64, " characters")
                };
                let ok = match rule.as_str() {
                    "gt" => low.is_some_and(|low| size > low),
                    _ => within(size, low, high),
                };
                if !ok {
                    return fails(match rule.as_str() {
                        "min" => format!("The {name} field must be at least {argument}{unit}."),
                        "max" => format!("The {name} field must not be greater than {argument}{unit}."),
                        "size" => format!("The {name} field must be {argument}{unit}."),
                        "gt" => format!("The {name} field must be greater than {argument}{unit}."),
                        _ => format!(
                            "The {name} field must be between {} and {}{unit}.",
                            arguments[0],
                            arguments.get(1).unwrap_or(&"")
                        ),
                    });
                }
            }
            "regex" | "not_regex" => {
                // A pattern this panel can't compile is skipped, like an unknown rule.
                if let Some(pattern) = pcre(argument)
                    && pattern.is_match(value) != (rule == "regex")
                {
                    return fails(format!("The {name} field format is invalid."));
                }
            }
            _ => {}
        }
    }

    Ok(())
}

/// Splits `a|b:1,2|regex:/x|y/` into `(name, argument)` pairs. A regex may contain `|`, so its parts are joined
/// back until the pattern is closed.
fn parse(rules: &str) -> Vec<(String, String)> {
    let mut parsed: Vec<(String, String)> = Vec::new();
    let mut open_regex = false;

    for part in rules.split('|') {
        if open_regex && let Some((_, argument)) = parsed.last_mut() {
            argument.push('|');
            argument.push_str(part);
            open_regex = !closes_pattern(argument);
            continue;
        }

        let (name, argument) = part.split_once(':').unwrap_or((part, ""));
        let name = name.trim().to_lowercase();
        open_regex = matches!(name.as_str(), "regex" | "not_regex") && !closes_pattern(argument);
        parsed.push((name, argument.to_owned()));
    }

    parsed
}

fn closes_pattern(pattern: &str) -> bool {
    let Some(rest) = pattern.strip_prefix('/') else {
        return true;
    };
    rest.trim_end_matches(|c: char| c.is_ascii_alphabetic()).ends_with('/')
}

/// Compiles a PHP pattern like `/^\d+$/i`. PHP's `$` also matches before a final newline; Rust's doesn't, which only
/// matters for values with a trailing newline.
fn pcre(pattern: &str) -> Option<Regex> {
    let delimiter = pattern.chars().next()?;
    let end = pattern.rfind(delimiter).filter(|&end| end > 0)?;
    let flags: String = pattern[end + 1..]
        .chars()
        .filter(|flag| "imsx".contains(*flag))
        .collect();
    let body = &pattern[1..end];
    let source = if flags.is_empty() {
        body.to_owned()
    } else {
        format!("(?{flags}){body}")
    };

    Regex::new(&source).ok()
}

fn bounds(rule: &str, arguments: &[&str]) -> (Option<f64>, Option<f64>) {
    let first = arguments.first().and_then(|a| a.parse().ok());
    let second = arguments.get(1).and_then(|a| a.parse().ok());
    match rule {
        "min" | "gt" => (first, None),
        "max" => (None, first),
        "size" | "digits" => (first, first),
        _ => (first, second),
    }
}

fn within(size: f64, low: Option<f64>, high: Option<f64>) -> bool {
    low.is_none_or(|low| size >= low) && high.is_none_or(|high| size <= high)
}

/// PHP's `is_numeric`: an optionally signed decimal or exponent number, with optional leading and trailing spaces.
fn number(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    let valid = !trimmed.is_empty()
        && trimmed.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
        && trimmed.chars().any(|c| c.is_ascii_digit());
    if valid { trimmed.parse().ok() } else { None }
}

/// PHP's `FILTER_VALIDATE_INT`: an optionally signed whole number, without leading zeros.
fn integer(value: &str) -> Option<i64> {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    value.parse().ok()
}

fn is_url(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| url.has_host())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(rules: &str, value: &str) -> bool {
        check(rules, "Version", value).is_ok()
    }

    #[test]
    fn required_and_empty_values() {
        assert_eq!(
            check("required|string", "Version", " ").unwrap_err(),
            "The Version field is required."
        );
        assert!(ok("nullable|string|max:20", ""));
        assert!(ok("string|max:3", ""));
    }

    #[test]
    fn sizes_are_lengths_for_strings_and_values_for_numbers() {
        assert!(ok("required|string|max:6", "latest"));
        assert_eq!(
            check("required|string|max:5", "Version", "latest").unwrap_err(),
            "The Version field must not be greater than 5 characters."
        );
        assert!(ok("required|integer|between:1024,65535", "25565"));
        assert!(!ok("required|integer|between:1024,65535", "80"));
        assert!(ok("required|numeric|max:100", "99.5"));
        assert!(!ok("required|numeric|max:100", "1000"));
        assert!(ok("required|integer|gt:0", "1"));
        assert!(!ok("required|integer|gt:0", "0"));
        assert!(ok("required|string|size:3", "abc"));
        assert!(!ok("required|string|min:32", "short"));
    }

    #[test]
    fn types() {
        assert!(ok("required|integer", "-12"));
        assert!(!ok("required|integer", "012"));
        assert!(!ok("required|integer", "1.5"));
        assert!(ok("required|numeric", "1e3"));
        assert!(!ok("required|numeric", "ten"));
        for value in ["0", "1", "true", "false"] {
            assert!(ok("required|boolean", value), "{value}");
        }
        assert!(!ok("required|boolean", "yes"));
        assert!(ok("required|url", "https://example.com/server.jar"));
        assert!(!ok("required|url", "example.com"));
        assert!(ok("required|alpha_dash", "my-world_1"));
        assert!(!ok("required|alpha_dash", "my world"));
        assert!(ok("required|alpha_num", "World1"));
        assert!(ok("required|digits_between:1,6", "123456"));
        assert!(!ok("required|digits_between:1,6", "1234567"));
        assert!(ok("required|digits:1", "7"));
    }

    #[test]
    fn lists() {
        assert!(ok("required|string|in:vanilla,paper", "paper"));
        assert!(!ok("required|string|in:vanilla,paper", "forge"));
        assert!(!ok("required|not_in:anonymous", "anonymous"));
    }

    #[test]
    fn patterns() {
        assert!(ok(r"required|regex:/^([\w\d._-]+)(\.jar)$/", "server.jar"));
        assert_eq!(
            check(r"required|regex:/^([\w\d._-]+)(\.jar)$/", "Jar", "server.zip").unwrap_err(),
            "The Jar field format is invalid."
        );
        assert!(ok(r"required|not_regex:/^\d+$/", "abc"));
        assert!(!ok(r"required|not_regex:/^\d+$/", "123"));
        // A `|` inside a pattern is part of it, not a rule separator.
        assert!(ok("required|regex:/^(a|b)$/|max:1", "b"));
        assert!(!ok("required|regex:/^(a|b)$/|max:1", "c"));
        assert!(ok("required|regex:/^ABC$/i", "abc"));
    }

    #[test]
    fn unknown_rules_are_skipped() {
        assert!(ok("required|Nullable|uuid", "anything"));
    }
}
