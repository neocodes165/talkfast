// Display formatting of message text: mentions, links and a small Markdown subset.
// Talk documents only that messages with `markdown: true` are Markdown, not which
// flavour; covered here: **bold**, __bold__, *italic*, _italic_, `code`, ```code```,
// ~~strike~~, `# heading` lines and [text](url). Anything else stays as typed.
use std::collections::HashMap;

use talk_api::RichObject;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanStyle {
    Bold,
    Italic,
    Code,
    Strike,
    Mention,
    Link(String),
}

// Byte range of the display text with one style; ranges may overlap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpan {
    pub start: usize,
    pub end: usize,
    pub style: SpanStyle,
}

#[derive(Clone, Default)]
struct Char {
    ch: char,
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    mention: bool,
    // Index into the link list.
    link: Option<usize>,
    // Markers and placeholders that are not shown.
    hidden: bool,
}

impl Char {
    fn new(ch: char) -> Self {
        Self {
            ch,
            ..Self::default()
        }
    }

    // Not touched by Markdown: shown as written.
    fn literal(&self) -> bool {
        self.code || self.mention || self.link.is_some()
    }
}

pub(crate) fn format(
    text: &str,
    parameters: &HashMap<String, RichObject>,
    markdown: bool,
    render_object: impl Fn(&RichObject) -> String,
) -> (String, Vec<TextSpan>) {
    let mut chars = substitute(text, parameters, render_object);
    let mut links = Vec::new();
    if markdown {
        code(&mut chars);
        markdown_links(&mut chars, &mut links);
    }
    bare_links(&mut chars, &mut links);
    if markdown {
        headings(&mut chars);
        for (marker, set) in EMPHASIS {
            emphasis(&mut chars, marker, set);
        }
    }
    collect(&chars, &links)
}

fn substitute(
    text: &str,
    parameters: &HashMap<String, RichObject>,
    render_object: impl Fn(&RichObject) -> String,
) -> Vec<Char> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.extend(rest[..open].chars().map(Char::new));
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.extend(rest[open..].chars().map(Char::new));
            return out;
        };
        let key = &after[..close];
        // An earlier literal "{" must not swallow the next placeholder; jumping to the
        // innermost one also keeps runs of "{" linear.
        if let Some(inner) = key.rfind('{') {
            out.extend(rest[open..open + 1 + inner].chars().map(Char::new));
            rest = &after[inner..];
            continue;
        }
        match parameters.get(key) {
            Some(object) => {
                let mention = object.extra.contains_key("mention-id");
                out.extend(render_object(object).chars().map(|ch| Char {
                    mention,
                    ..Char::new(ch)
                }));
                rest = &after[close + 1..];
            }
            None => {
                out.push(Char::new('{'));
                rest = after;
            }
        }
    }
    out.extend(rest.chars().map(Char::new));
    out
}

fn text_of(chars: &[Char]) -> String {
    chars.iter().map(|c| c.ch).collect()
}

// ``` fences, then `inline` code on one line. Content is shown as typed.
// A failed search proves that later openers fail too, which keeps the pass linear.
fn code(chars: &mut [Char]) {
    let mut fences_possible = true;
    let mut i = 0;
    while i < chars.len() {
        if chars[i].literal() || chars[i].ch != '`' {
            i += 1;
            continue;
        }
        let run = chars[i..].iter().take_while(|c| c.ch == '`').count();
        if run >= 3 && fences_possible {
            match find_run(chars, i + run, 3, false) {
                Some(close) => {
                    hide(chars, i, i + run);
                    hide(chars, close, close + 3);
                    // A newline right after the opening fence belongs to the fence.
                    if chars.get(i + run).is_some_and(|c| c.ch == '\n') {
                        chars[i + run].hidden = true;
                    }
                    mark(chars, i + run, close, |c| c.code = true);
                    i = close + 3;
                    continue;
                }
                None => fences_possible = false,
            }
        } else if run == 1 {
            match find_run(chars, i + 1, 1, true) {
                Some(close) => {
                    hide(chars, i, i + 1);
                    hide(chars, close, close + 1);
                    mark(chars, i + 1, close, |c| c.code = true);
                    i = close + 1;
                    continue;
                }
                None => {
                    i = line_end(chars, i);
                    continue;
                }
            }
        }
        i += run;
    }
}

fn line_end(chars: &[Char], from: usize) -> usize {
    (from..chars.len())
        .find(|&j| chars[j].ch == '\n')
        .unwrap_or(chars.len())
}

fn find_run(chars: &[Char], from: usize, len: usize, one_line: bool) -> Option<usize> {
    let mut run = 0;
    for (j, c) in chars.iter().enumerate().skip(from) {
        if one_line && c.ch == '\n' {
            return None;
        }
        if c.ch == '`' && !c.literal() {
            run += 1;
            if run == len {
                return Some(j + 1 - len);
            }
        } else {
            run = 0;
        }
    }
    None
}

// Index of the next char at or after each position that satisfies `stop`, computed
// once per pass so searches from many openers stay linear.
fn next_matching(chars: &[Char], stop: impl Fn(char) -> bool) -> Vec<usize> {
    let mut next = vec![chars.len(); chars.len() + 1];
    for j in (0..chars.len()).rev() {
        next[j] = if stop(chars[j].ch) { j } else { next[j + 1] };
    }
    next
}

// [text](https://…) with an http(s) or mailto target; others stay as typed.
fn markdown_links(chars: &mut [Char], links: &mut Vec<String>) {
    let label_stop = next_matching(chars, |c| c == ']' || c == '\n');
    let target_stop = next_matching(chars, |c| c == ')' || c.is_whitespace());
    let mut i = 0;
    while i < chars.len() {
        if chars[i].ch != '[' || chars[i].literal() {
            i += 1;
            continue;
        }
        let label_end = label_stop[i + 1];
        let found = chars.get(label_end).is_some_and(|c| c.ch == ']')
            && label_end > i + 1
            && chars.get(label_end + 1).is_some_and(|c| c.ch == '(');
        let target_end = if found { target_stop[label_end + 2] } else { 0 };
        if !found || chars.get(target_end).is_none_or(|c| c.ch != ')') {
            i += 1;
            continue;
        }
        let target = text_of(&chars[label_end + 2..target_end]);
        if !allowed_target(&target) {
            i += 1;
            continue;
        }
        links.push(target);
        let link = links.len() - 1;
        hide(chars, i, i + 1);
        hide(chars, label_end, target_end + 1);
        mark(chars, i + 1, label_end, |c| c.link = Some(link));
        i = target_end + 1;
    }
}

fn allowed_target(target: &str) -> bool {
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| target.len() > scheme.len() && target.starts_with(scheme))
}

// http(s):// up to whitespace; trailing punctuation and an unbalanced `)` stay text.
fn bare_links(chars: &mut [Char], links: &mut Vec<String>) {
    let mut i = 0;
    while i < chars.len() {
        let starts = (i == 0 || !chars[i - 1].ch.is_alphanumeric())
            && !chars[i].literal()
            && !chars[i].hidden
            && ["https://", "http://"]
                .iter()
                .any(|s| starts_with(&chars[i..], s));
        if !starts {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < chars.len()
            && !chars[end].ch.is_whitespace()
            && !chars[end].literal()
            && !chars[end].hidden
        {
            end += 1;
        }
        // Counted once and updated while trimming, so long tails stay linear.
        let mut opening = chars[i..end].iter().filter(|c| c.ch == '(').count();
        let mut closing = chars[i..end].iter().filter(|c| c.ch == ')').count();
        loop {
            let last = chars[end - 1].ch;
            let unbalanced = last == ')' && opening < closing;
            // Emphasis markers around a link are not part of it: **https://…**
            if ".,;:!?'\"*_~<>".contains(last) || unbalanced {
                end -= 1;
                match last {
                    '(' => opening -= 1,
                    ')' => closing -= 1,
                    _ => {}
                }
            } else {
                break;
            }
        }
        let target = text_of(&chars[i..end]);
        if allowed_target(&target) {
            links.push(target);
            let link = links.len() - 1;
            mark(chars, i, end, |c| c.link = Some(link));
        }
        i = end.max(i + 1);
    }
}

fn starts_with(chars: &[Char], prefix: &str) -> bool {
    let mut it = chars.iter();
    prefix
        .chars()
        .all(|p| it.next().is_some_and(|c| c.ch.eq_ignore_ascii_case(&p)))
}

// `# Title` up to `###### Title` at the start of a line: bold, without the hashes.
fn headings(chars: &mut [Char]) {
    let mut line_start = 0;
    while line_start < chars.len() {
        let line_end = (line_start..chars.len())
            .find(|&j| chars[j].ch == '\n')
            .unwrap_or(chars.len());
        let hashes = chars[line_start..line_end]
            .iter()
            .take_while(|c| c.ch == '#' && !c.literal())
            .count();
        if (1..=6).contains(&hashes)
            && chars.get(line_start + hashes).is_some_and(|c| c.ch == ' ')
            && line_start + hashes + 1 < line_end
        {
            hide(chars, line_start, line_start + hashes + 1);
            mark(chars, line_start + hashes + 1, line_end, |c| c.bold = true);
        }
        line_start = line_end + 1;
    }
}

type Setter = fn(&mut Char);

// Single `~` is left out: it often means "about" ("~5 min").
const EMPHASIS: [(&str, Setter); 5] = [
    ("**", |c| c.bold = true),
    ("__", |c| c.bold = true),
    ("~~", |c| c.strike = true),
    ("*", |c| c.italic = true),
    ("_", |c| c.italic = true),
];

// Pairs on one line. The opening marker is followed and the closing one preceded by
// a non-space; `_` markers must not touch letters outside, so snake_case stays text.
fn emphasis(chars: &mut [Char], marker: &str, set: Setter) {
    let marker: Vec<char> = marker.chars().collect();
    let len = marker.len();
    let at = |chars: &[Char], j: usize| {
        j + len <= chars.len()
            && chars[j..j + len]
                .iter()
                .zip(&marker)
                .all(|(c, m)| c.ch == *m && !c.literal() && !c.hidden)
    };
    let intraword_free = marker[0] == '_';
    let mut i = 0;
    while i + len < chars.len() {
        let opens = at(chars, i)
            && chars
                .get(i + len)
                .is_some_and(|c| !c.ch.is_whitespace() && c.ch != marker[0])
            && (i == 0 || chars[i - 1].ch != marker[0])
            && !(intraword_free && i > 0 && chars[i - 1].ch.is_alphanumeric());
        if !opens {
            i += 1;
            continue;
        }
        let close = (i + len + 1..chars.len()).find_map(|j| {
            if chars[j - 1].ch == '\n' {
                return Some(None);
            }
            let closes = at(chars, j)
                && !chars[j - 1].ch.is_whitespace()
                && chars.get(j + len).is_none_or(|c| c.ch != marker[0])
                && !(intraword_free && chars.get(j + len).is_some_and(|c| c.ch.is_alphanumeric()));
            closes.then_some(Some(j))
        });
        match close.flatten() {
            Some(close) => {
                hide(chars, i, i + len);
                hide(chars, close, close + len);
                mark(chars, i + len, close, set);
                i = close + len;
            }
            // Closing positions do not depend on the opener: no later opener on this
            // line can close either.
            None => i = line_end(chars, i),
        }
    }
}

fn hide(chars: &mut [Char], from: usize, to: usize) {
    chars[from..to].iter_mut().for_each(|c| c.hidden = true);
}

fn mark(chars: &mut [Char], from: usize, to: usize, set: impl Fn(&mut Char)) {
    chars[from..to]
        .iter_mut()
        .filter(|c| !c.hidden)
        .for_each(set);
}

fn collect(chars: &[Char], links: &[String]) -> (String, Vec<TextSpan>) {
    let mut text = String::with_capacity(chars.len());
    let mut spans: Vec<TextSpan> = Vec::new();
    let mut open: Vec<TextSpan> = Vec::new();
    for c in chars.iter().filter(|c| !c.hidden) {
        let start = text.len();
        text.push(c.ch);
        let end = text.len();
        let styles = [
            c.bold.then_some(SpanStyle::Bold),
            c.italic.then_some(SpanStyle::Italic),
            c.code.then_some(SpanStyle::Code),
            c.strike.then_some(SpanStyle::Strike),
            c.mention.then_some(SpanStyle::Mention),
            c.link.map(|l| SpanStyle::Link(links[l].clone())),
        ];
        let current: Vec<SpanStyle> = styles.into_iter().flatten().collect();
        let (continued, ended): (Vec<_>, Vec<_>) = std::mem::take(&mut open)
            .into_iter()
            .partition(|span| span.end == start && current.contains(&span.style));
        spans.extend(ended);
        open = continued;
        for style in current {
            match open.iter_mut().find(|span| span.style == style) {
                Some(span) => span.end = end,
                None => open.push(TextSpan { start, end, style }),
            }
        }
    }
    spans.extend(open);
    spans.sort_by_key(|span| (span.start, span.end));
    (text, spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str, markdown: bool) -> (String, Vec<TextSpan>) {
        format(text, &HashMap::new(), markdown, |o| o.name.clone())
    }

    fn styled(text: &str) -> Vec<(String, SpanStyle)> {
        let (shown, spans) = plain(text, true);
        spans
            .into_iter()
            .map(|s| (shown[s.start..s.end].to_owned(), s.style))
            .collect()
    }

    #[test]
    fn emphasis_code_and_headings() {
        assert_eq!(plain("**fett** und *schräg*", true).0, "fett und schräg");
        assert_eq!(
            styled("**fett** _schräg_ ~~weg~~"),
            [
                ("fett".into(), SpanStyle::Bold),
                ("schräg".into(), SpanStyle::Italic),
                ("weg".into(), SpanStyle::Strike),
            ]
        );
        assert_eq!(styled("`a *b*` x"), [("a *b*".into(), SpanStyle::Code)]);
        assert_eq!(plain("```\nlet x = 1;\n```", true).0, "let x = 1;\n");
        assert_eq!(styled("# Titel"), [("Titel".into(), SpanStyle::Bold)]);
    }

    #[test]
    fn plain_text_stays_as_typed() {
        for text in [
            "snake_case_name und a_b",
            "2 * 3 * 4",
            "** nicht fett**",
            "#hashtag",
            "Stern* ohne Paar",
            "~5 min bis ~10",
        ] {
            assert_eq!(plain(text, true), (text.to_owned(), Vec::new()), "{text}");
        }
        assert_eq!(plain("**fett**", false).0, "**fett**");
    }

    #[test]
    fn links_are_found_and_trimmed() {
        assert_eq!(
            styled("Siehe https://example.com/a_b_c?x=1. Und (https://ex.org/x)"),
            [
                (
                    "https://example.com/a_b_c?x=1".into(),
                    SpanStyle::Link("https://example.com/a_b_c?x=1".into())
                ),
                (
                    "https://ex.org/x".into(),
                    SpanStyle::Link("https://ex.org/x".into())
                ),
            ]
        );
        assert_eq!(
            styled("[Doku](https://docs.example) und [böse](javascript:alert(1))"),
            [(
                "Doku".into(),
                SpanStyle::Link("https://docs.example".into())
            )]
        );
        // Bare links work without Markdown too.
        let (_, spans) = plain("auf https://x.example", false);
        assert_eq!(spans.len(), 1);
    }

    #[test]
    fn links_inside_emphasis_or_angle_brackets_end_before_the_markers() {
        assert_eq!(
            styled("**https://example.com** und <https://x.org>"),
            [
                ("https://example.com".into(), SpanStyle::Bold),
                (
                    "https://example.com".into(),
                    SpanStyle::Link("https://example.com".into())
                ),
                (
                    "https://x.org".into(),
                    SpanStyle::Link("https://x.org".into())
                ),
            ]
        );
    }

    #[test]
    fn hostile_input_stays_fast() {
        let started = std::time::Instant::now();
        for text in [
            "[".repeat(30_000),
            format!("https://a{}", ".".repeat(30_000)),
            "*a ".repeat(10_000),
            "`".repeat(30_000),
            format!("{}}}", "{".repeat(30_000)),
            format!("{}]", "[".repeat(30_000)),
        ] {
            plain(&text, true);
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn mentions_are_marked_and_kept_literal() {
        let bob: RichObject = serde_json::from_value(serde_json::json!({
            "type": "user", "id": "bob", "name": "B_o_b*", "mention-id": "bob"
        }))
        .unwrap();
        let parameters = HashMap::from([("mention-user1".to_owned(), bob)]);
        let (shown, spans) = format("Hi {mention-user1} *und* {x}", &parameters, true, |o| {
            format!("@{}", o.name)
        });
        assert_eq!(shown, "Hi @B_o_b* und {x}");
        assert_eq!(
            spans,
            [
                TextSpan {
                    start: 3,
                    end: 10,
                    style: SpanStyle::Mention
                },
                TextSpan {
                    start: 11,
                    end: 14,
                    style: SpanStyle::Italic
                },
            ]
        );
    }
}
