pub(crate) fn readable_source_method(value: &str) -> &str {
    match value {
        "parser-output-unverified" => "解析结果尚未与原页核对",
        "parser-page-unverified" => "解析标注页码尚未核对",
        "pdf-text-verified" => "摘录页码已与当前 PDF 核对",
        "pdf-text-layer" | "pdf-text" => "PDF 文本层",
        "fulltext-mineru" | "mineru" | "mineru-cache" => "论文正文的自动解析文本",
        "fulltext-pdf-text" => "论文正文的 PDF 文本",
        "metadata-abstract" => "书目与摘要材料",
        "user-selection" => "用户选中的原文",
        _ => "提取方式尚未确认",
    }
}

pub(crate) fn ai_history_for_model(value: &str) -> String {
    let mut fence=None;
    let protected=regex::Regex::new(r#"`+[^`]*`+|\$[^$]*\$|“[^”]*”|"[^"]*""#).unwrap();
    let codes=["parser-output-unverified","parser-page-unverified","pdf-text-verified","pdf-text-layer","fulltext-mineru","fulltext-pdf-text","metadata-abstract"];
    let prose=|value:&str| {
        let mut result=value.to_string();
        for code in codes {result=result.replace(code,readable_source_method(code));}
        result
    };
    value.lines().map(|line| {
        let trimmed=line.trim_start();
        let marker=if trimmed.starts_with("```") {Some('`')}else if trimmed.starts_with("~~~") {Some('~')}else if trimmed.starts_with("$$") {Some('$')}else{None};
        if let Some(marker)=marker {if fence.is_none(){fence=Some(marker);}else if fence==Some(marker){fence=None;}return line.to_string();}
        if fence.is_some() || trimmed.starts_with('>') {return line.to_string();}
        let mut result=String::new();
        let mut offset=0;
        for span in protected.find_iter(line) {
            result.push_str(&prose(&line[offset..span.start()]));
            let code=span.as_str().trim_matches(['`','“','”','"']);
            result.push_str(if codes.contains(&code) {readable_source_method(code)} else {span.as_str()});
            offset=span.end();
        }
        result.push_str(&prose(&line[offset..]));
        result
    }).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_history_projection_preserves_quotes_formulas_and_code() {
        let original="来源：parser-output-unverified\n> 原文 pdf-text-verified\n$$\n\\operatorname{pdf-text-verified}(x)\n$$\n```json\n{\"verification\":\"pdf-text-verified\"}\n```";
        let view=ai_history_for_model(original);
        assert!(view.starts_with("来源：解析"));
        assert!(view.contains("> 原文 pdf-text-verified"));
        assert!(view.contains("\\operatorname{pdf-text-verified}(x)"));
        assert!(view.contains("{\"verification\":\"pdf-text-verified\"}"));
        assert!(original.starts_with("来源：parser-output-unverified"));
        let mixed="原式 $x=y$；页码状态 `pdf-text-verified`；来源 parser-output-unverified";
        let readable=ai_history_for_model(mixed);
        assert!(readable.contains("$x=y$"));
        assert!(readable.contains("摘录页码已与当前 PDF 核对"));
        assert!(!readable.contains("parser-output-unverified"));
        assert!(!readable.contains("pdf-text-verified"));
    }
}
