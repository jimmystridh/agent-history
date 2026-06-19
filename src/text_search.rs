#[derive(Debug, Clone)]
pub(crate) struct CaseInsensitiveQuery {
    normalized: String,
}

impl CaseInsensitiveQuery {
    pub(crate) fn new(query: &str) -> Self {
        Self {
            normalized: query.to_lowercase(),
        }
    }

    pub(crate) fn matches(&self, haystack: &str) -> bool {
        haystack.to_lowercase().contains(&self.normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_text_with_different_case() {
        let query = CaseInsensitiveQuery::new("world");

        assert!(query.matches("Hello WORLD"));
    }

    #[test]
    fn rejects_text_without_query() {
        let query = CaseInsensitiveQuery::new("needle");

        assert!(!query.matches("haystack"));
    }
}
