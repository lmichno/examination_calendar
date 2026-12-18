//! Student groups: parsing "GRUPY 5-8" / "gr. 3" markers out of event titles.

use serde::{Serialize, Serializer};
use std::fmt;

/// Highest accepted group number: guards against room numbers and typos ("gr. 122").
pub const MAX_GROUP: u8 = 30;

/// Inclusive range of group numbers, `from <= to`, both >= 1. Serializes as `"5-8"` / `"3"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupRange {
    pub from: u8,
    pub to: u8,
}

impl GroupRange {
    pub fn contains(self, g: u8) -> bool {
        (self.from..=self.to).contains(&g)
    }

    fn new(from: u32, to: u32) -> Option<GroupRange> {
        let from = u8::try_from(from).ok()?;
        let to = u8::try_from(to).ok()?;
        (from >= 1 && from <= to && to <= MAX_GROUP).then_some(GroupRange { from, to })
    }

    /// `"5"`, `"5-8"` or `"5–8"`; 0, reversed ranges and anything else are rejected.
    pub fn parse_spec(s: &str) -> Option<GroupRange> {
        let chars: Vec<char> = s.trim().chars().collect();
        match parse_numbers(&chars, 0) {
            Some((range, end)) if end == chars.len() => Some(range),
            _ => None,
        }
    }
}

impl Serialize for GroupRange {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// Where an entry's groups came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupsSource {
    Title,
    Override,
}

impl fmt::Display for GroupRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.from == self.to {
            write!(f, "{}", self.from)
        } else {
            write!(f, "{}-{}", self.from, self.to)
        }
    }
}

/// First "grupy a-b" / "grupa c" / "gr. a-b" / "gr. c" marker in `title` (case-insensitive).
pub fn parse_title(title: &str) -> Option<GroupRange> {
    let chars: Vec<char> = title.to_lowercase().chars().collect();
    (0..chars.len())
        .filter(|&i| i == 0 || !chars[i - 1].is_alphabetic())
        .filter_map(|i| marker_end(&chars, i))
        .find_map(|j| {
            parse_numbers(&chars, skip_ws(&chars, j))
                .filter(|&(_, end)| !lists_more_groups(&chars, end))
                .map(|(r, _)| r)
        })
}

/// Whether the marker goes on with more groups we cannot represent ("1-4, 7", "3 i 5", "2/3",
/// "5—8"). Such a marker is ignored, so the event is shown to everyone rather than hidden from
/// some of the groups it is for.
fn lists_more_groups(chars: &[char], end: usize) -> bool {
    let i = skip_ws(chars, end);
    let digit_at = |k: usize| {
        chars
            .get(skip_ws(chars, k))
            .is_some_and(|c| c.is_ascii_digit())
    };
    match chars.get(i) {
        Some('—' | '−' | '/' | '+' | '&') => true,
        Some(',' | ';') => digit_at(i + 1),
        Some(_) => ["i", "oraz", "lub"].iter().any(|w| {
            let w: Vec<char> = w.chars().collect();
            chars[i..].starts_with(&w)
                && chars.get(i + w.len()).is_some_and(|c| c.is_whitespace())
                && digit_at(i + w.len())
        }),
        None => false,
    }
}

/// Index just past a marker starting at `i`, if there is one.
fn marker_end(chars: &[char], i: usize) -> Option<usize> {
    let rest = &chars[i..];
    let word_end = |n: usize| rest.get(n).is_none_or(|c| !c.is_alphabetic());
    for word in ["grupy", "grupa"] {
        if rest.iter().take(5).copied().eq(word.chars()) && word_end(5) {
            return Some(i + 5);
        }
    }
    rest.starts_with(&['g', 'r', '.']).then_some(i + 3)
}

fn skip_ws(chars: &[char], mut i: usize) -> usize {
    while chars.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    i
}

fn digits(chars: &[char], mut i: usize) -> Option<(u32, usize)> {
    let start = i;
    let mut n: u32 = 0;
    while let Some(d) = chars.get(i).and_then(|c| c.to_digit(10)) {
        n = n.saturating_mul(10).saturating_add(d);
        i += 1;
    }
    (i > start).then_some((n, i))
}

/// `a` or `a-b` (`-` or `–`, optional spaces) at `i`; returns the range and the index after it.
fn parse_numbers(chars: &[char], i: usize) -> Option<(GroupRange, usize)> {
    let (from, end) = digits(chars, i)?;
    let dash = skip_ws(chars, end);
    if matches!(chars.get(dash), Some('-' | '–'))
        && let Some((to, end2)) = digits(chars, skip_ws(chars, dash + 1))
    {
        return GroupRange::new(from, to).map(|r| (r, end2));
    }
    GroupRange::new(from, from).map(|r| (r, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_title_markers() {
        let r = |a, b| Some(GroupRange { from: a, to: b });
        assert_eq!(parse_title("SO 1, sala 122 - B4 (GRUPY 5-8)"), r(5, 8));
        assert_eq!(parse_title("SO 1 (grupy 1 – 4)"), r(1, 4));
        assert_eq!(parse_title("PO 2 GRUPA 3"), r(3, 3));
        assert_eq!(parse_title("Lab gr. 2-5"), r(2, 5));
        assert_eq!(parse_title("Lab gr.7"), r(7, 7));
        assert_eq!(parse_title("Lab Gr. 7"), r(7, 7));
        assert_eq!(parse_title("(GRUPY 5-8) MROŻEK"), r(5, 8));
        assert_eq!(parse_title("SO GRUPA 3, sala 12"), r(3, 3));
        assert_eq!(parse_title("SO GRUPY 1-4 i wykład"), r(1, 4));
    }

    #[test]
    fn ignores_non_markers() {
        for t in [
            "Analiza 3, sala 122 - B4",
            "gr. lab",
            "GRUPY",
            "GRUPY 8-5",
            "GRUPA 0",
            "grupowe 3",
            "integr. 3",
            "GRUPY 999",
            "gr. 122",
            "GRUPY 5—8",
            "GRUPY 5−8",
            "GRUPY 1-4, 7",
            "GRUPY 1-4,7",
            "GRUPA 3 i 5",
            "GRUPY 1-4 oraz 7",
            "gr. 2/3",
            "gr. 2+3",
        ] {
            assert_eq!(parse_title(t), None, "{t}");
        }
    }

    #[test]
    fn spec_roundtrip() {
        assert_eq!(GroupRange::parse_spec("5-8").unwrap().to_string(), "5-8");
        assert_eq!(GroupRange::parse_spec("5–8").unwrap().to_string(), "5-8");
        assert_eq!(GroupRange::parse_spec("3").unwrap().to_string(), "3");
        assert_eq!(GroupRange::parse_spec("8-5"), None);
        assert_eq!(GroupRange::parse_spec("0"), None);
        assert_eq!(GroupRange::parse_spec("x"), None);
        assert_eq!(GroupRange::parse_spec("31"), None);
        assert_eq!(GroupRange::parse_spec("30").unwrap().to_string(), "30");
        assert_eq!(GroupRange::parse_spec(""), None);
    }

    #[test]
    fn contains_is_inclusive() {
        let r = GroupRange { from: 5, to: 8 };
        assert!(r.contains(5) && r.contains(8));
        assert!(!r.contains(4) && !r.contains(9));
    }
}
