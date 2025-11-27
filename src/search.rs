use ropey::Rope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    Simple,
    CaseInsensitive,
    Regex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub start_byte: usize,
    pub end_byte: usize,
}

pub fn find_all(haystack: &Rope, needle: &str, kind: MatchKind) -> Vec<SearchResult> {
    if needle.is_empty() {
        return Vec::new();
    }

    match kind {
        MatchKind::Simple => simple_search(haystack, needle),
        MatchKind::CaseInsensitive => simple_search(haystack, &needle.to_lowercase()),
        MatchKind::Regex => regex_search(haystack, needle),
    }
}

fn simple_search(haystack: &Rope, needle: &str) -> Vec<SearchResult> {
    let hay = haystack.to_string();
    let mut results = Vec::new();
    let mut start = 0;
    while let Some(idx) = hay[start..].find(needle) {
        let global_start = start + idx;
        results.push(SearchResult {
            start_byte: global_start,
            end_byte: global_start + needle.len(),
        });
        start = global_start + needle.len();
    }
    results
}

fn regex_search(haystack: &Rope, pattern: &str) -> Vec<SearchResult> {
    let Ok(re) = regex::Regex::new(pattern) else {
        return Vec::new();
    };
    let text = haystack.to_string();
    re.find_iter(&text)
        .map(|m| SearchResult {
            start_byte: m.start(),
            end_byte: m.end(),
        })
        .collect()
}
