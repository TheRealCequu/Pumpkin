//! Paths like `commands.overrides.tp.enabled`. A name with a dot in it stands in quotes.

/// Splits a path into its names. `None` if a quote is open or a name is missing.
pub fn split(path: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let mut rest = path;
    loop {
        let name;
        if let Some(quoted) = rest.strip_prefix('"') {
            (name, rest) = quoted.split_once('"')?;
            if !rest.is_empty() && !rest.starts_with('.') {
                return None;
            }
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            (name, rest) = rest.split_at(end);
            if name.is_empty() {
                return None;
            }
        }
        names.push(name.to_string());
        match rest.strip_prefix('.') {
            Some(more) => rest = more,
            None => return Some(names),
        }
    }
}

/// The path with these names.
pub fn join(names: &[String]) -> String {
    let mut path = String::new();
    for name in names {
        if !path.is_empty() {
            path.push('.');
        }
        if name.is_empty() || name.contains(['.', '"', ' ']) {
            path.push('"');
            path.push_str(name);
            path.push('"');
        } else {
            path.push_str(name);
        }
    }
    path
}
