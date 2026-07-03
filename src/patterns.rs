pub fn image_matches_any(image: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|pattern| wildcard_match(pattern, image))
}

pub fn filter_allowed_patterns(requested: &[String], allowed: &[String]) -> Vec<String> {
    requested
        .iter()
        .filter(|image| image_matches_any(image, allowed))
        .cloned()
        .collect()
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }

    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == value;
    }

    let mut remainder = value;

    if let Some(first) = parts.first().filter(|first| !first.is_empty()) {
        let Some(stripped) = remainder.strip_prefix(first) else {
            return false;
        };
        remainder = stripped;
    }

    let middle_start = usize::from(!parts.first().is_some_and(|part| part.is_empty()));
    let middle_end = parts.len() - usize::from(!parts.last().is_some_and(|part| part.is_empty()));

    for part in &parts[middle_start..middle_end] {
        if part.is_empty() {
            continue;
        }

        let Some(index) = remainder.find(part) else {
            return false;
        };
        remainder = &remainder[index + part.len()..];
    }

    if let Some(last) = parts.last().filter(|last| !last.is_empty()) {
        return remainder.ends_with(last);
    }

    true
}

#[cfg(test)]
mod tests {
    use super::wildcard_match;

    #[test]
    fn wildcard_match_handles_adjacent_stars() {
        assert!(wildcard_match(
            "ghcr.io/**/api:*",
            "ghcr.io/averyanalex/api:main"
        ));
    }
}
