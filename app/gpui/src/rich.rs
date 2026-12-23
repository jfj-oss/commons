//! A message's words as the web shows them (app/ui/app.js `fmt`, `linkify`): web addresses are links, `**bold**`, `*italic*` and `` `code` ``
//! (inline only, as the page has it) lose their marks and are styled, and `@name` of a person in the room is picked out (yours is filled).
//! The result is the text as it is DRAWN (marks removed) with styled spans over it; selection and copying work on that text, as a browser's
//! selection copies what is shown. Nothing here draws: `runs` makes the text runs for GPUI.
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind { Bold, Italic, Code, Link(String), At(bool) }

#[derive(Clone, Debug, PartialEq)]
pub struct Span { pub r: Range<usize>, pub k: Kind }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parsed { pub text: String, pub spans: Vec<Span>, /** empty unless the message has a fenced code block (see `split_fences`) */ pub blocks: Vec<Block> }

/// One piece of a message that holds a fenced code block: words (a range of `Parsed::text`) or a code panel.
#[derive(Clone, Debug, PartialEq)]
pub enum Block { Text(Range<usize>), Code { lang: String, code: String } }

/// One piece of raw message text: ordinary words or a fenced code block.
#[derive(Clone, Debug, PartialEq)]
pub enum Part<'a> { Text(&'a str), Code { lang: &'a str, code: String } }

/// What a line says about a fence: Some(language word, maybe empty) when it opens one (starts with three backticks, up to three spaces in).
fn fence_open(line: &str) -> Option<&str> {
    let l = line.trim_end_matches(['\r', '\n']);
    let l = l.strip_prefix("   ").or_else(|| l.strip_prefix("  ")).or_else(|| l.strip_prefix(' ')).unwrap_or(l);
    let rest = l.strip_prefix("```")?;
    if rest.contains('`') { return None; }
    Some(rest.split_whitespace().next().unwrap_or(""))
}
fn fence_close(line: &str) -> bool { let l = line.trim(); l.len() >= 3 && l.bytes().all(|b| b == b'`') }

/// Cut a raw message at its ``` fences. Without a fence the answer is one Text part (or none for empty text). An unclosed fence runs to the end.
/// Line ends are made \n in code; the words keep the text as sent, less the line end before and after a fence.
pub fn split_fences(text: &str) -> Vec<Part<'_>> {
    let mut parts = vec![];
    let (mut text_from, mut pos) = (0usize, 0usize);
    let mut open: Option<(&str, Vec<&str>)> = None;
    for line in text.split_inclusive('\n') {
        let start = pos; pos += line.len();
        let bare = line.trim_end_matches(['\r', '\n']);
        match &mut open {
            None => if let Some(lang) = fence_open(line) {
                let t = text[text_from..start].trim_end_matches(['\r', '\n']);
                if !t.trim().is_empty() { parts.push(Part::Text(t)); }
                open = Some((lang, vec![]));
            },
            Some((lang, lines)) => if fence_close(line) {
                parts.push(Part::Code { lang, code: lines.join("\n") });
                open = None; text_from = pos;
            } else { lines.push(bare); }
        }
    }
    match open {
        Some((lang, lines)) => parts.push(Part::Code { lang, code: lines.join("\n") }),
        None => { let t = text[text_from..].trim_end_matches(['\r', '\n']); if !t.trim().is_empty() { parts.push(Part::Text(t)); } }
    }
    parts
}

/// A step post's first line (its steps hang under it) and the start of a bot's last line (its buttons). Both are marks, not words:
/// the room folds the steps to one line and hangs a chip per button (views.rs), so `parse` leaves both lines out.
pub const STEPS_MARK: &str = "[steps]";
pub const ACTIONS_MARK: &str = "[actions] ";
const ACTIONS_HEAD: &str = "[actions]"; // the marker without its space: a last line that is only that still loses itself

/// How many steps a step post holds and its last one: Some only when its first line is the steps marker. A step is a tool line inside
/// one of its code blocks — one that does not start with ⎿ (that is the answer of the step before it), and a `diff` block's lines
/// are not steps at all (they are one step's patch). The last step is cut short: the fold line has one line's room.
pub fn steps_summary(text: &str) -> Option<(usize, String)> {
    let first = text.split('\n').next().unwrap_or("").trim_end(); // trim_end: a message may come with CRLF line ends
    if first != STEPS_MARK { return None }
    let (mut n, mut last) = (0usize, String::new());
    for p in split_fences(text) {
        let (lang, code) = match p { Part::Code { lang, code } => (lang, code), _ => continue };
        if lang == "diff" { continue }
        for line in code.split('\n') {
            let step = line.trim();
            if step.is_empty() || step.starts_with("⎿") { continue }
            n += 1; last = clip(step);
        }
    }
    Some((n, last))
}

/// A long last step cut to 70 characters, saying so with an ellipsis.
fn clip(s: &str) -> String { if s.chars().count() <= 70 { s.to_string() } else { format!("{}…", s.chars().take(70).collect::<String>()) } }

/// A message's buttons: when its last line starts with the actions marker that line is not words — the `String` is the message without
/// it, and the list is (label, the text a click sends). A label may hold spaces; the text keeps every `=` after its first one; an
/// empty list is fine (the line still goes away), as is a piece without `=` (it gets no chip).
pub fn split_actions(text: &str) -> (String, Vec<(String, String)>) {
    let body = text.trim_end();
    let cut = body.rfind('\n').map(|i| i + 1).unwrap_or(0usize);
    let line = body[cut..].trim_end();
    if !line.starts_with(ACTIONS_MARK) && line != ACTIONS_HEAD { return (text.to_string(), vec![]) }
    let mut out: Vec<(String, String)> = vec![];
    for it in line[ACTIONS_HEAD.len()..].split('|') {
        let eq = it.find('=');
        if eq.is_none() { continue }
        let (label, send) = (it[..eq.unwrap()].trim(), it[eq.unwrap() + 1..].trim());
        if label.is_empty() { continue }
        out.push((label.to_string(), send.to_string()));
    }
    (body[..cut].trim_end().to_string(), out)
}

/// A checklist line as it is drawn: `- [ ] thing` with an empty box, `- [x] thing` and `- [X] thing` with a ticked one. Nothing else
/// is a box (`- []` and `- [ ]thing` stay as typed). Display only: `Msg::text` keeps the dashes, and a message with boxes copies as
/// sent (`has_marks`, see select.rs `copy_message`).
pub fn checklist_display(line: &str) -> Option<String> {
    let l = line.trim_end();
    let (glyph, rest) = match (l.strip_prefix("- [ ]"), l.strip_prefix("- [x]").or_else(|| l.strip_prefix("- [X]"))) {
        (Some(r), _) => ('☐', r),
        (None, Some(r)) => ('☑', r),
        _ => return None,
    };
    if !rest.is_empty() && !rest.starts_with(" ") { return None }
    let words = rest.trim_start();
    Some(if words.is_empty() { glyph.to_string() } else { format!("{glyph} {words}") })
}

/// The words without the two marks: a step post's first line, a bot's last line (see `steps_summary`, `split_actions`).
fn marks(text: &str) -> String {
    let t = split_actions(text).0;
    if steps_summary(&t).is_none() { return t }
    t[t.find('\n').map(|i| i + 1).unwrap_or(t.len())..].trim_start_matches('\n').to_string()
}

/// Checklist boxes swapped into the words as they are drawn (see `checklist_display`); other lines keep their own line end.
fn boxes(text: &str) -> String {
    if !text.contains("- [") { return text.to_string() }
    let mut out = String::new();
    for l in text.split_inclusive('\n') {
        let end = &l[l.trim_end().len()..];
        match checklist_display(l) { None => out.push_str(l), Some(drawn) => { out.push_str(&drawn); out.push_str(end) } }
    }
    out
}

/// Sent with marks this room draws differently (a steps line, an actions line, a checklist box): selecting and copying gives such a
/// message back as sent, where a message with only `**` and backticks still copies what is shown (select.rs `copy_message`).
pub fn has_marks(text: &str) -> bool {
    steps_summary(text).is_some() || !split_actions(text).1.is_empty() || text.split('\n').any(|l| checklist_display(l).is_some())
}

fn word(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// Trailing punctuation is not part of an address, unless the address opened that bracket (app.js `linkify`).
fn trim_url(mut url: &str) -> &str {
    while let Some(c) = url.chars().last() {
        if !".,;:!?)]".contains(c) { break; }
        if c == ')' && url.matches('(').count() >= url.matches(')').count() { break; }
        url = &url[..url.len() - c.len_utf8()];
    }
    url
}

/// The display text and the spans of one stretch of ordinary text (no inline code in it), appended to `out`.
fn plain_part(seg: &str, out: &mut Parsed) {
    let b: Vec<(usize, char)> = seg.char_indices().collect();
    let mut i = 0;
    let mut bold: Vec<Range<usize>> = vec![]; // byte ranges in `seg` that are bold (content only)
    // links first (they keep their marks inside), then bold, then italic, like the page's chain of replaces
    let mut links: Vec<(Range<usize>, String)> = vec![];
    while i < b.len() {
        let rest = &seg[b[i].0..];
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.char_indices().find(|(_, c)| c.is_whitespace() || "<>\"'".contains(*c)).map(|(k, _)| k).unwrap_or(rest.len());
            let url = trim_url(&rest[..end]);
            let scheme = if rest.starts_with("https://") { 8 } else { 7 };
            if url.len() > scheme { links.push((b[i].0..b[i].0 + url.len(), url.to_string())); i += url.chars().count().max(1); continue; }
        }
        i += 1;
    }
    let in_link = |p: usize| links.iter().any(|(r, _)| r.contains(&p));
    // bold: ** then one or more of anything but * and a newline, then **
    let mut p = 0;
    while let Some(k) = seg[p..].find("**") {
        let s = p + k;
        if in_link(s) { p = s + 2; continue; }
        let body = &seg[s + 2..];
        let n = body.find(|c| c == '*' || c == '\n').unwrap_or(body.len());
        if n > 0 && body[n..].starts_with("**") && !in_link(s + 2) { bold.push(s..s + 2 + n + 2); p = s + 2 + n + 2; } else { p = s + 2; }
    }
    // italic: * not touching a space inside, after the start of a line, a space or "(", before the end or a space or one of .,;:!?)
    let mut italic: Vec<Range<usize>> = vec![];
    let mut p = 0;
    while p < seg.len() {
        let Some(k) = seg[p..].find('*') else { break };
        let s = p + k;
        let covered = bold.iter().any(|r| r.contains(&s)) || in_link(s);
        let before_ok = seg[..s].chars().last().map_or(true, |c| c.is_whitespace() || c == '(');
        if covered || !before_ok { p = s + 1; continue; }
        let body = &seg[s + 1..];
        let Some(close) = body.find(|c| c == '*' || c == '\n').filter(|&n| body[n..].starts_with('*')) else { p = s + 1; continue };
        let inner = &body[..close];
        let (f, l) = (inner.chars().next(), inner.chars().last());
        let after_ok = body[close + 1..].chars().next().map_or(true, |c| c.is_whitespace() || ".,;:!?)".contains(c));
        if f.is_some_and(|c| c != '*' && !c.is_whitespace()) && l.is_some_and(|c| !c.is_whitespace()) && after_ok { italic.push(s..s + 1 + close + 1); p = s + 1 + close + 1; } else { p = s + 1; }
    }
    // write the text out without the marks, remembering where each piece landed
    let base = out.text.len();
    let mut map = vec![0usize; seg.len() + 1];
    let mut o = base;
    let mut gone = vec![false; seg.len() + 1];
    for r in &bold { for k in r.start..r.start + 2 { gone[k] = true; } for k in r.end - 2..r.end { gone[k] = true; } }
    for r in &italic { gone[r.start] = true; gone[r.end - 1] = true; }
    let marks = |p: usize| gone[p];
    for (idx, c) in seg.char_indices() {
        map[idx] = o;
        if !marks(idx) { out.text.push(c); o += c.len_utf8(); }
    }
    map[seg.len()] = o;
    let shift = |r: &Range<usize>, drop_front: usize, drop_back: usize| map[r.start + drop_front]..map[r.end - drop_back];
    for r in &bold { let m = shift(r, 2, 2); if m.start < m.end { out.spans.push(Span { r: m, k: Kind::Bold }); } }
    for r in &italic { let m = shift(r, 1, 1); if m.start < m.end { out.spans.push(Span { r: m, k: Kind::Italic }); } }
    for (r, u) in &links { out.spans.push(Span { r: shift(r, 0, 0), k: Kind::Link(u.clone()) }); }
}

/// Take a message's raw text apart (app.js `fmt` without the people's names; see `mark_names`).
pub fn parse(input: &str) -> Parsed {
    let text = marks(input); // the steps line and the actions line are drawn as their own parts, not as words
    if text.contains("```") {
        let parts = split_fences(&text);
        if parts.iter().any(|p| matches!(p, Part::Code { .. })) {
            let mut out = Parsed::default();
            for p in parts {
                match p {
                    Part::Text(t) => {
                        if !out.text.is_empty() { out.text.push('\n'); }
                        let base = out.text.len();
                        let q = parse_plain(t);
                        out.text.push_str(&q.text);
                        out.spans.extend(q.spans.into_iter().map(|s| Span { r: s.r.start + base..s.r.end + base, k: s.k }));
                        out.blocks.push(Block::Text(base..out.text.len()));
                    }
                    Part::Code { lang, code } => out.blocks.push(Block::Code { lang: lang.to_string(), code }),
                }
            }
            return out;
        }
    }
    parse_plain(&text)
}

/// Does this message hold a code panel?
pub fn has_code(p: &Parsed) -> bool { p.blocks.iter().any(|b| matches!(b, Block::Code { .. })) }

/// The words of one text block as a Parsed of their own (spans cut and moved to start at 0).
pub fn slice(p: &Parsed, r: &Range<usize>) -> Parsed {
    Parsed { text: p.text[r.clone()].to_string(), blocks: vec![],
        spans: p.spans.iter().filter(|s| s.r.start >= r.start && s.r.end <= r.end).map(|s| Span { r: s.r.start - r.start..s.r.end - r.start, k: s.k.clone() }).collect() }
}

fn parse_plain(text: &str) -> Parsed {
    let mut out = Parsed::default();
    let boxed = boxes(text); // checklist boxes are drawn as ☐ and ☑ (see `checklist_display`), the code panels are left alone
    let mut rest = &boxed[..];
    loop {
        // the next `code`: a backtick, one or more characters that are not a backtick or a newline, a backtick
        let mut found = None;
        let mut from = 0;
        while let Some(k) = rest[from..].find('`') {
            let s = from + k;
            let body = &rest[s + 1..];
            let n = body.find(|c| c == '`' || c == '\n').unwrap_or(body.len());
            if n > 0 && body[n..].starts_with('`') { found = Some((s, n)); break; }
            from = s + 1;
        }
        match found {
            Some((s, n)) => {
                plain_part(&rest[..s], &mut out);
                let a = out.text.len();
                out.text.push_str(&rest[s + 1..s + 1 + n]);
                out.spans.push(Span { r: a..out.text.len(), k: Kind::Code });
                rest = &rest[s + 1 + n + 1..];
            }
            None => { plain_part(rest, &mut out); break; }
        }
    }
    out
}

/// The people's names in the room, and mine: `@Name` and `@FirstName` of each (app.js `AT`, `nameAlts`). Mine is filled.
pub fn mark_names(p: &mut Parsed, names: &[String], me: &str) {
    let mut alts: Vec<String> = names.iter().chain(std::iter::once(&me.to_string())).flat_map(|n| { let n = n.trim().to_string(); let f = n.split_whitespace().next().unwrap_or("").to_string(); [n, f] }).filter(|n| !n.is_empty()).collect();
    alts.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then(a.cmp(b))); alts.dedup();
    let mine: Vec<String> = [me.trim().to_string(), me.split_whitespace().next().unwrap_or("").to_string()].into_iter().filter(|n| !n.is_empty()).collect();
    if alts.is_empty() || !p.text.contains('@') { return; }
    let text = p.text.clone();
    let skip = |at: usize| p.spans.iter().any(|s| matches!(s.k, Kind::Code | Kind::Link(_)) && s.r.contains(&at));
    let mut found = vec![];
    for (i, c) in text.char_indices() {
        if c != '@' || skip(i) { continue; }
        if text[..i].chars().last().is_some_and(|b| word(b) || b == '@') { continue; }
        let after = &text[i + 1..];
        for a in &alts {
            let take: String = after.chars().take(a.chars().count()).collect();
            if take.to_lowercase() == a.to_lowercase() && take.len() == a.len().min(take.len()) {
                if after[take.len()..].chars().next().is_some_and(word) { continue; }
                let me_ = mine.iter().any(|m| m.to_lowercase() == take.to_lowercase());
                found.push(Span { r: i..i + 1 + take.len(), k: Kind::At(me_) });
                break;
            }
        }
    }
    p.spans.extend(found);
}

/// The web addresses of a parsed message (for clicks).
pub fn links(p: &Parsed) -> Vec<(Range<usize>, String)> {
    p.spans.iter().filter_map(|s| if let Kind::Link(u) = &s.k { Some((s.r.clone(), u.clone())) } else { None }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn kinds(p: &Parsed) -> Vec<(String, Kind)> { p.spans.iter().map(|s| (p.text[s.r.clone()].to_string(), s.k.clone())).collect() }

    #[test]
    fn plain_text_is_untouched() {
        let p = parse("hello there, 2 * 3 is six");
        assert_eq!(p.text, "hello there, 2 * 3 is six"); assert!(p.spans.is_empty());
    }
    #[test]
    fn bold_italic_and_code_lose_their_marks() {
        let p = parse("a **bold** and *slanted* and `code` end");
        assert_eq!(p.text, "a bold and slanted and code end");
        assert_eq!(kinds(&p), vec![("bold".into(), Kind::Bold), ("slanted".into(), Kind::Italic), ("code".into(), Kind::Code)]);
    }
    #[test]
    fn code_keeps_its_stars() {
        let p = parse("run `a **b** *c*` now");
        assert_eq!(p.text, "run a **b** *c* now"); assert_eq!(kinds(&p), vec![("a **b** *c*".into(), Kind::Code)]);
    }
    #[test]
    fn an_unfinished_mark_stays_as_typed() {
        assert_eq!(parse("**not closed").text, "**not closed");
        assert_eq!(parse("one ` tick").text, "one ` tick");
        assert_eq!(parse("a*b*c").text, "a*b*c");
        assert_eq!(parse("2 * 3 * 4").text, "2 * 3 * 4");
    }
    #[test]
    fn a_link_loses_trailing_punctuation_but_keeps_its_own_bracket() {
        let p = parse("see https://example.com/a_(b)). and (https://x.org/y).");
        assert_eq!(links(&p).iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), vec!["https://example.com/a_(b)", "https://x.org/y"]);
        assert_eq!(p.text, "see https://example.com/a_(b)). and (https://x.org/y).");
    }
    #[test]
    fn a_link_is_not_styled_inside() {
        let p = parse("**https://a.b/c** and *https://d.e*");
        assert_eq!(links(&p).len(), 2);
    }
    #[test]
    fn mentions_pick_the_name_and_the_first_name() {
        let mut p = parse("hi @Bob Smith and @bob, not a@bob or @Bobby");
        mark_names(&mut p, &["Bob Smith".into(), "Carol".into()], "Alice");
        assert_eq!(kinds(&p), vec![("@Bob Smith".into(), Kind::At(false)), ("@bob".into(), Kind::At(false))]);
    }
    #[test]
    fn my_mention_is_marked() {
        let mut p = parse("@alice look");
        mark_names(&mut p, &[], "Alice Jones");
        assert_eq!(kinds(&p), vec![("@alice".into(), Kind::At(true))]);
    }
    #[test]
    fn a_mention_in_code_is_left_alone() {
        let mut p = parse("`@Bob` and @Bob");
        mark_names(&mut p, &["Bob".into()], "Alice");
        assert_eq!(p.spans.iter().filter(|s| matches!(s.k, Kind::At(_))).count(), 1);
    }
    fn code(l: &str, c: &str) -> Part<'static> { Part::Code { lang: Box::leak(l.to_string().into_boxed_str()), code: c.to_string() } }
    #[test]
    fn a_fence_splits_the_message() {
        assert_eq!(split_fences("before\n```rust\nfn a() {\n    1\n}\n```\nafter"), vec![Part::Text("before"), code("rust", "fn a() {\n    1\n}"), Part::Text("after")]);
        assert_eq!(split_fences("```\nx\n```"), vec![code("", "x")]);
        assert_eq!(split_fences("no fence here"), vec![Part::Text("no fence here")]);
        assert_eq!(split_fences("a\n```\none\n```\n```py\ntwo\n```\nb"), vec![Part::Text("a"), code("", "one"), code("py", "two"), Part::Text("b")]);
    }
    #[test]
    fn an_unclosed_fence_runs_to_the_end() {
        assert_eq!(split_fences("hi\n```js\nlet a;\nlet b;"), vec![Part::Text("hi"), code("js", "let a;\nlet b;")]);
        assert_eq!(split_fences("```"), vec![code("", "")]);
    }
    #[test]
    fn backticks_inside_a_line_are_not_a_fence() {
        assert_eq!(split_fences("use ``` to fence code"), vec![Part::Text("use ``` to fence code")]);
        assert_eq!(split_fences("```not a fence``` really"), vec![Part::Text("```not a fence``` really")]);
        assert_eq!(split_fences("x ```\ny"), vec![Part::Text("x ```\ny")]);
        assert!(!has_code(&parse("a ``` b")));
    }
    #[test]
    fn crlf_and_empty_blocks() {
        assert_eq!(split_fences("a\r\n```c\r\nint x;\r\n\tint y;\r\n```\r\nb"), vec![Part::Text("a"), code("c", "int x;\n\tint y;"), Part::Text("b")]);
        assert_eq!(split_fences("a\n```\n```\nb"), vec![Part::Text("a"), code("", ""), Part::Text("b")]);
        assert_eq!(split_fences("```\n\n\n```"), vec![code("", "\n")]);
    }
    #[test]
    fn a_fenced_message_parses_in_blocks() {
        let p = parse("say **hi**\n```rust\nlet a = 1;\n```\nand `bye`");
        assert_eq!(p.text, "say hi\nand bye");
        assert_eq!(p.blocks, vec![Block::Text(0..6), Block::Code { lang: "rust".into(), code: "let a = 1;".into() }, Block::Text(7..14)]);
        assert_eq!(kinds(&p), vec![("hi".into(), Kind::Bold), ("bye".into(), Kind::Code)]);
        let q = slice(&p, &(7..14));
        assert_eq!(q.text, "and bye"); assert_eq!(kinds(&q), vec![("bye".into(), Kind::Code)]);
        assert!(has_code(&p)); assert!(parse("plain").blocks.is_empty());
    }
    #[test]
    fn multibyte_text_keeps_its_ranges() {
        let p = parse("héllo **wörld** ✓ `ç`");
        assert_eq!(p.text, "héllo wörld ✓ ç");
        assert_eq!(kinds(&p), vec![("wörld".into(), Kind::Bold), ("ç".into(), Kind::Code)]);
    }
    #[test]
    fn steps_count_only_the_tool_lines() {
        let m = "[steps]\nlook\n```bash\nBash(ls ~/Games)\n⎿ Games\nBash(git status)\n```\n```diff\n+let a = 1;\n-let b = 2;\n```\n```sh\nBash(cargo build)\n```\n";
        assert_eq!(steps_summary(&m), Some((3usize, "Bash(cargo build)".into())));
        assert_eq!(steps_summary("[steps]\nno code at all"), Some((0usize, "".into())));
    }
    #[test]
    fn the_steps_marker_only_counts_as_the_first_line() {
        assert_eq!(steps_summary("hi\n[steps]\n```x\nBash(a)\n```"), None);
        assert_eq!(steps_summary("[steps] extra\nBash(a)"), None);
        assert_eq!(steps_summary("[steps]\r\n```bash\r\nBash(a)\r\n⎿ ok\r\n```\r\ntext"), Some((1usize, "Bash(a)".into())));
        let long = steps_summary(&format!("[steps]\n```sh\n{}\n```", format!("Bash({})", "x".repeat(80)))).unwrap();
        assert_eq!(long.0, 1usize); assert_eq!(long.1.chars().count(), 71); assert!(long.1.ends_with("…"));
    }
    #[test]
    fn actions_split_off_the_last_line() {
        let (w, a) = split_actions("note\n[actions] Stop=@Oracle stop | Status=status | Queue=/queue");
        assert_eq!(w, "note");
        assert_eq!(a, vec![("Stop".into(), "@Oracle stop".into()), ("Status".into(), "status".into()), ("Queue".into(), "/queue".into())]);
    }
    #[test]
    fn a_label_holds_spaces_and_the_text_holds_the_rest_of_its_equals() {
        let (w, a) = split_actions("[actions] All done=@Oracle finish | Queue=/queue --set a=b");
        assert!(w.is_empty());
        assert_eq!(a, vec![("All done".into(), "@Oracle finish".into()), ("Queue".into(), "/queue --set a=b".into())]);
    }
    #[test]
    fn an_empty_action_list_still_loses_its_line() {
        let (w, a) = split_actions("just words\n[actions] ");
        assert_eq!(w, "just words"); assert!(a.is_empty());
        let (w2, a2) = split_actions("note\r\n[actions] Go=a=b | Stop=@Oracle stop\r\n");
        assert_eq!(w2, "note"); assert_eq!(a2.len(), 2);
    }
    #[test]
    fn actions_are_only_the_last_line() {
        let (w, a) = split_actions("[actions] a=b\nthen text");
        assert_eq!(w, "[actions] a=b\nthen text"); assert!(a.is_empty());
    }
    #[test]
    fn checklist_boxes_are_swapped_in_display() {
        assert_eq!(checklist_display("- [ ] write the tests").as_deref().unwrap_or(""), "☐ write the tests");
        assert_eq!(checklist_display("- [x] done").as_deref().unwrap_or(""), "☑ done");
        assert_eq!(checklist_display("- [X] DONE").as_deref().unwrap_or(""), "☑ DONE");
        assert_eq!(checklist_display("- [ ] CRLF\r\n").as_deref().unwrap_or(""), "☐ CRLF");
        assert_eq!(checklist_display("- [] nope").as_deref().unwrap_or("x"), "x");
        assert_eq!(checklist_display("- [ ]nope").as_deref().unwrap_or("x"), "x");
        assert_eq!(checklist_display("  - [ ] indented").as_deref().unwrap_or("x"), "x");
    }
    #[test]
    fn a_boxed_line_shows_a_box_and_copies_raw() {
        let p = parse("- [ ] one\n- [x] two");
        assert_eq!(p.text, "☐ one\n☑ two");
        assert!(has_marks("- [ ] one"));
        assert!(!has_marks("plain **words** and `code`"));
    }
    #[test]
    fn the_two_markers_are_not_words() {
        let p = parse("[steps]\nlook\n```bash\nBash(a)\n```\n");
        assert_eq!(p.text, "look"); assert!(has_code(&p)); assert!(p.spans.is_empty());
        assert_eq!(parse("ship it\n[actions] Stop=@Oracle stop | Status=status").text, "ship it");
        assert!(has_marks("[steps]\nx")); assert!(has_marks("[actions] a=b"));
    }
}
