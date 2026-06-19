pub(crate) fn pad(s: &str, width: usize) -> String {
    let char_count = s.chars().count();
    if char_count > width {
        if width == 0 {
            return String::new();
        }
        if width == 1 {
            return "…".to_string();
        }
        let truncated: String = s.chars().take(width - 1).collect();
        return format!("{}…", truncated);
    }

    let mut out = String::with_capacity(width);
    out.push_str(s);
    for _ in 0..(width - char_count) {
        out.push(' ');
    }
    out
}

fn ellipsize_start(segment: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".to_string();
    }
    let suffix: String = segment
        .chars()
        .rev()
        .take(width - 1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{}", suffix)
}

pub(crate) fn format_path_cell(path: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".to_string();
    }
    if path.is_empty() {
        return String::new();
    }

    let mut normalized = path.replace('\\', "/");
    if normalized != "/" {
        normalized = normalized.trim_end_matches('/').to_string();
    }

    if char_width(&normalized) <= width {
        return normalized;
    }

    let mut remainder: &str = &normalized;
    let mut root: Option<String> = None;
    if let Some(rest) = normalized.strip_prefix("~/") {
        root = Some("~".to_string());
        remainder = rest;
    } else if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' {
        let drive = &normalized[..2];
        root = Some(drive.to_string());
        remainder = normalized[2..].trim_start_matches('/');
    } else if let Some(rest) = normalized.strip_prefix('/') {
        root = Some("/".to_string());
        remainder = rest;
    }

    let mut components: Vec<&str> = if remainder.is_empty() {
        Vec::new()
    } else {
        remainder.split('/').filter(|s| !s.is_empty()).collect()
    };

    let last_original = if let Some(last) = components.pop() {
        last.to_string()
    } else if let Some(root) = &root {
        root.clone()
    } else {
        normalized.clone()
    };

    let mut segments: Vec<PathSegment> = Vec::new();
    if let Some(root) = root {
        if !components.is_empty() || last_original != root {
            segments.push(PathSegment::root(&root));
        }
    }
    for component in components {
        segments.push(PathSegment::component(component));
    }

    if segments.is_empty() {
        let last_len = char_width(&last_original);
        if last_len <= width {
            return last_original;
        }
        return ellipsize_start(&last_original, width);
    }

    let mut collapsed_prefix = false;

    loop {
        let prefix_len: usize = segments.iter().map(PathSegment::current_len).sum();
        let total_len = prefix_len + char_width(&last_original);
        if total_len <= width {
            return combine_segments(&segments, &last_original);
        }

        let mut best_idx: Option<usize> = None;
        let mut best_reduction: usize = 0;
        for (idx, segment) in segments.iter().enumerate() {
            if let Some(reduction) = segment.reduction_if_shrunk() {
                if reduction > best_reduction {
                    best_reduction = reduction;
                    best_idx = Some(idx);
                }
            }
        }

        if let Some(idx) = best_idx {
            segments[idx].shrink();
            continue;
        }

        if !collapsed_prefix && !segments.is_empty() {
            if segments.len() > 1 {
                segments = vec![segments[0].clone(), PathSegment::literal("…/")];
            } else {
                segments = vec![PathSegment::literal("…/")];
            }
            collapsed_prefix = true;
            continue;
        }

        if prefix_len >= width {
            return ellipsize_start(&normalized, width);
        }

        let allowed = width - prefix_len;
        if allowed == 0 {
            return ellipsize_start(&last_original, width);
        }

        let new_last = if char_width(&last_original) <= allowed {
            last_original.clone()
        } else {
            ellipsize_start(&last_original, allowed)
        };

        if char_width(&new_last) + prefix_len <= width {
            if char_width(&new_last) <= 1 {
                return ellipsize_start(&normalized, width);
            }
            return combine_segments(&segments, &new_last);
        }

        return ellipsize_start(&normalized, width);
    }
}

fn char_width(s: &str) -> usize {
    s.chars().count()
}

#[derive(Clone)]
struct PathSegment {
    variants: Vec<String>,
    index: usize,
}

impl PathSegment {
    fn root(root: &str) -> Self {
        if root == "/" {
            Self {
                variants: vec!["/".to_string()],
                index: 0,
            }
        } else {
            let mut value = root.trim_end_matches('/').to_string();
            if !value.ends_with('/') {
                value.push('/');
            }
            Self {
                variants: vec![value],
                index: 0,
            }
        }
    }

    fn component(component: &str) -> Self {
        let variants = build_component_variants(component);
        Self { variants, index: 0 }
    }

    fn literal(s: &str) -> Self {
        Self {
            variants: vec![s.to_string()],
            index: 0,
        }
    }

    fn current(&self) -> &str {
        &self.variants[self.index]
    }

    fn current_len(&self) -> usize {
        char_width(self.current())
    }

    fn reduction_if_shrunk(&self) -> Option<usize> {
        if self.index + 1 >= self.variants.len() {
            return None;
        }

        let current = char_width(&self.variants[self.index]);
        let next = char_width(&self.variants[self.index + 1]);
        (current > next).then_some(current - next)
    }

    fn shrink(&mut self) {
        if self.index + 1 < self.variants.len() {
            self.index += 1;
        }
    }
}

fn build_component_variants(component: &str) -> Vec<String> {
    if component.is_empty() {
        return vec!["/".to_string()];
    }

    let full = format!("{}/", component);
    let mut variants = vec![full.clone()];

    let chars: Vec<char> = component.chars().collect();
    let len = chars.len();
    let max_take = len.saturating_sub(1).min(3);
    let mut last_len = char_width(&full);

    for take in (1..=max_take).rev() {
        let prefix: String = chars.iter().take(take).collect();
        let candidate = format!("{}…/", prefix);
        let candidate_len = char_width(&candidate);
        if candidate_len < last_len {
            variants.push(candidate);
            last_len = candidate_len;
        }
    }

    if len > 1 {
        let mut short = String::new();
        short.push(chars[0]);
        short.push('/');
        let short_len = char_width(&short);
        if short_len < last_len {
            variants.push(short);
            last_len = short_len;
        }
    }

    let ellipsis = "…/".to_string();
    if char_width(&ellipsis) < last_len {
        variants.push(ellipsis);
    }

    variants
}

fn combine_segments(segments: &[PathSegment], last: &str) -> String {
    let mut out = String::new();
    for segment in segments {
        out.push_str(segment.current());
    }
    out.push_str(last);
    out
}

#[cfg(test)]
mod tests {
    use super::format_path_cell;

    #[test]
    fn keeps_home_prefix_for_short_paths() {
        assert_eq!(format_path_cell("~/code", 10), "~/code");
    }

    #[test]
    fn truncates_home_path_with_ellipsis() {
        assert_eq!(format_path_cell("~/projects/deep/path", 12), "~/p/de…/path");
    }

    #[test]
    fn narrows_home_path_without_root_when_needed() {
        assert_eq!(format_path_cell("~/projects/deep/path", 6), "~/…/…h");
    }

    #[test]
    fn falls_back_to_suffix_when_space_tight() {
        assert_eq!(format_path_cell("~/projects/deep/path", 3), "…th");
    }

    #[test]
    fn truncates_absolute_paths() {
        assert_eq!(format_path_cell("/Users/name/project", 12), "/U/n/project");
    }

    #[test]
    fn truncates_windows_paths() {
        assert_eq!(
            format_path_cell("C:/Users/name/project", 12),
            "C:/…/project"
        );
    }
}
