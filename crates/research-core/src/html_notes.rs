//! Zotero note HTML → restricted Markdown.
//!
//! Zotero stores notes as HTML. The workbench never injects that HTML into the UI:
//! it is parsed here and re-emitted as Markdown, which the frontend renders with a
//! renderer that has raw HTML disabled. Unknown markup therefore degrades to text
//! and scripts, styles, frames and event handlers cannot survive the conversion.

use serde_json::{json, Value};

const MAX_HTML_BYTES: usize = 5 * 1024 * 1024;
const MAX_DEPTH: usize = 48;
/// Mark the outer side of an emphasis marker until the neighbouring characters are known
/// (see `settle_emphasis`). Unicode noncharacters; they are removed from the note first.
const EDGE_OPEN: char = '\u{FDD0}';
const EDGE_CLOSE: char = '\u{FDD1}';
/// Renders as nothing. In the Markdown source it puts punctuation (`&` … `;`) next to an
/// emphasis marker, which is what CommonMark asks for in the positions where it is used.
const EDGE_SEPARATOR: &str = "&#8203;";

pub(crate) struct NoteContent {
    pub markdown: String,
    pub text: String,
    pub title: String,
    /// Images referenced by the note. `ref` is the placeholder used in `markdown`.
    pub images: Vec<Value>,
    /// Element names removed together with their content.
    pub dropped: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug)]
enum Node {
    Text(String),
    Element {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    },
}

/// Content of these elements is raw text in HTML and must never be tokenised.
const RAW_TEXT: [&str; 8] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
];
/// Removed together with everything inside them.
const DROPPED: [&str; 22] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "object",
    "embed", "svg", "math", "form", "select", "button", "audio", "video", "canvas", "head",
    "template", "noscript", "applet",
];
const VOID: [&str; 14] = [
    "br", "hr", "img", "input", "meta", "link", "col", "wbr", "area", "base", "embed", "source",
    "track", "param",
];
const BLOCKS: [&str; 30] = [
    "p", "div", "section", "article", "header", "footer", "main", "aside", "nav", "h1", "h2",
    "h3", "h4", "h5", "h6", "ul", "ol", "li", "blockquote", "pre", "table", "hr", "figure",
    "figcaption", "details", "summary", "dl", "dt", "dd", "address",
];

pub(crate) fn note_from_html(html: &str) -> NoteContent {
    let mut truncated = false;
    let mut source = html;
    if source.len() > MAX_HTML_BYTES {
        let mut end = MAX_HTML_BYTES;
        while !source.is_char_boundary(end) {
            end -= 1;
        }
        source = &source[..end];
        truncated = true;
    }
    let cleaned;
    if source.contains([EDGE_OPEN, EDGE_CLOSE]) {
        cleaned = source.replace([EDGE_OPEN, EDGE_CLOSE], "");
        source = &cleaned;
    }
    let mut dropped = Vec::new();
    let tree = parse(source, &mut dropped);
    let mut ctx = Ctx {
        images: Vec::new(),
        plain: String::new(),
        emphasis: Vec::new(),
    };
    let markdown = normalise_blank_lines(&settle_emphasis(&render_blocks(&tree, &mut ctx, 0)));
    let text = normalise_blank_lines(&ctx.plain);
    let title = first_heading(&tree)
        .or_else(|| text.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string))
        .map(|t| t.chars().take(80).collect::<String>())
        .unwrap_or_default();
    dropped.sort();
    dropped.dedup();
    NoteContent {
        markdown,
        text,
        title,
        images: ctx.images,
        dropped,
        truncated,
    }
}

// ---------------------------------------------------------------- parsing

fn parse(html: &str, dropped: &mut Vec<String>) -> Vec<Node> {
    // Stack of (name, attrs, children). Index 0 is the synthetic root.
    let mut stack: Vec<(String, Vec<(String, String)>, Vec<Node>)> =
        vec![(String::new(), Vec::new(), Vec::new())];
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut skip_until: Option<(String, usize)> = None; // dropped element name and nesting depth
    while i < bytes.len() {
        let Some(offset) = html[i..].find('<') else {
            push_text(&mut stack, &html[i..], skip_until.is_some());
            break;
        };
        if offset > 0 {
            push_text(&mut stack, &html[i..i + offset], skip_until.is_some());
        }
        i += offset;
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map(|p| p + 3).unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i += rest.find('>').map(|p| p + 1).unwrap_or(rest.len());
            continue;
        }
        let closing = rest.starts_with("</");
        let name_start = if closing { 2 } else { 1 };
        let name: String = rest[name_start..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() || !rest[name_start..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            // A lone '<' is text, not markup.
            push_text(&mut stack, "<", skip_until.is_some());
            i += 1;
            continue;
        }
        let Some(tag_end) = tag_end(rest) else {
            // Unterminated tag: nothing after it can be trusted as text.
            break;
        };
        let inner = &rest[name_start + name.len()..tag_end];
        i += tag_end + 1;
        if closing {
            if let Some((skipped, depth)) = &mut skip_until {
                if *skipped == name {
                    if *depth == 0 {
                        skip_until = None;
                    } else {
                        *depth -= 1;
                    }
                }
                continue;
            }
            if let Some(position) = stack.iter().rposition(|(n, _, _)| *n == name) {
                if position > 0 {
                    while stack.len() > position {
                        close_top(&mut stack);
                    }
                }
            }
            continue;
        }
        if let Some((skipped, depth)) = &mut skip_until {
            if *skipped == name && !VOID.contains(&name.as_str()) && !inner.trim_end().ends_with('/') {
                *depth += 1;
            }
            continue;
        }
        if DROPPED.contains(&name.as_str()) {
            dropped.push(name.clone());
            if RAW_TEXT.contains(&name.as_str()) {
                // Raw text: jump straight to the matching close tag without tokenising.
                let lower = html[i..].to_ascii_lowercase();
                match lower.find(&format!("</{name}")) {
                    Some(p) => {
                        let after = &html[i + p..];
                        i += p + after.find('>').map(|q| q + 1).unwrap_or(after.len());
                    }
                    None => i = bytes.len(),
                }
            } else if !VOID.contains(&name.as_str()) && !inner.trim_end().ends_with('/') {
                skip_until = Some((name, 0));
            }
            continue;
        }
        let attrs = parse_attrs(inner);
        if VOID.contains(&name.as_str()) || inner.trim_end().ends_with('/') {
            stack.last_mut().unwrap().2.push(Node::Element {
                name,
                attrs,
                children: Vec::new(),
            });
            continue;
        }
        if stack.len() > MAX_DEPTH {
            // Too deep to be a real note; keep the text, flatten the structure.
            continue;
        }
        // HTML auto-closes an open <p> or <li> when a sibling of the same kind starts.
        if matches!(name.as_str(), "p" | "li" | "tr" | "td" | "th")
            && stack.last().is_some_and(|(n, _, _)| *n == name)
        {
            close_top(&mut stack);
        }
        stack.push((name, attrs, Vec::new()));
    }
    while stack.len() > 1 {
        close_top(&mut stack);
    }
    stack.pop().map(|(_, _, children)| children).unwrap_or_default()
}

fn close_top(stack: &mut Vec<(String, Vec<(String, String)>, Vec<Node>)>) {
    if stack.len() < 2 {
        return;
    }
    let (name, attrs, children) = stack.pop().unwrap();
    stack.last_mut().unwrap().2.push(Node::Element {
        name,
        attrs,
        children,
    });
}

fn push_text(
    stack: &mut [(String, Vec<(String, String)>, Vec<Node>)],
    raw: &str,
    skipping: bool,
) {
    if skipping || raw.is_empty() {
        return;
    }
    stack
        .last_mut()
        .unwrap()
        .2
        .push(Node::Text(decode_entities(raw)));
}

/// Byte offset of the '>' that ends the tag starting at `rest[0]`, honouring quotes.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (index, c) in rest.char_indices().skip(1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(index),
            None => {}
        }
    }
    None
}

fn parse_attrs(inner: &str) -> Vec<(String, String)> {
    let mut attrs = Vec::new();
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' && chars[i] != '/' {
            i += 1;
        }
        if start == i {
            i += 1;
            continue;
        }
        let name: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let quote = chars[i];
                i += 1;
                let begin = i;
                while i < chars.len() && chars[i] != quote {
                    i += 1;
                }
                value = chars[begin..i].iter().collect();
                i += 1;
            } else {
                let begin = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                value = chars[begin..i].iter().collect();
            }
        }
        if attrs.len() < 32 {
            attrs.push((name, decode_entities(&value)));
        }
    }
    attrs
}

pub(crate) fn decode_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest[1..]
            .char_indices()
            .take(12)
            .find(|(_, c)| *c == ';')
            .map(|(i, _)| i + 1);
        let decoded = end.and_then(|end| {
            let body = &rest[1..end];
            if let Some(number) = body.strip_prefix('#') {
                let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    number.parse::<u32>().ok()
                };
                code.and_then(char::from_u32)
                    .filter(|c| !matches!(*c, '\0' | EDGE_OPEN | EDGE_CLOSE))
                    .map(|c| (c.to_string(), end))
            } else {
                named_entity(body).map(|s| (s.to_string(), end))
            }
        });
        match decoded {
            Some((text, end)) => {
                out.push_str(&text);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{a0}",
        "ensp" => "\u{2002}",
        "emsp" => "\u{2003}",
        "thinsp" => "\u{2009}",
        "ndash" => "–",
        "mdash" => "—",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "laquo" => "«",
        "raquo" => "»",
        "bull" => "•",
        "middot" => "·",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "divide" => "÷",
        "minus" => "−",
        "le" => "≤",
        "ge" => "≥",
        "ne" => "≠",
        "asymp" => "≈",
        "equiv" => "≡",
        "infin" => "∞",
        "sum" => "∑",
        "prod" => "∏",
        "radic" => "√",
        "part" => "∂",
        "nabla" => "∇",
        "isin" => "∈",
        "prop" => "∝",
        "rarr" => "→",
        "larr" => "←",
        "harr" => "↔",
        "rArr" => "⇒",
        "micro" => "µ",
        "sect" => "§",
        "para" => "¶",
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "phi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        _ => return None,
    })
}

// -------------------------------------------------------------- rendering

struct Ctx {
    images: Vec<Value>,
    plain: String,
    /// Emphasis markers that are open around the node being rendered.
    emphasis: Vec<&'static str>,
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> &'a str {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}
fn has_class(attrs: &[(String, String)], class: &str) -> bool {
    attr(attrs, "class").split_whitespace().any(|c| c == class)
}
fn is_block(node: &Node) -> bool {
    matches!(node, Node::Element { name, .. } if BLOCKS.contains(&name.as_str()))
}

fn render_blocks(nodes: &[Node], ctx: &mut Ctx, depth: usize) -> String {
    let mut out = String::new();
    let mut run: Vec<&Node> = Vec::new();
    fn flush(run: &mut Vec<&Node>, out: &mut String, ctx: &mut Ctx, depth: usize) {
        if run.is_empty() {
            return;
        }
        let nodes: Vec<&Node> = std::mem::take(run);
        let (markdown, plain) = render_inline(&nodes, ctx, depth, false);
        let markdown = markdown.trim();
        if !markdown.is_empty() {
            out.push_str(&guard_line_starts(markdown));
            out.push_str("\n\n");
            ctx.plain.push_str(plain.trim());
            ctx.plain.push_str("\n\n");
        }
    }
    for node in nodes {
        if !is_block(node) {
            run.push(node);
            continue;
        }
        flush(&mut run, &mut out, ctx, depth);
        let Node::Element {
            name,
            attrs,
            children,
        } = node
        else {
            continue;
        };
        if depth >= MAX_DEPTH {
            let (markdown, plain) = render_inline(&children.iter().collect::<Vec<_>>(), ctx, depth, false);
            out.push_str(markdown.trim());
            out.push_str("\n\n");
            ctx.plain.push_str(plain.trim());
            ctx.plain.push_str("\n\n");
            continue;
        }
        match name.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = name[1..].parse::<usize>().unwrap_or(2);
                let (markdown, plain) =
                    render_inline(&children.iter().collect::<Vec<_>>(), ctx, depth + 1, false);
                let line = markdown.replace('\n', " ");
                if !line.trim().is_empty() {
                    out.push_str(&"#".repeat(level));
                    out.push(' ');
                    out.push_str(line.trim());
                    out.push_str("\n\n");
                    ctx.plain.push_str(plain.trim());
                    ctx.plain.push_str("\n\n");
                }
            }
            "blockquote" => {
                let inner = render_blocks(children, ctx, depth + 1);
                for line in inner.trim().lines() {
                    out.push_str(if line.is_empty() { ">" } else { "> " });
                    out.push_str(line);
                    out.push('\n');
                }
                out.push('\n');
            }
            "ul" | "ol" => {
                let ordered = name == "ol";
                let mut number = attr(attrs, "start").parse::<usize>().unwrap_or(1);
                for child in children {
                    let Node::Element {
                        name: child_name,
                        children: item,
                        ..
                    } = child
                    else {
                        continue;
                    };
                    if child_name != "li" {
                        continue;
                    }
                    let marker = if ordered {
                        format!("{number}. ")
                    } else {
                        "- ".to_string()
                    };
                    number += 1;
                    let inner = render_blocks(item, ctx, depth + 1);
                    let indent = " ".repeat(marker.len());
                    let lines: Vec<&str> = inner.trim().lines().collect();
                    let mut first = true;
                    for (index, line) in lines.iter().enumerate() {
                        // Keep "text + nested list" items tight: no blank line before the nested list.
                        if line.is_empty()
                            && lines[index + 1..]
                                .iter()
                                .find(|l| !l.is_empty())
                                .is_some_and(|l| is_list_line(l))
                        {
                            continue;
                        }
                        if first {
                            out.push_str(&marker);
                            first = false;
                        } else if !line.is_empty() {
                            out.push_str(&indent);
                        }
                        out.push_str(line);
                        out.push('\n');
                    }
                    if first {
                        out.push_str(marker.trim_end());
                        out.push('\n');
                    }
                }
                out.push('\n');
            }
            "pre" => {
                let raw = text_content(children);
                let body = raw.trim_matches('\n');
                if has_class(attrs, "math") {
                    let math = body.trim().trim_start_matches("$$").trim_end_matches("$$").trim();
                    out.push_str("$$\n");
                    out.push_str(math);
                    out.push_str("\n$$\n\n");
                } else {
                    let longest = longest_run(body, '`');
                    let fence = "`".repeat(longest.max(2) + 1);
                    out.push_str(&fence);
                    out.push('\n');
                    out.push_str(body);
                    out.push('\n');
                    out.push_str(&fence);
                    out.push_str("\n\n");
                }
                ctx.plain.push_str(body);
                ctx.plain.push_str("\n\n");
            }
            "table" => out.push_str(&render_table(children, ctx, depth + 1)),
            "hr" => out.push_str("---\n\n"),
            "li" | "p" | "figcaption" | "summary" | "dt" | "dd" | "address" => {
                if children.iter().any(is_block) {
                    out.push_str(&render_blocks(children, ctx, depth + 1));
                } else {
                    let (markdown, plain) =
                        render_inline(&children.iter().collect::<Vec<_>>(), ctx, depth + 1, false);
                    if !markdown.trim().is_empty() {
                        out.push_str(&guard_line_starts(markdown.trim()));
                        out.push_str("\n\n");
                        ctx.plain.push_str(plain.trim());
                        ctx.plain.push_str("\n\n");
                    }
                }
            }
            _ => out.push_str(&render_blocks(children, ctx, depth + 1)),
        }
    }
    flush(&mut run, &mut out, ctx, depth);
    out
}

fn render_table(children: &[Node], ctx: &mut Ctx, depth: usize) -> String {
    fn rows<'a>(nodes: &'a [Node], out: &mut Vec<&'a Node>) {
        for node in nodes {
            if let Node::Element { name, children, .. } = node {
                match name.as_str() {
                    "tr" => out.push(node),
                    "thead" | "tbody" | "tfoot" => rows(children, out),
                    _ => {}
                }
            }
        }
    }
    let mut found = Vec::new();
    rows(children, &mut found);
    let mut table: Vec<(bool, Vec<String>)> = Vec::new();
    for row in found {
        let Node::Element { children, .. } = row else {
            continue;
        };
        let mut cells = Vec::new();
        let mut header = false;
        for cell in children {
            let Node::Element { name, children, .. } = cell else {
                continue;
            };
            if name != "td" && name != "th" {
                continue;
            }
            header |= name == "th";
            let (markdown, plain) =
                render_inline(&children.iter().collect::<Vec<_>>(), ctx, depth + 1, true);
            ctx.plain.push_str(plain.trim());
            ctx.plain.push('\t');
            cells.push(markdown.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        if !cells.is_empty() {
            ctx.plain.push('\n');
            table.push((header, cells));
        }
    }
    if table.is_empty() {
        return String::new();
    }
    let width = table.iter().map(|(_, cells)| cells.len()).max().unwrap_or(1);
    let line = |cells: &[String]| {
        let mut row = String::from("|");
        for index in 0..width {
            row.push(' ');
            row.push_str(cells.get(index).map(String::as_str).unwrap_or(""));
            row.push_str(" |");
        }
        row.push('\n');
        row
    };
    let mut out = String::new();
    // GFM requires a header row; a table without <th> gets an empty one.
    let body_start = if table[0].0 {
        out.push_str(&line(&table[0].1));
        1
    } else {
        out.push_str(&line(&[]));
        0
    };
    out.push('|');
    out.push_str(&" --- |".repeat(width));
    out.push('\n');
    for (_, cells) in &table[body_start..] {
        out.push_str(&line(cells));
    }
    out.push('\n');
    ctx.plain.push('\n');
    out
}

/// Returns (markdown, plain text) for inline content.
fn render_inline(nodes: &[&Node], ctx: &mut Ctx, depth: usize, in_table: bool) -> (String, String) {
    let mut markdown = String::new();
    let mut plain = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => {
                let collapsed = collapse_whitespace(text);
                markdown.push_str(&escape_text(&collapsed, in_table));
                plain.push_str(&collapsed);
            }
            Node::Element {
                name,
                attrs,
                children,
            } => {
                let inner_nodes: Vec<&Node> = children.iter().collect();
                if depth >= MAX_DEPTH {
                    let text = collapse_whitespace(&text_content(children));
                    markdown.push_str(&escape_text(&text, in_table));
                    plain.push_str(&text);
                    continue;
                }
                match name.as_str() {
                    "br" => {
                        markdown.push_str(if in_table { " " } else { "  \n" });
                        plain.push('\n');
                    }
                    "img" => {
                        let alt = collapse_whitespace(attr(attrs, "alt"));
                        let key = attr(attrs, "data-attachment-key");
                        let src = attr(attrs, "src");
                        let label = if alt.is_empty() { "图片".to_string() } else { alt };
                        if key.len() == 8
                            && key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                        {
                            ctx.images.push(json!({"ref":format!("zotero-image:{key}"),"kind":"attachment","key":key}));
                            markdown.push_str(&format!(
                                "![{}](zotero-image:{key})",
                                escape_text(&label, true)
                            ));
                        } else if src.starts_with("data:image/") && src.len() <= 3 * 1024 * 1024 {
                            let reference = format!("zotero-inline:{}", ctx.images.len() + 1);
                            ctx.images.push(
                                json!({"ref":reference,"kind":"inline","dataUrl":src}),
                            );
                            markdown.push_str(&format!(
                                "![{}]({reference})",
                                escape_text(&label, true)
                            ));
                        } else {
                            ctx.images.push(json!({"ref":"","kind":"remote-not-loaded"}));
                            markdown.push_str(&format!("〔未加载的外部图片：{}〕", escape_text(&label, in_table)));
                        }
                        plain.push_str(&format!("[{label}]"));
                    }
                    "strong" | "b" => wrap(&mut markdown, &mut plain, "**", &inner_nodes, ctx, depth, in_table),
                    "em" | "i" => wrap(&mut markdown, &mut plain, "*", &inner_nodes, ctx, depth, in_table),
                    "s" | "del" | "strike" => wrap(&mut markdown, &mut plain, "~~", &inner_nodes, ctx, depth, in_table),
                    "code" | "kbd" | "samp" | "tt" => {
                        let raw = collapse_whitespace(&text_content(children));
                        if !raw.trim().is_empty() {
                            let ticks = "`".repeat(longest_run(&raw, '`') + 1);
                            let pad = if raw.starts_with('`') || raw.ends_with('`') { " " } else { "" };
                            markdown.push_str(&format!("{ticks}{pad}{}{pad}{ticks}", raw.replace('|', if in_table { "\\|" } else { "|" })));
                            plain.push_str(&raw);
                        }
                    }
                    "sub" | "sup" => {
                        let raw = collapse_whitespace(&text_content(children));
                        let converted = script_text(&raw, name == "sup");
                        markdown.push_str(&escape_text(&converted, in_table));
                        plain.push_str(&converted);
                    }
                    "a" => {
                        let (inner_md, inner_plain) = render_inline(&inner_nodes, ctx, depth + 1, in_table);
                        let href = attr(attrs, "href").trim();
                        let lower = href.to_ascii_lowercase();
                        let safe = (lower.starts_with("https://") || lower.starts_with("http://"))
                            && !href.contains(char::is_whitespace)
                            && href.len() <= 2000;
                        if safe && !inner_md.trim().is_empty() {
                            markdown.push_str(&format!(
                                "[{}]({})",
                                inner_md.trim(),
                                href.replace('(', "%28").replace(')', "%29").replace('<', "%3C").replace('>', "%3E").replace('|', "%7C")
                            ));
                        } else {
                            markdown.push_str(&inner_md);
                        }
                        plain.push_str(&inner_plain);
                    }
                    "span" if has_class(attrs, "math") => {
                        let raw = text_content(children);
                        let math = raw.trim().trim_matches('$').trim();
                        if !math.is_empty() {
                            let line = math.replace('\n', " ");
                            markdown.push_str(&format!("${}$", if in_table { table_safe_math(&line) } else { line }));
                            plain.push_str(&format!("${math}$"));
                        }
                    }
                    _ => {
                        // Unknown or presentational element: keep its content only.
                        let block_like = BLOCKS.contains(&name.as_str());
                        if block_like && !markdown.ends_with(' ') && !markdown.is_empty() {
                            markdown.push(' ');
                            plain.push(' ');
                        }
                        let (inner_md, inner_plain) = render_inline(&inner_nodes, ctx, depth + 1, in_table);
                        markdown.push_str(&inner_md);
                        plain.push_str(&inner_plain);
                        if block_like {
                            markdown.push(' ');
                            plain.push(' ');
                        }
                    }
                }
            }
        }
    }
    (markdown, plain)
}

fn wrap(
    markdown: &mut String,
    plain: &mut String,
    marker: &'static str,
    nodes: &[&Node],
    ctx: &mut Ctx,
    depth: usize,
    in_table: bool,
) {
    // Emphasis of this kind is already open: marking it again adds nothing, and the doubled
    // marker would read as something else (`**x**` for nested <em>, a code fence for `~~~~`).
    let nested = ctx.emphasis.contains(&marker);
    if !nested {
        ctx.emphasis.push(marker);
    }
    let (inner_md, inner_plain) = render_inline(nodes, ctx, depth + 1, in_table);
    if !nested {
        ctx.emphasis.pop();
    }
    plain.push_str(&inner_plain);
    let trimmed = inner_md.trim();
    if nested || trimmed.is_empty() {
        markdown.push_str(&inner_md);
        return;
    }
    // Emphasis markers must hug the text; move surrounding spaces outside.
    if inner_md.starts_with(char::is_whitespace) {
        markdown.push(' ');
    }
    markdown.push(EDGE_OPEN);
    markdown.push_str(marker);
    markdown.push_str(trimmed);
    markdown.push_str(marker);
    markdown.push(EDGE_CLOSE);
    if inner_md.ends_with(char::is_whitespace) {
        markdown.push(' ');
    }
}

/// Characters next to which an emphasis marker always works: whitespace and punctuation.
/// Deliberately narrow, so that an unrecognised symbol gets a separator it did not need
/// rather than leaving literal asterisks in the text.
fn boundary_safe(c: char) -> bool {
    c.is_whitespace()
        || c.is_ascii_punctuation()
        || matches!(c,
            '\u{a1}' | '\u{a7}' | '\u{ab}' | '\u{b6}' | '\u{b7}' | '\u{bb}' | '\u{bf}'
            | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{2043}' | '\u{2045}'..='\u{2051}' | '\u{2053}'..='\u{205e}'
            | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301f}' | '\u{30fb}'
            | '\u{ff01}'..='\u{ff03}' | '\u{ff05}'..='\u{ff0a}' | '\u{ff0c}'..='\u{ff0f}' | '\u{ff1a}' | '\u{ff1b}'
            | '\u{ff1f}' | '\u{ff20}' | '\u{ff3b}'..='\u{ff3d}' | '\u{ff3f}' | '\u{ff5b}' | '\u{ff5d}' | '\u{ff5f}'..='\u{ff65}')
}

/// Makes the emphasis markers written by `wrap` unambiguous and removes the edge marks.
///
/// CommonMark only reads `**` as the start or end of emphasis when the characters around
/// it allow it. `**来源：**供应商` stays literal, because the closing marker follows
/// punctuation and is followed by a letter; the same holds for an opening marker between a
/// letter and punctuation, and two adjacent emphasised spans merge into one run of
/// asterisks. An invisible character reference is inserted in exactly those places.
fn settle_emphasis(markdown: &str) -> String {
    if !markdown.contains([EDGE_OPEN, EDGE_CLOSE]) {
        return markdown.to_string();
    }
    let is_edge = |c: char| c == EDGE_OPEN || c == EDGE_CLOSE;
    let punctuation_like = |c: char| !c.is_alphanumeric() && !c.is_whitespace();
    let chars: Vec<char> = markdown.chars().collect();
    let mut out = String::with_capacity(markdown.len() + 16);
    for (index, &c) in chars.iter().enumerate() {
        if !is_edge(c) {
            out.push(c);
            continue;
        }
        let following = chars[index + 1..].iter().copied().find(|x| !is_edge(*x));
        if c == EDGE_OPEN {
            let Some(marker) = following else { continue };
            let before = out.chars().next_back();
            let inside = chars[index + 1..].iter().copied().find(|x| !is_edge(*x) && *x != marker);
            if before.is_some_and(|b| !boundary_safe(b)) && inside.is_some_and(punctuation_like) {
                out.push_str(EDGE_SEPARATOR);
            }
        } else {
            let Some(marker) = out.chars().next_back() else { continue };
            let inside = out.chars().rev().find(|x| *x != marker);
            let reopens = chars.get(index + 1) == Some(&EDGE_OPEN) && following == Some(marker);
            if reopens || (inside.is_some_and(punctuation_like) && following.is_some_and(|n| !boundary_safe(n))) {
                out.push_str(EDGE_SEPARATOR);
            }
        }
    }
    out
}

/// GFM ends a table cell at every `|`, also inside a formula, which breaks the formula and
/// pushes the remaining cells out of the row. Bars are therefore written as commands:
/// `\vert` / `\Vert` in math and `\textbar` / `\textbardbl` inside `\text{…}`.
fn table_safe_math(math: &str) -> String {
    let chars: Vec<char> = math.chars().collect();
    let mut out = String::with_capacity(math.len() + 8);
    // Brace depths at which a text-mode group (`\text{`, `\textbf{` …) was opened.
    let mut text_groups: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let mut text_command = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let in_text = !text_groups.is_empty();
        match c {
            '\\' => {
                let Some(&next) = chars.get(i + 1) else {
                    out.push('\\');
                    break;
                };
                if next == '|' {
                    out.push_str(if in_text { "\\textbardbl " } else { "\\Vert " });
                    i += 2;
                } else if next.is_ascii_alphabetic() {
                    let end = (i + 1..chars.len()).find(|j| !chars[*j].is_ascii_alphabetic()).unwrap_or(chars.len());
                    let name: String = chars[i + 1..end].iter().collect();
                    text_command = (name.starts_with("text") && name != "textstyle" && name != "textcolor") || name == "mbox" || name == "hbox";
                    out.push('\\');
                    out.push_str(&name);
                    i = end;
                } else {
                    // An escaped character such as `\{`, `\\` or `\,` is copied as a pair.
                    out.push('\\');
                    out.push(next);
                    text_command = false;
                    i += 2;
                }
                continue;
            }
            '{' => {
                depth += 1;
                if text_command {
                    text_groups.push(depth);
                }
                text_command = false;
                out.push(c);
            }
            '}' => {
                if text_groups.last() == Some(&depth) {
                    text_groups.pop();
                }
                depth = depth.saturating_sub(1);
                text_command = false;
                out.push(c);
            }
            '|' => {
                out.push_str(if in_text { "\\textbar " } else { "\\vert " });
                text_command = false;
            }
            c if c.is_whitespace() => out.push(c),
            _ => {
                text_command = false;
                out.push(c);
            }
        }
        i += 1;
    }
    out
}

fn text_content(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(text),
            Node::Element { name, children, .. } => {
                if name == "br" {
                    out.push('\n');
                }
                out.push_str(&text_content(children));
            }
        }
    }
    out
}

fn first_heading(nodes: &[Node]) -> Option<String> {
    for node in nodes {
        if let Node::Element { name, children, .. } = node {
            if matches!(name.as_str(), "h1" | "h2" | "h3" | "h4") {
                let text = collapse_whitespace(&text_content(children));
                if !text.trim().is_empty() {
                    return Some(text.trim().to_string());
                }
            }
            if matches!(name.as_str(), "div" | "section" | "article" | "header" | "main") {
                if let Some(found) = first_heading(children) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() && c != '\u{a0}' {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(if c == '\u{a0}' { ' ' } else { c });
            space = false;
        }
    }
    out
}

fn is_list_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    trimmed.starts_with("- ") || (digits > 0 && trimmed[digits..].starts_with(". "))
}

fn longest_run(text: &str, target: char) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for c in text.chars() {
        if c == target {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

fn script_text(raw: &str, superscript: bool) -> String {
    const SUPER: &str = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿⁱ";
    const SUB: &str = "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₙᵢ";
    const PLAIN: &str = "0123456789+-=()ni";
    let table: Vec<char> = if superscript { SUPER } else { SUB }.chars().collect();
    let plain: Vec<char> = PLAIN.chars().collect();
    let mapped: Option<String> = raw
        .chars()
        .map(|c| plain.iter().position(|p| *p == c).map(|i| table[i]))
        .collect();
    match mapped {
        Some(text) if !text.is_empty() => text,
        _ if raw.trim().is_empty() => String::new(),
        _ => format!("{}({})", if superscript { "^" } else { "_" }, raw.trim()),
    }
}

/// True when `inner` reads like LaTeX rather than prose containing dollar amounts.
fn looks_like_math(inner: &str) -> bool {
    !inner.is_empty()
        && inner.len() <= 4000
        && !inner.starts_with(char::is_whitespace)
        && !inner.ends_with(char::is_whitespace)
        && inner.contains(['\\', '^', '_', '{', '='])
}

/// Escapes characters that would otherwise be interpreted as Markdown. Dollar-delimited
/// spans that look like LaTeX are kept verbatim so formulas written as plain text survive.
fn escape_text(text: &str, in_table: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '$' {
            let double = i + 1 < chars.len() && chars[i + 1] == '$';
            let open = if double { 2 } else { 1 };
            let mut j = i + open;
            let mut close = None;
            while j < chars.len() {
                if chars[j] == '$' && (!double || (j + 1 < chars.len() && chars[j + 1] == '$')) {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close) = close {
                let inner: String = chars[i + open..close].iter().collect();
                if looks_like_math(&inner) {
                    let mark = if double { "$$" } else { "$" };
                    out.push_str(mark);
                    out.push_str(&if in_table { table_safe_math(&inner) } else { inner });
                    out.push_str(mark);
                    i = close + open;
                    continue;
                }
            }
            out.push_str("\\$");
            i += 1;
            continue;
        }
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' => {
                out.push('\\');
                out.push(c);
            }
            // Text such as "&copy;" was typed literally; unescaped it would turn into ©.
            '&' if starts_reference(&chars[i + 1..]) => out.push_str("\\&"),
            '|' if in_table => out.push_str("\\|"),
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

/// True when the characters after an `&` complete a character reference (`copy;`, `#8203;`).
fn starts_reference(rest: &[char]) -> bool {
    let mut length = 0;
    for (index, c) in rest.iter().take(34).enumerate() {
        match c {
            ';' => return length > 0,
            '#' if index == 0 => {}
            c if c.is_ascii_alphanumeric() => length += 1,
            _ => return false,
        }
    }
    false
}

/// Prevents paragraph text from being read as a heading, list or quote marker.
fn guard_line_starts(paragraph: &str) -> String {
    paragraph
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
            if trimmed.starts_with(['#', '+', '-', '=']) {
                format!("\\{trimmed}")
            } else if digits > 0
                && digits <= 9
                && trimmed[digits..].starts_with(['.', ')'])
                && trimmed[digits + 1..].starts_with([' ', '\t'])
            {
                format!("{}\\{}", &trimmed[..digits], &trimmed[digits..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalise_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
            out.push('\n');
        } else {
            blank = 0;
            out.push_str(line.trim_end_matches([' ', '\t']).trim_end_matches('\r'));
            // Preserve Markdown hard breaks (two trailing spaces).
            if line.ends_with("  ") {
                out.push_str("  ");
            }
            out.push('\n');
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_handlers_and_frames_never_reach_markdown() {
        let note = note_from_html(
            "<div data-schema-version=\"9\"><p onclick=\"alert(1)\">Safe <b>text</b></p>\
             <script>alert('</p><p>x')</script><style>p{color:red}</style>\
             <iframe src=\"https://evil.invalid\"></iframe>\
             <img src=\"x\" onerror=\"alert(2)\"><svg><script>alert(3)</script><text>hidden</text></svg>\
             <a href=\"javascript:alert(4)\">link</a><a href=\"https://example.org/a(b)\">ok</a>\
             <object data=\"x\">fallback</object></div>",
        );
        for forbidden in ["alert", "onclick", "onerror", "javascript:", "<script", "<iframe", "evil.invalid", "hidden", "fallback", "color:red"] {
            assert!(!note.markdown.contains(forbidden), "{forbidden} leaked: {}", note.markdown);
            assert!(!note.text.contains(forbidden), "{forbidden} leaked into text");
        }
        assert!(note.markdown.contains("Safe **text**"));
        assert!(note.markdown.contains("[ok](https://example.org/a%28b%29)"));
        assert!(note.markdown.contains("link"));
        assert!(note.dropped.contains(&"script".to_string()));
        assert!(note.dropped.contains(&"iframe".to_string()));
        assert!(note.dropped.contains(&"svg".to_string()));
    }

    #[test]
    fn literal_markup_in_text_is_escaped_not_interpreted() {
        let note = note_from_html("<p>&lt;script&gt;alert(1)&lt;/script&gt; *not bold* [x](javascript:1) # no heading</p><p># heading-like</p><p>1. not a list</p>");
        assert!(note.markdown.contains("\\<script\\>"));
        assert!(note.markdown.contains("\\*not bold\\*"));
        assert!(note.markdown.contains("\\[x\\]"));
        assert!(note.markdown.contains("\\# heading-like"));
        assert!(note.markdown.contains("1\\. not a list"));
        assert_eq!(note.title, "<script>alert(1)</script> *not bold* [x](javascript:1) # no heading");
    }

    #[test]
    fn headings_lists_tables_and_code_keep_their_structure() {
        let note = note_from_html(
            "<h1>Summary</h1><p>Intro<br>second line</p>\
             <ul><li>one</li><li>two<ol><li>nested a</li><li>nested b</li></ol></li></ul>\
             <blockquote><p>quoted</p></blockquote>\
             <table><thead><tr><th>Method</th><th>RMSE</th></tr></thead><tbody><tr><td>A|B</td><td>0.12</td></tr></tbody></table>\
             <table><tr><td>plain</td><td>cells</td></tr></table>\
             <pre>let x = `1`;\n  indented</pre><hr><p>after</p>",
        );
        let md = &note.markdown;
        assert!(md.starts_with("# Summary"));
        assert!(md.contains("Intro  \nsecond line"));
        assert!(md.contains("- one\n- two\n  1. nested a\n  2. nested b"));
        assert!(md.contains("> quoted"));
        assert!(md.contains("| Method | RMSE |\n| --- | --- |\n| A\\|B | 0.12 |"));
        assert!(md.contains("|  |  |\n| --- | --- |\n| plain | cells |"));
        assert!(md.contains("```\nlet x = `1`;\n  indented\n```"));
        assert!(md.contains("---"));
        assert_eq!(note.title, "Summary");
        assert!(note.text.contains("nested b"));
    }

    #[test]
    fn math_survives_and_prices_are_escaped() {
        let note = note_from_html(
            "<p>Inline <span class=\"math\">$E = mc^2$</span> and raw $\\sigma_y = 250$ MPa, costs $5 and $10.</p>\
             <pre class=\"math\">$$\\int_0^1 x\\,dx$$</pre><p>CO<sub>2</sub> and x<sup>2</sup>, T<sub>max</sub></p>",
        );
        assert!(note.markdown.contains("$E = mc^2$"));
        assert!(note.markdown.contains("$\\sigma_y = 250$"));
        assert!(note.markdown.contains("costs \\$5 and \\$10."));
        assert!(note.markdown.contains("$$\n\\int_0^1 x\\,dx\n$$"));
        assert!(note.markdown.contains("CO₂ and x²"));
        assert!(note.markdown.contains("T\\_(max)"));
    }

    #[test]
    fn images_become_references_and_remote_images_are_not_loaded() {
        let note = note_from_html(
            "<p><img data-attachment-key=\"ABCD1234\" alt=\"Fig 1\" width=\"300\">\
             <img src=\"data:image/png;base64,AAAA\"><img src=\"https://tracker.invalid/p.png\" alt=\"pixel\"></p>",
        );
        assert!(note.markdown.contains("![Fig 1](zotero-image:ABCD1234)"));
        assert!(note.markdown.contains("(zotero-inline:2)"));
        assert!(!note.markdown.contains("tracker.invalid"));
        assert!(note.markdown.contains("未加载的外部图片：pixel"));
        assert_eq!(note.images.len(), 3);
        assert_eq!(note.images[0]["key"], "ABCD1234");
        assert_eq!(note.images[1]["dataUrl"], "data:image/png;base64,AAAA");
    }

    #[test]
    fn malformed_and_hostile_structure_terminates() {
        let deep = "<div>".repeat(5000) + "text" + &"</div>".repeat(5000);
        assert!(note_from_html(&deep).text.contains("text"));
        let unclosed = note_from_html("<p>one<p>two<b>bold<i>both</p><p>three <unknown attr='>'>kept</unknown> < 3");
        assert!(unclosed.text.contains("one"));
        assert!(unclosed.text.contains("kept"));
        assert!(unclosed.markdown.contains("\\< 3"));
        assert_eq!(note_from_html("").markdown, "");
        assert!(!note_from_html("<script>never closed <p>secret</p>").text.contains("secret"));
        assert!(!note_from_html("<p>ok</p><a href=\"x").text.contains("href"));
    }

    #[test]
    fn entities_decode_once() {
        assert_eq!(decode_entities("a &amp;lt; b &#x41;&#66; &alpha; &unknown; &"), "a &lt; b AB α &unknown; &");
    }

    /// Cells of a Markdown table row, split the way GFM does (an escaped `\|` stays inside).
    fn cells(row: &str) -> Vec<String> {
        let mut out = vec![String::new()];
        let mut escaped = false;
        for c in row.trim().trim_start_matches('|').trim_end_matches('|').chars() {
            if c == '|' && !escaped {
                out.push(String::new());
            } else {
                out.last_mut().unwrap().push(c);
            }
            escaped = c == '\\' && !escaped;
        }
        out.iter().map(|cell| cell.trim().to_string()).collect()
    }

    #[test]
    fn formulas_with_bars_keep_their_table_cell() {
        // Shape of a table written by a summarising plugin: formulas are <span class="math">.
        let note = note_from_html(
            "<table><thead><tr><th>指标</th><th>定义</th><th>说明</th></tr></thead><tbody>\
             <tr><td><strong>NLL</strong></td><td><span class=\"math\">$-\\frac{1}{N}\\sum \\log p(y_i|\\mathbf{x}_i)$</span></td><td>概率指标</td></tr>\
             <tr><td>范数</td><td><span class=\"math\">$\\|x\\|_2 + \\text{a|b} + \\textbf{c\\|d}$</span></td><td>文本模式</td></tr>\
             <tr><td>纯文本公式</td><td>$|y_i - \\hat{y}_i| = 1$ 与 a|b</td><td><a href=\"https://example.org/a|b\">链接</a></td></tr>\
             </tbody></table>",
        );
        let rows: Vec<Vec<String>> = note.markdown.lines().map(cells).collect();
        assert_eq!(rows.len(), 5, "{}", note.markdown);
        assert!(rows.iter().all(|row| row.len() == 3), "{}", note.markdown);
        assert_eq!(rows[2][1], "$-\\frac{1}{N}\\sum \\log p(y_i\\vert \\mathbf{x}_i)$");
        assert_eq!(rows[2][2], "概率指标");
        assert_eq!(rows[3][1], "$\\Vert x\\Vert _2 + \\text{a\\textbar b} + \\textbf{c\\textbardbl d}$");
        assert_eq!(rows[4][1], "$\\vert y_i - \\hat{y}_i\\vert = 1$ 与 a\\|b");
        assert_eq!(rows[4][2], "[链接](https://example.org/a%7Cb)");
        // The plain text keeps the formula as written, and formulas outside tables are untouched.
        assert!(note.text.contains("p(y_i|\\mathbf{x}_i)"));
        assert_eq!(note_from_html("<p><span class=\"math\">$p(a|b) + \\|x\\|$</span></p>").markdown, "$p(a|b) + \\|x\\|$");
    }

    #[test]
    fn emphasis_stays_emphasis_next_to_punctuation_and_other_emphasis() {
        let md = |html: &str| note_from_html(html).markdown;
        // Unchanged where CommonMark already accepts the markers.
        assert_eq!(md("<p>plain <b>bold</b> text, <em>斜体</em>。中<b>文</b>字</p>"), "plain **bold** text, *斜体*。中**文**字");
        // A closing marker after punctuation and before a letter would stay literal.
        assert_eq!(md("<p><strong>AI 来源：</strong>供应商：fixture</p>"), "**AI 来源：**&#8203;供应商：fixture");
        assert_eq!(md("<p>参见<strong>“引言”</strong>一节，<b>(a)</b>b</p>"), "参见&#8203;**“引言”**&#8203;一节，**(a)**&#8203;b");
        assert_eq!(md("<p><b><i>标题：</i></b>正文 <s><b>旧：</b></s>新</p>"), "***标题：***&#8203;正文 ~~**旧：**~~&#8203;新");
        // Adjacent spans would merge into one run of asterisks.
        assert_eq!(md("<p><b>a</b><b>b</b> <i>c</i><b>d</b></p>"), "**a**&#8203;**b** *c*&#8203;**d**");
        // Nesting the same kind twice is one emphasis, not a different marker.
        assert_eq!(md("<p><em><i>x</i></em> <s><del>y</del></s> <b>a<strong>b</strong></b></p>"), "*x* ~~y~~ **ab**");
        assert_eq!(md("<p><b> spaced </b>and<i></i> empty</p>"), "**spaced** and empty");
        // The separator never reaches the plain text, and the edge marks never leave this module.
        let note = note_from_html("<h2><strong>结论：</strong>有效</h2><ul><li><b>要点：</b>内容 \u{fdd0}&#xfdd1;</li></ul>");
        assert_eq!(note.markdown, "## **结论：**&#8203;有效\n\n- **要点：**&#8203;内容 \\&#xfdd1;");
        assert_eq!(note.text, "结论：有效\n\n要点：内容 &#xfdd1;");
        assert_eq!(note.title, "结论：有效");
    }

    #[test]
    fn literal_character_references_are_not_decoded_a_second_time() {
        let note = note_from_html("<p>AT&amp;T &amp;copy; &amp;#8203; &amp;lt;b&amp;gt; a &amp; b &amp;notareference</p>");
        assert_eq!(note.markdown, "AT&T \\&copy; \\&#8203; \\&lt;b\\&gt; a & b &notareference");
        assert_eq!(note.text, "AT&T &copy; &#8203; &lt;b&gt; a & b &notareference");
    }
}
