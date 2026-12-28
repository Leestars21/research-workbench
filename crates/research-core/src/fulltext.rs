//! Full-text passages: search over indexed attachments and the PDF text-layer index.
//!
//! Two parsers feed `chunks`: MinerU caches (structured, parser page numbers) and the PDF
//! text layer extracted by the reader (physical pages by construction). A parser page is
//! only treated as a physical page after it was checked against the PDF text layer.

use crate::{attachments, err, hash, now, text, Core, CoreResult};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;

const TEXT_INDEX_REVISION: &str = "pdfjs-text-r1";
pub(crate) const CONTENT_COMPARISON_REVISION: &str = "narrative-identity-r1";

pub(crate) fn content_comparison_current(comparison: &Value, text_index: &Value) -> bool {
    comparison["revision"] == CONTENT_COMPARISON_REVISION
        && comparison["pdfSha256"] == text_index["sha256"]
}
const MAX_PAGES: usize = 3000;
const MAX_PAGE_CHARS: usize = 200_000;
const PAGE_CHUNK_CHARS: usize = 1800;
/// Share of located passages that must lie on the page the parser states.
const VERIFIED_PERCENT: usize = 85;
/// Share of located passages on a different page from which the parser pages count as wrong.
const MISMATCH_PERCENT: usize = 50;

/// Lower-cased letters and digits only: robust against spacing, hyphenation and ligature
/// differences between the PDF text layer and a parser's output.
pub(crate) fn fold(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    fold_into(value, |c, _| out.push(c));
    out
}
fn fold_into(value: &str, mut push: impl FnMut(char, usize)) {
    for (offset, c) in value.char_indices() {
        let expanded: &str = match c {
            'ﬀ' => "ff",
            'ﬁ' => "fi",
            'ﬂ' => "fl",
            'ﬃ' => "ffi",
            'ﬄ' => "ffl",
            'ﬅ' | 'ﬆ' => "st",
            _ => "",
        };
        if !expanded.is_empty() {
            expanded.chars().for_each(|e| push(e, offset));
        } else if c.is_alphanumeric() {
            c.to_lowercase().for_each(|l| push(l, offset));
        }
    }
}

/// One page of the PDF text layer with a map from folded characters back to the original.
struct PageText {
    original: String,
    folded: Vec<char>,
    folded_text: String,
    /// Byte offset in `original` of each folded character.
    map: Vec<usize>,
}
impl PageText {
    fn new(original: String) -> Self {
        let mut folded = Vec::new();
        let mut map = Vec::new();
        fold_into(&original, |c, offset| {
            folded.push(c);
            map.push(offset);
        });
        let folded_text = folded.iter().collect();
        Self { original, folded, folded_text, map }
    }
    /// Character index of `probe` when it occurs exactly once on the page.
    fn unique(&self, probe: &str) -> Option<usize> {
        let first = self.folded_text.find(probe)?;
        let after = first + probe.chars().next().map(char::len_utf8).unwrap_or(1);
        if self.folded_text[after..].contains(probe) {
            return None;
        }
        Some(self.folded_text[..first].chars().count())
    }
}
/// Minimum folded length of a passage that is compared with the PDF text.
const ALIGN_MIN: usize = 40;
const ANCHOR: usize = 12;
/// Longest run of PDF characters that may be absent from the parser text at one place.
const MAX_GAP: usize = 3;
/// Largest edit distance, relative to the passage length, at which a passage still counts
/// as the same text as a region of the page. Lost letters cost a few percent; a different
/// paragraph of the same paper differs by far more.
const MAX_DIFFERENCE_PERCENT: usize = 18;

/// Edit distance between `a` and `b` when it is at most `limit`, else `None`.
fn banded_distance(a: &[char], b: &[char], limit: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let width = b.len() + 1;
    let unreachable = usize::MAX / 2;
    let mut previous = vec![unreachable; width];
    let mut current = vec![unreachable; width];
    for (j, cell) in previous.iter_mut().enumerate().take(limit.min(b.len()) + 1) {
        *cell = j;
    }
    for i in 1..=a.len() {
        let low = i.saturating_sub(limit).max(1);
        let high = (i + limit).min(b.len());
        current.iter_mut().for_each(|cell| *cell = unreachable);
        if i <= limit {
            current[0] = i;
        }
        let mut best = current[0];
        for j in low..=high {
            let substitution = previous[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let value = substitution.min(previous[j] + 1).min(current[j - 1] + 1);
            current[j] = value;
            best = best.min(value);
        }
        if best > limit {
            return None;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    Some(previous[b.len()]).filter(|distance| *distance <= limit)
}

/// Walks the unanchored end of a passage along the page text, allowing letters that the
/// parser lost. Both slices are given in walking order. Returns the number of page
/// characters covered, or `None` when the two do not follow each other.
fn follow(passage: &[char], page: &[char]) -> Option<usize> {
    let mut at = 0;
    for wanted in passage {
        let step = page[at.min(page.len())..].iter().take(MAX_GAP + 1).position(|c| c == wanted)?;
        at += step + 1;
    }
    Some(at)
}

/// Finds the passage on the page and returns it as written in the PDF text layer.
/// Both ends must be found uniquely, the length must agree and the interior must match;
/// otherwise there is no alignment and the parser's own text stays in use.
fn align(passage: &str, page: &PageText) -> Option<String> {
    let folded: Vec<char> = fold(passage).chars().collect();
    let n = folded.len();
    if n < ALIGN_MIN || page.folded.len() < ANCHOR {
        return None;
    }
    let window = |from: usize, len: usize| folded[from..from + len].iter().collect::<String>();
    // Parser output can miss letters, so the very first or last characters are not always
    // usable as anchors; look a bounded distance into the passage.
    let reach = (n / 3).clamp(24, 80).min(n - ANCHOR);
    let head = (0..=reach).find_map(|a| page.unique(&window(a, ANCHOR)).map(|at| (a, at)))?;
    let tail = (0..=reach).find_map(|back| {
        let end = n - back;
        page.unique(&window(end - ANCHOR, ANCHOR)).map(|at| (end, at + ANCHOR))
    })?;
    if tail.1 <= head.1 {
        return None;
    }
    // Cover the ends outside the anchors letter by letter; fall back to their length.
    let before: Vec<char> = folded[..head.0].iter().rev().copied().collect();
    let page_before: Vec<char> = page.folded[..head.1].iter().rev().take(before.len() * (MAX_GAP + 1) + MAX_GAP).copied().collect();
    let start = head.1 - follow(&before, &page_before).unwrap_or(head.0.min(head.1));
    let after = &folded[tail.0..];
    let page_after: Vec<char> = page.folded[tail.1..].iter().take(after.len() * (MAX_GAP + 1) + MAX_GAP).copied().collect();
    let end = (tail.1 + follow(after, &page_after).unwrap_or(after.len())).min(page.folded.len());
    let span = end.saturating_sub(start);
    // Lost letters make the page span longer than the parser text; inline formulas written
    // out as LaTeX make it shorter.
    if span * 100 < n * 60 || span * 100 > n * 140 {
        return None;
    }
    // Two unique anchors only say where to look. The whole passage has to read like the
    // text between them: a passage that merely shares phrases with another one on this page
    // must not be given that passage's wording.
    let region = &page.folded[start..end];
    let allowed = (n * MAX_DIFFERENCE_PERCENT / 100).max(4);
    banded_distance(&folded, region, allowed)?;
    // Numbers are the part of a quote that must never come from a look-alike passage.
    // Parsers lose letters, not digits, so the digit sequences have to be identical.
    let digits = |chars: &[char]| chars.iter().filter(|c| c.is_ascii_digit()).collect::<String>();
    if digits(&folded) != digits(region) {
        return None;
    }
    let original = &page.original;
    let mut from = page.map[start];
    for _ in 0..6 {
        match original[..from].chars().next_back() {
            Some(c) if c.is_alphanumeric() => from -= c.len_utf8(),
            _ => break,
        }
    }
    if let Some(c) = original[..from].chars().next_back() {
        if "([“\"‘".contains(c) {
            from -= c.len_utf8();
        }
    }
    let last = page.map[end - 1];
    let mut to = last + original[last..].chars().next().map(char::len_utf8).unwrap_or(0);
    for _ in 0..6 {
        match original[to..].chars().next() {
            Some(c) if c.is_alphanumeric() => to += c.len_utf8(),
            _ => break,
        }
    }
    for _ in 0..3 {
        match original[to..].chars().next() {
            Some(c) if !c.is_alphanumeric() && !c.is_whitespace() => to += c.len_utf8(),
            _ => break,
        }
    }
    let quote = tidy_lines(&original[from..to]);
    (!quote.is_empty()).then_some(quote)
}
/// LaTeX spans (`$...$`, `$$...$$`) written by the parser, in order, without duplicates.
/// They accompany a quote whose formulas the PDF text layer cannot express.
pub(crate) fn latex_spans(parser_text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = parser_text;
    while let Some(start) = rest.find('$') {
        let double = rest[start..].starts_with("$$");
        let open = if double { 2 } else { 1 };
        let body = &rest[start + open..];
        let Some(end) = body.find(if double { "$$" } else { "$" }) else { break };
        let inner = body[..end].split_whitespace().collect::<Vec<_>>().join(" ");
        if !inner.is_empty() && inner.len() <= 2000 {
            let span = format!("${inner}$");
            if !out.contains(&span) && out.len() < 16 {
                out.push(span);
            }
        }
        rest = &body[end + open..];
    }
    out
}
/// Joins the lines of a text-layer excerpt: a hyphen at a line end followed by a lower-case
/// letter is a syllable break; other line ends become spaces.
pub(crate) fn tidy_lines(value: &str) -> String {
    let chars: Vec<char> = value.chars().filter(|c| *c != '\u{ad}').collect();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '-' && chars.get(i + 1) == Some(&'\n') && chars.get(i + 2).is_some_and(|next| next.is_lowercase()) && i > 0 && chars[i - 1].is_alphabetic() {
            i += 2;
            continue;
        }
        out.push(if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c });
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// The page on which most probes of a passage are found, when that is clear.
fn locate(passage: &str, pages: &std::collections::BTreeMap<i64, PageText>) -> Option<i64> {
    let folded: Vec<char> = fold(passage).chars().collect();
    let n = folded.len();
    const PROBE: usize = 14;
    if n < ALIGN_MIN {
        return None;
    }
    let mut votes: HashMap<i64, usize> = HashMap::new();
    for k in 0..8 {
        let at = (n - PROBE) * k / 7;
        let probe: String = folded[at..at + PROBE].iter().collect();
        let found: Vec<i64> = pages.iter().filter(|(_, page)| page.folded_text.contains(&probe)).map(|(number, _)| *number).collect();
        // Text repeated on many pages (running titles) says nothing about location.
        if !found.is_empty() && found.len() <= 2 {
            found.iter().for_each(|number| *votes.entry(*number).or_default() += 1);
        }
    }
    let mut ranked: Vec<(i64, usize)> = votes.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    match ranked.as_slice() {
        [(page, count)] if *count >= 2 => Some(*page),
        [(page, count), (_, second), ..] if *count >= 2 && *count >= second * 2 => Some(*page),
        _ => None,
    }
}

/// Document identity uses original narrative passages. Formulas, tables and shared
/// publication boilerplate remain indexed, but cannot establish the PDF's identity.
pub(crate) fn is_identity_body(body: &str, kind: &str, heading: &str) -> bool {
    if !matches!(kind, "text" | "markdown-block") { return false; }
    let section = heading.trim_start_matches(|c: char| c.is_ascii_digit() || c.is_whitespace() || ".-:#".contains(c)).to_lowercase();
    let excluded = ["abstract", "摘要", "acknowledg", "致谢", "credit", "author contribution", "declaration", "conflict of interest", "competing interest", "data availability", "funding"];
    if section.contains("reference") || section.contains("bibliography") || section.contains("参考文献") || excluded.iter().any(|prefix| section.starts_with(prefix)) { return false; }
    let original = body.trim();
    let lower = original.to_lowercase();
    if original.contains('$') || original.contains('\\') || lower.contains("<table") || original.contains("![") || original.contains("|---") || lower.starts_with("fig.") || lower.starts_with("figure ") || lower.starts_with("table ") { return false; }
    fold(&crate::mineru::clean_inline(original)).chars().count() >= 120
}

impl Core {
    /// Read-only identity comparison used before attributing an unmapped parse to a PDF.
    pub(crate) fn parse_body_matches_current_pdf(&self, paper_id: &str, key: &str, body: &[String]) -> CoreResult<bool> {
        let state = self.text_index_state(paper_id, key);
        if state["indexed"] != true || state["current"] != true { return Ok(false); }
        let pages = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let mut stmt = db.prepare("SELECT page,text FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version='pdfjs-text' ORDER BY block_index").map_err(|e| err("解析正文归属比对",e))?;
            let mut grouped = std::collections::BTreeMap::<i64,String>::new();
            for row in stmt.query_map(params![paper_id,key], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).map_err(|e|err("解析正文归属比对",e))? {
                let (page, text) = row.map_err(|e|err("解析正文归属比对",e))?;
                grouped.entry(page).or_default().push_str(&format!("\n{text}"));
            }
            grouped.into_values().map(PageText::new).collect::<Vec<_>>()
        };
        let body:Vec<_> = body.iter().filter(|text|is_identity_body(text, "text", "")).collect();
        let count = body.len().min(40);
        let samples:Vec<_> = (0..count).map(|index|body[if count <= 1 {0} else {index*(body.len()-1)/(count-1)}]).collect();
        let matches:Vec<_> = samples.iter().filter_map(|text| {
            let found:Vec<_> = pages.iter().enumerate().filter(|(_,page)|align(text,page).is_some()).map(|(index,_)|index).collect();
            (found.len()==1).then(||found[0])
        }).collect();
        let distinct_pages=matches.iter().collect::<std::collections::HashSet<_>>().len();
        Ok(count >= 5 && matches.len() >= 5 && matches.len() * 100 >= count * VERIFIED_PERCENT && distinct_pages >= pages.len().min(3))
    }
    /// Stores the text layer of a PDF, page by page, as extracted by the reader.
    pub(crate) fn text_index_pages(&self, args: &Value) -> CoreResult<Value> {
        let paper = self.paper(text(args, "paperId"))?;
        let paper_id = text(&paper, "id").to_string();
        let attachment_key = text(args, "attachmentKey").to_string();
        if attachment_key.is_empty() {
            return Err("PDF文本索引需要附件key".into());
        }
        let sha256 = text(args, "sha256");
        if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("PDF文本索引需要文件SHA-256".into());
        }
        // Only text of the file that was actually read through reader.load is accepted.
        let state = self.attachment_state(&paper_id, &attachment_key)?;
        if text(&state, "sha256") != sha256 {
            return Err("PDF文本索引：文件指纹与最近一次读取的附件不一致，请重新打开该附件后再建立索引。".into());
        }
        let pages = args["pages"].as_array().ok_or("PDF文本索引需要pages数组")?;
        if pages.is_empty() || pages.len() > MAX_PAGES {
            return Err(format!("PDF文本索引支持1至{MAX_PAGES}页"));
        }
        let page_count = args["pageCount"].as_i64().unwrap_or(pages.len() as i64);
        let mut rows: Vec<(i64, String)> = Vec::new();
        let mut empty_pages = 0;
        let mut characters = 0usize;
        let mut seen = std::collections::HashSet::new();
        for page in pages {
            let number = page["page"].as_i64().filter(|p| *p >= 1 && *p <= page_count.max(pages.len() as i64)).ok_or("PDF文本索引：页码必须从1开始且不超过总页数")?;
            if !seen.insert(number) {
                return Err("PDF文本索引：页码重复".into());
            }
            let body: String = text(page, "text").chars().take(MAX_PAGE_CHARS).collect();
            let body = body.replace('\0', "");
            if body.trim().is_empty() {
                empty_pages += 1;
                continue;
            }
            characters += body.chars().count();
            // Split on line breaks near the size limit so a page yields a few searchable passages.
            let mut current = String::new();
            for line in body.split_inclusive('\n') {
                if current.chars().count() + line.chars().count() > PAGE_CHUNK_CHARS && !current.trim().is_empty() {
                    rows.push((number, std::mem::take(&mut current)));
                }
                if line.chars().count() > PAGE_CHUNK_CHARS {
                    let chars: Vec<char> = line.chars().collect();
                    for piece in chars.chunks(PAGE_CHUNK_CHARS) {
                        rows.push((number, piece.iter().collect()));
                    }
                } else {
                    current.push_str(line);
                }
            }
            if !current.trim().is_empty() {
                rows.push((number, current));
            }
        }
        if rows.is_empty() {
            self.db.lock().map_err(|_| "SQLite锁失效".to_string())?.execute("INSERT INTO attachment_index(paper_id,attachment_key,parser,fingerprint,cache_dir,data,indexed_at) VALUES(?1,?2,'pdf-text',?3,'',?4,?5) ON CONFLICT(paper_id,attachment_key,parser) DO UPDATE SET fingerprint=excluded.fingerprint,data=excluded.data,indexed_at=excluded.indexed_at",params![paper_id,attachment_key,sha256,json!({"revision":TEXT_INDEX_REVISION,"pages":pages.len(),"pageCount":page_count,"emptyPages":empty_pages,"chunks":0,"textLayer":"absent"}).to_string(),now()]).map_err(|e|err("PDF文本索引状态",e))?;
            self.merge_attachment_state(&paper_id, &attachment_key, &json!({"pageCount":page_count,"pageCountSource":"pdfjs","pageCountAt":now()}))?;
            return Ok(json!({"paperId":paper_id,"attachmentKey":attachment_key,"status":"no-text-layer","chunks":0,"emptyPages":empty_pages,"message":"此 PDF 没有可提取的文本层（可能是扫描件）。未建立文本索引；需要 MinerU 等解析结果才能检索正文。"}));
        }
        let fingerprint = hash(format!("{TEXT_INDEX_REVISION}\n{sha256}").as_bytes());
        let text_fingerprint = hash(json!(rows.iter().map(|(page, body)| (*page, body.trim())).collect::<Vec<_>>()).to_string().as_bytes());
        let record = json!({"revision":TEXT_INDEX_REVISION,"sha256":sha256,"pages":pages.len(),"pageCount":page_count,"emptyPages":empty_pages,"chunks":rows.len(),"characters":characters,"textLayer":"present","textFingerprint":text_fingerprint});
        {
            let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("PDF文本索引", e))?;
            tx.execute("DELETE FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version='pdfjs-text'", params![paper_id, attachment_key]).map_err(|e| err("PDF文本索引", e))?;
            for (index, (page, body)) in rows.iter().enumerate() {
                tx.execute("INSERT INTO chunks(id,paper_id,text,page,source,section,parser_version,fingerprint,attachment_key,kind,section_id,block_index,raw) VALUES(?1,?2,?3,?4,'pdf-text-layer','','pdfjs-text',?5,?6,'pdf-page-text','',?7,NULL)",params![format!("{paper_id}:{attachment_key}:pdftext:{index}"),paper_id,body.trim(),page,fingerprint,attachment_key,index as i64]).map_err(|e|err("PDF文本索引写入",e))?;
            }
            tx.execute("INSERT INTO attachment_index(paper_id,attachment_key,parser,fingerprint,cache_dir,data,indexed_at) VALUES(?1,?2,'pdf-text',?3,'',?4,?5) ON CONFLICT(paper_id,attachment_key,parser) DO UPDATE SET fingerprint=excluded.fingerprint,data=excluded.data,indexed_at=excluded.indexed_at",params![paper_id,attachment_key,sha256,record.to_string(),now()]).map_err(|e|err("PDF文本索引状态",e))?;
            tx.commit().map_err(|e| err("PDF文本索引", e))?;
        }
        self.merge_attachment_state(&paper_id, &attachment_key, &json!({"pageCount":page_count,"pageCountSource":"pdfjs","pageCountAt":now()}))?;
        let verification = self.verify_parser_pages(&paper_id, &attachment_key)?;
        Ok(json!({"paperId":paper_id,"attachmentKey":attachment_key,"status":"indexed","chunks":rows.len(),"pages":pages.len(),"emptyPages":empty_pages,"characters":characters,"sha256":sha256,"pageVerification":verification}))
    }
    pub(crate) fn text_index_state(&self, paper_id: &str, attachment_key: &str) -> Value {
        let current_sha = self.attachment_state(paper_id, attachment_key).map(|s| text(&s, "sha256").to_string()).unwrap_or_default();
        let Ok(db) = self.db.lock() else { return Value::Null };
        let row: Option<(String, String, String)> = db.query_row("SELECT fingerprint,data,indexed_at FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='pdf-text'", params![paper_id, attachment_key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        match row {
            Some((sha, data, at)) => {
                let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                json!({"indexed":data["chunks"].as_i64().unwrap_or(0)>0,"chunks":data["chunks"],"pages":data["pages"],"emptyPages":data["emptyPages"],"textLayer":data["textLayer"],"indexedAt":at,"sha256":sha,"current":!current_sha.is_empty() && sha==current_sha})
            }
            None => json!({"indexed":false,"current":false}),
        }
    }

    /// Compares the MinerU passages of an attachment with the PDF text layer of the same
    /// file. Passages found on their stated page are individually confirmed and their text
    /// is replaced by the wording of the PDF (the parser's wording is kept in `raw`). A
    /// document-level verdict is stored with the MinerU index.
    pub(crate) fn verify_parser_pages(&self, paper_id: &str, attachment_key: &str) -> CoreResult<Value> {
        let text_state = self.text_index_state(paper_id, attachment_key);
        let comparable = text_state["indexed"] == true && text_state["current"] == true;
        struct Row {
            id: String,
            page: Option<i64>,
            text: String,
            raw: Option<String>,
            /// "" = parser text, page unconfirmed; "pdf-text-layer" = found on its page and
            /// stored with the wording of the PDF.
            source: String,
            kind: String,
            section: String,
        }
        let (mut record, rows, pages) = {
            let db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
            let stored: Option<String> = db.query_row("SELECT data FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![paper_id, attachment_key], |r| r.get(0)).ok();
            let Some(stored) = stored else {
                return Ok(json!({"status":"no-parser-index"}));
            };
            let record: Value = serde_json::from_str(&stored).map_err(|e| err("索引状态", e))?;
            let mut rows = Vec::new();
            let mut stmt = db.prepare("SELECT id,page,text,raw,quote_source,kind,COALESCE(section,'') FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version LIKE 'mineru%' AND kind IN ('text','markdown-block','figure','footnote','reference') ORDER BY block_index").map_err(|e| err("页码核验", e))?;
            let mapped = stmt.query_map(params![paper_id, attachment_key], |r| Ok(Row { id: r.get(0)?, page: r.get(1)?, text: r.get(2)?, raw: r.get(3)?, source: r.get(4)?, kind:r.get(5)?, section:r.get(6)? })).map_err(|e| err("页码核验", e))?;
            for row in mapped {
                rows.push(row.map_err(|e| err("页码核验", e))?);
            }
            let mut pages: std::collections::BTreeMap<i64, String> = std::collections::BTreeMap::new();
            if comparable {
                let mut stmt = db.prepare("SELECT page,text FROM chunks WHERE paper_id=?1 AND attachment_key=?2 AND parser_version='pdfjs-text' ORDER BY block_index").map_err(|e| err("页码核验", e))?;
                let mapped = stmt.query_map(params![paper_id, attachment_key], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(|e| err("页码核验", e))?;
                for (page, body) in mapped.flatten() {
                    let entry = pages.entry(page).or_default();
                    if !entry.is_empty() {
                        entry.push('\n');
                    }
                    entry.push_str(&body);
                }
            }
            (record, rows, pages.into_iter().map(|(number, body)| (number, PageText::new(body))).collect::<std::collections::BTreeMap<_, _>>())
        };
        // What the parser wrote, whatever is stored in `text` at the moment.
        let parser_text = |row: &Row| -> String {
            match (&row.raw, row.source == "pdf-text-layer") {
                (Some(raw), true) => crate::mineru::clean_inline(raw),
                _ => row.text.clone(),
            }
        };
        let mut updates: Vec<(String, String, Option<String>, &'static str)> = Vec::new();
        let mut aligned = 0usize;
        let mut eligible = 0usize;
        let mut corrected = 0usize;
        let mut formulas_kept = 0usize;
        let mut outcome: Vec<Option<bool>> = Vec::new(); // Some(true)=on stated page, Some(false)=elsewhere
        let mut unaligned_long: Vec<(usize, i64, String)> = Vec::new();
        for row in &rows {
            let original = parser_text(row);
            let long = fold(&original).chars().count() >= ALIGN_MIN;
            let found = match (comparable, row.page) {
                (true, Some(number)) if long => pages.get(&number).and_then(|page| align(&original, page)),
                _ => None,
            };
            if long && row.page.is_some() {
                eligible += 1;
            }
            match found {
                Some(quote) => {
                    aligned += 1;
                    outcome.push(Some(true));
                    // The PDF wording is authoritative for the prose. The text layer renders
                    // formulas poorly, so the parser's LaTeX stays available through `raw`.
                    if original.contains('$') {
                        formulas_kept += 1;
                    }
                    if fold(&quote) != fold(&original) {
                        corrected += 1;
                    }
                    let (body, source) = (quote, "pdf-text-layer");
                    if row.source != source || row.text != body {
                        // The parser's wording is needed to re-check against a new file.
                        let raw = row.raw.clone().or_else(|| (body != original).then(|| original.clone()));
                        updates.push((row.id.clone(), body, raw, source));
                    }
                }
                None => {
                    if !row.source.is_empty() {
                        updates.push((row.id.clone(), original.clone(), row.raw.clone(), ""));
                    }
                    if long {
                        if let Some(number) = row.page {
                            unaligned_long.push((outcome.len(), number, original));
                        }
                    }
                    outcome.push(None);
                }
            }
        }
        let verdict = if text_state["indexed"] != true {
            json!({"status":"no-pdf-text","note":"尚未提取该附件的 PDF 文本层，解析页码未核验"})
        } else if !comparable {
            json!({"status":"pdf-text-stale","note":"PDF 文本索引属于附件的旧版本，需要重新提取后才能核验页码"})
        } else {
            // Passages that could not be aligned are located by voting, on a bounded sample.
            let step = (unaligned_long.len() / 120).max(1);
            for (slot, stated, body) in unaligned_long.iter().step_by(step) {
                if let Some(found) = locate(body, &pages) {
                    outcome[*slot] = Some(found == *stated);
                }
            }
            let same = outcome.iter().filter(|o| **o == Some(true)).count();
            let other = outcome.iter().filter(|o| **o == Some(false)).count();
            let located = same + other;
            let status = if located < 5 {
                "insufficient-sample"
            } else if same * 100 >= located * VERIFIED_PERCENT {
                "pdf-text-verified"
            } else if other * 100 >= located * MISMATCH_PERCENT {
                "pdf-text-mismatch"
            } else {
                "inconclusive"
            };
            json!({"status":status,"passages":rows.len(),"comparablePassages":eligible,"alignedToPdfText":aligned,"wordingCorrectedFromPdf":corrected,"alignedPassagesWithParserFormulas":formulas_kept,"parserTextQuality":if aligned >= 10 && corrected * 100 >= aligned * 30 {"lossy"} else {"consistent"},"locatedOnStatedPage":same,"locatedOnOtherPage":other,"notLocated":eligible.saturating_sub(located),"pdfSha256":text_state["sha256"],"verifiedAt":now(),"rule":format!("可定位段落中≥{VERIFIED_PERCENT}%位于解析页码对应的 PDF 页为已核验；≥{MISMATCH_PERCENT}%位于其他页为不一致"),"note":match status{"pdf-text-verified"=>"正文段落在 PDF 文本层的对应页找到；解析页码可作为物理页定位","pdf-text-mismatch"=>"多数正文段落位于 PDF 的其他页；解析页码不用于定位","inconclusive"=>"只有部分段落能在对应页找到，页码保持未核验","_"|_=>"可与 PDF 文本比对的正文段落过少，页码保持未核验"}})
        };
        record["pageVerification"] = verdict.clone();
        // Content comparison is independent of parser page numbers. Spread samples across
        // the body and require substantial, unique matches in the current PDF.
        let body: Vec<_> = rows.iter().filter_map(|row| {
            let original=parser_text(row);
            is_identity_body(&original,&row.kind,&row.section).then_some(original)
        }).collect();
        let count = body.len().min(40);
        let samples: Vec<_> = (0..count).map(|index| &body[if count <= 1 {0} else {index * (body.len()-1)/(count-1)}]).collect();
        let matches:Vec<_> = if comparable { samples.iter().filter_map(|body| {
            let found:Vec<_>=pages.iter().filter(|(_,page)|align(body,page).is_some()).map(|(number,_)|*number).collect();
            (found.len()==1).then(||found[0])
        }).collect() } else { Vec::new() };
        let matched=matches.len();
        let matched_pages=matches.iter().copied().collect::<std::collections::BTreeSet<_>>();
        let content_ok = comparable && samples.len() >= 5 && matched >= 5 && matched * 100 >= samples.len() * VERIFIED_PERCENT && matched_pages.len() >= pages.len().min(3);
        record["contentComparison"] = json!({"revision":CONTENT_COMPARISON_REVISION,"status":if content_ok{"pdf-text-verified"}else{"insufficient-evidence"},"eligibleNarrativePassages":body.len(),"excludedPassages":rows.len().saturating_sub(body.len()),"sampledPassages":samples.len(),"matchedPassages":matched,"matchedPhysicalPages":matched_pages,"pdfSha256":text_state["sha256"],"verifiedAt":now(),"rule":"原始叙述正文分布采样，至少5段、唯一匹配≥85%、覆盖至少3个物理页（不足3页时覆盖全部）；公式、图表和非正文材料不作身份样本","note":if content_ok{"正文归属已核验；公式、解析文字质量及解析页码另行核验"}else{"正文比对证据不足，未确认缓存属于当前 PDF；不等同于确认不一致"}});
        if content_ok { record["contentVerification"]=json!("pdf-text-verified"); record["sourceContentSha256"]=text_state["sha256"].clone(); }
        else if record["contentVerification"]=="pdf-text-verified" { record["contentVerification"]=json!("unverified"); record["sourceContentSha256"]=Value::Null; }
        let mut db = self.db.lock().map_err(|_| "SQLite锁失效".to_string())?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| err("页码核验保存", e))?;
        for (id, body, raw, source) in &updates {
            tx.execute("UPDATE chunks SET text=?1,raw=?2,quote_source=?3 WHERE id=?4", params![body, raw, source, id]).map_err(|e| err("原文对齐保存", e))?;
        }
        tx.execute("UPDATE attachment_index SET data=?1 WHERE paper_id=?2 AND attachment_key=?3 AND parser='mineru'", params![record.to_string(), paper_id, attachment_key]).map_err(|e| err("页码核验保存", e))?;
        tx.commit().map_err(|e| err("页码核验保存", e))?;
        Ok(verdict)
    }

    /// Facts that decide whether a passage's page may be used as a physical PDF page.
    pub(crate) fn page_trust(&self, paper_id: &str, attachment_key: &str) -> Value {
        if attachment_key.is_empty() {
            return json!({"status":"legacy-index-attachment-unconfirmed"});
        }
        let state = self.attachment_state(paper_id, attachment_key).unwrap_or(json!({}));
        let current_sha = text(&state, "sha256").to_string();
        let Ok(db) = self.db.lock() else { return json!({"status":"parser-page-unverified"}) };
        let stored: Option<(String, String)> = db.query_row("SELECT data,indexed_at FROM attachment_index WHERE paper_id=?1 AND attachment_key=?2 AND parser='mineru'", params![paper_id, attachment_key], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        let Some((data, indexed_at)) = stored else { return json!({"status":"parser-page-unverified"}) };
        let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
        let verification = &data["pageVerification"];
        // A comparison with the text of the file as it is now outranks the indirect signals
        // (page counts, modification times), in both directions.
        let compared_with_current = !current_sha.is_empty() && verification["pdfSha256"] == current_sha.as_str();
        let status = if compared_with_current && verification["status"] == "pdf-text-verified" {
            "parser-pages-consistent"
        } else if compared_with_current && verification["status"] == "pdf-text-mismatch" {
            "pdf-text-mismatch"
        } else if data["pageMapping"] == "page-count-mismatch" {
            "page-count-mismatch"
        } else if data["freshness"] == "attachment-modified-after-parse" {
            "cache-older-than-attachment"
        } else {
            "parser-page-unverified"
        };
        let hash_verified=!current_sha.is_empty() && data["sourceContentSha256"]==current_sha.as_str() && data["contentVerification"]=="sha256-verified";
        let body_verified=!current_sha.is_empty() && data["contentComparison"]["revision"]==CONTENT_COMPARISON_REVISION && data["contentComparison"]["pdfSha256"]==current_sha.as_str() && data["contentComparison"]["status"]=="pdf-text-verified";
        let content_verified=(hash_verified || body_verified) && !matches!(text(&state,"sourceStatus"),"deleted"|"unavailable"|"unverified");
        json!({"status":status,"comparedWithCurrentFile":compared_with_current,"contentVerified":content_verified,"sourceContentSha256":data["sourceContentSha256"],"libraryIdentity":data["libraryIdentity"],"indexedAt":indexed_at,"parsedAt":data["parsedAt"],"matchedBy":data["matchedBy"],"verification":verification})
    }

    pub(crate) fn evidence_search(&self, args: &Value) -> CoreResult<Value> {
        let query = text(args, "query");
        if query.trim().is_empty() {
            return Ok(json!({"items":[],"source":"fts5"}));
        }
        let terms: Vec<String> = match args["terms"].as_array() {
            Some(list) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            None => query.split_whitespace().map(str::to_string).collect(),
        };
        let fts = terms
            .iter()
            .filter(|s| !s.trim().is_empty())
            .take(48)
            .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR ");
        if fts.is_empty() {
            return Ok(json!({"items":[],"source":"fts5","query":query}));
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as i64;
        let mut sql = "SELECT chunks.id,chunks.paper_id,chunks.text,chunks.page,chunks.source,chunks.section,chunks.parser_version,chunks.attachment_key,chunks.kind,chunks.section_id,chunks.block_index,chunks.raw,chunks.fingerprint,chunks.quote_source FROM chunks_fts JOIN chunks ON chunks_fts.rowid=chunks.rowid WHERE chunks_fts MATCH ?1".to_string();
        let mut bindings = vec![rusqlite::types::Value::Text(fts), rusqlite::types::Value::Integer(limit)];
        if let Some(filter) = args.get("paperIds").filter(|v| !v.is_null()) {
            let filter = filter.as_array().ok_or("paperIds需要论文ID数组")?;
            if filter.is_empty() {
                return Ok(json!({"items":[],"source":"fts5","query":query}));
            }
            if filter.len() > 100 {
                return Err("一次最多检索100篇论文，请分批比较".into());
            }
            let mut placeholders = Vec::new();
            for value in filter {
                let paper_id = value.as_str().filter(|v| !v.is_empty()).ok_or("论文ID不能为空")?;
                placeholders.push(format!("?{}", bindings.len() + 1));
                bindings.push(rusqlite::types::Value::Text(paper_id.to_string()));
            }
            sql.push_str(&format!(" AND chunks.paper_id IN ({})", placeholders.join(",")));
        }
        // Attachment scope: passages of other attachments of the same paper are excluded.
        if let Some(scope) = args.get("attachments").filter(|v| !v.is_null()) {
            let scope = scope.as_array().ok_or("attachments需要{paperId,attachmentKey}数组")?;
            if scope.is_empty() {
                return Ok(json!({"items":[],"source":"fts5","query":query}));
            }
            if scope.len() > 100 {
                return Err("一次最多检索100个附件".into());
            }
            let mut clauses = Vec::new();
            for entry in scope {
                let paper_id = text(entry, "paperId");
                let key = text(entry, "attachmentKey");
                if paper_id.is_empty() || key.is_empty() {
                    return Err("附件范围需要paperId与attachmentKey".into());
                }
                clauses.push(format!("(chunks.paper_id=?{} AND chunks.attachment_key=?{})", bindings.len() + 1, bindings.len() + 2));
                bindings.push(rusqlite::types::Value::Text(paper_id.to_string()));
                bindings.push(rusqlite::types::Value::Text(key.to_string()));
            }
            sql.push_str(&format!(" AND ({})", clauses.join(" OR ")));
        }
        match text(args, "parser") {
            "mineru" => sql.push_str(" AND chunks.parser_version LIKE 'mineru%'"),
            "pdf-text" => sql.push_str(" AND chunks.parser_version='pdfjs-text'"),
            _ => {}
        }
        if args["includeReferences"] != true {
            sql.push_str(" AND chunks.kind!='reference'");
        }
        sql.push_str(" ORDER BY bm25(chunks_fts),chunks.id LIMIT ?2");
        let rows: Vec<Value> = {
            let db = self.db.lock().map_err(|_| "SQLite 锁失效".to_string())?;
            let mut stmt = db.prepare(&sql).map_err(|e| err("证据检索", e))?;
            let mapped = stmt.query_map(rusqlite::params_from_iter(bindings), |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"paperId":r.get::<_,String>(1)?,"text":r.get::<_,String>(2)?,"page":r.get::<_,Option<i64>>(3)?,"source":r.get::<_,String>(4)?,"section":r.get::<_,String>(5)?,"parserVersion":r.get::<_,String>(6)?,"attachmentKey":r.get::<_,String>(7)?,"kind":r.get::<_,String>(8)?,"sectionId":r.get::<_,String>(9)?,"blockIndex":r.get::<_,Option<i64>>(10)?,"raw":r.get::<_,Option<String>>(11)?,"fingerprint":r.get::<_,String>(12)?,"quoteSource":r.get::<_,String>(13)?}))
            }).map_err(|e| err("证据检索", e))?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row.map_err(|e| err("证据检索", e))?);
            }
            rows
        };
        let mut checked=HashMap::new();
        if args["sourceChecked"]!=true {
            for row in &rows {
                let owner=(text(row,"paperId").to_string(),text(row,"attachmentKey").to_string());
                if owner.1.is_empty() || checked.contains_key(&owner) {continue;}
                let result=self.source_check(&json!({"paperId":owner.0,"attachmentKey":owner.1,"forceHash":true}));
                checked.insert(owner,result.as_ref().is_ok_and(|value|value["usable"]==true));
            }
        }
        let mut trust: HashMap<(String, String), Value> = HashMap::new();
        let items = rows.into_iter().filter(|row|checked.get(&(text(row,"paperId").to_string(),text(row,"attachmentKey").to_string())).copied().unwrap_or(true)).map(|row| self.passage(row, &mut trust)).filter(|passage|!matches!(text(&passage["snapshot"],"contentStatus"),"deleted"|"replaced"|"unavailable")).collect::<Vec<_>>();
        Ok(json!({"items":items,"source":"fts5","query":query}))
    }
    /// Converts a stored chunk row into an evidence passage with an explicit page status.
    pub(crate) fn passage(&self, row: Value, trust: &mut HashMap<(String, String), Value>) -> Value {
        let paper_id = text(&row, "paperId").to_string();
        let key = text(&row, "attachmentKey").to_string();
        let parser = text(&row, "parserVersion").to_string();
        let parser_page = row["page"].as_i64();
        // The quote is the readable text (as it appears in the PDF); the parser's own markup,
        // when it differs, is kept alongside as `parserText`.
        let quote = text(&row, "text").to_string();
        let mut quote_source = "parser";
        let content_sha;
        let content_verified;
        let (page, page_status, verification, cache) = if parser == "pdfjs-text" {
            let layer=self.text_index_state(&paper_id,&key);
            content_sha=text(&layer,"sha256").to_string();
            content_verified=layer["current"]==true;
            quote_source = if content_verified{"pdf-text-layer"}else{"pdf-text-layer-previous-file"};
            (if content_verified{parser_page}else{None}, if content_verified{"pdf-text-layer"}else{"source-content-changed"}, "pdf-text-layer-extraction", Value::Null)
        } else {
            let facts = trust.entry((paper_id.clone(), key.clone())).or_insert_with(|| self.page_trust(&paper_id, &key)).clone();
            let status = text(&facts, "status").to_string();
            // This passage's own text was found on its page of the file as it is now.
            let own = text(&row, "quoteSource") == "pdf-text-layer";
            content_verified=facts["contentVerified"]==true || (own && facts["comparedWithCurrentFile"]==true);
            content_sha=if own{text(&facts["verification"],"pdfSha256")}else{text(&facts,"sourceContentSha256")}.to_string();
            if own {
                quote_source = if facts["comparedWithCurrentFile"] == true { "pdf-text-layer" } else { "pdf-text-layer-previous-file" };
            }
            let page_status: &'static str = match (parser_page, status.as_str()) {
                (None, _) => "unknown",
                (_, _) if own && facts["comparedWithCurrentFile"] == true => "pdf-text-verified",
                (_, "parser-pages-consistent") => "parser-pages-consistent",
                (_, "page-count-mismatch") => "page-count-mismatch",
                (_, "cache-older-than-attachment") => "cache-older-than-attachment",
                (_, "pdf-text-mismatch") => "pdf-text-mismatch",
                (_, "legacy-index-attachment-unconfirmed") => "legacy-index-attachment-unconfirmed",
                _ => "parser-page-unverified",
            };
            // A parser page known to be wrong for the current PDF is withheld entirely.
            let page = if matches!(page_status, "page-count-mismatch" | "cache-older-than-attachment" | "pdf-text-mismatch") { None } else { parser_page };
            (page, page_status, "parser-output-unverified", json!({"fingerprint":row["fingerprint"],"indexedAt":facts["indexedAt"],"parsedAt":facts["parsedAt"],"matchedBy":facts["matchedBy"]}))
        };
        let snapshot=self.evidence_source_snapshot(&paper_id,&key,&content_sha,if parser=="pdfjs-text"{"pdf-text-layer"}else{"mineru"},&parser,text(&row,"fingerprint"),content_verified);
        json!({"id":row["id"],"paperId":paper_id,"attachmentKey":if key.is_empty(){Value::Null}else{json!(key)},"quote":quote,"page":page,"parserPage":parser_page,"pageStatus":page_status,"pageLinkable":attachments::page_linkable(page_status) && page.is_some(),"source":row["source"],"snapshot":snapshot,"sourceSnapshot":snapshot,"libraryIdentity":snapshot["libraryIdentity"],"contentSha256":content_sha,"attachmentSha256":content_sha,"section":row["section"],"sectionId":row["sectionId"],"kind":row["kind"],"blockIndex":row["blockIndex"],"parserVersion":parser,"quoteSource":quote_source,"parserText":row["raw"],"formulas":latex_spans(row["raw"].as_str().unwrap_or("")),"verification":verification,"cache":cache})
    }
}
