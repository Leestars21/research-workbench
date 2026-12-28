//! Ordinary reading uses the existing source resolver, index and task receipt store.
use super::*;

const CATALOG_LIMIT: usize = 30;
const READ_LIMIT: usize = 6_000;

fn fingerprint(value: &Value) -> String { crate::model_runs::fingerprint(value) }
fn source_key(source: &Value) -> String {
    format!("paper:{}:{}", text(source, "paperId"), text(source, "attachmentKey"))
}
fn source_version(source: &Value) -> Value {
    json!({"paperId":source["paperId"],"attachmentKey":source["attachmentKey"],"title":source["title"],"doi":source["doi"],"level":source["level"],
        "libraryIdentity":source["libraryIdentity"],"contentSha256":source["sourceSnapshot"]["contentSha256"],
        "contentStatus":source["sourceSnapshot"]["contentStatus"],"attachmentSha256":source["attachmentSha256"],
        "index":source["index"],"extractionFingerprint":source["sourceSnapshot"]["extractionFingerprint"]})
}
fn page(sources: &[Value], args: &Value) -> Value {
    let offset=args["offset"].as_u64().unwrap_or(0) as usize;
    let limit=args["limit"].as_u64().unwrap_or(CATALOG_LIMIT as u64).clamp(1,CATALOG_LIMIT as u64) as usize;
    let query=text(args,"query").to_lowercase();
    let matched: Vec<_>=sources.iter().filter(|source|query.is_empty()||format!("{} {}",text(source,"title"),source_key(source)).to_lowercase().contains(&query)).map(|source|
        json!({"id":source_key(source),"sourceKey":source_key(source),"sourceKind":"paper","paperId":source["paperId"],"attachmentKey":source["attachmentKey"],"title":text(source,"title").chars().take(160).collect::<String>(),"level":source["level"],"version":fingerprint(&source_version(source)),"verification":"catalog-only"})).collect();
    let count=matched.len(); let items:Vec<_>=matched.into_iter().skip(offset).take(limit).collect();let next=offset.saturating_add(items.len());
    json!({"items":items,"matchedCount":count,"offset":offset,"limit":limit,"nextOffset":if next<count{json!(next)}else{Value::Null},"complete":next>=count})
}

impl Core {
    pub(crate) fn context_paper_prepare(&self,args:&Value)->CoreResult<Value> {
        let question=text(args,"question").trim();
        if question.is_empty()||question.chars().count()>24_000 {return Err("论文问题为空或超过长度上限，尚未发送。".into());}
        if !matches!(text(&args["scope"],"kind"),"attachment"|"papers") {return Err("普通按需阅读需要明确论文或附件范围。选区与手动预览继续使用现有入口。".into());}
        let mut prepare=args.clone();prepare["question"]=json!(question);prepare["sourcesOnly"]=json!(true);prepare.as_object_mut().unwrap().remove("selection");
        let listing=self.context_build(&prepare)?;
        let sources=listing["sources"].as_array().ok_or("论文资料目录无效。")?;
        let selected:Vec<_>=sources.iter().filter(|source|source["level"]!="excluded").map(|source|
            json!({"paperId":source["paperId"],"attachmentKey":source["attachmentKey"]})).collect();
        if selected.is_empty(){return Err("所选论文资料为空或全部排除，尚未发送。".into());}
        let selection=json!({"kind":"papers","items":selected});
        let versions:Vec<_>=sources.iter().map(source_version).collect();
        let budget=args["maxCharacters"].as_u64().unwrap_or(24_000).clamp(2_000,120_000);
        let catalog=page(sources,&json!({}));
        let mut bundle=json!({"bundleKind":"paper-reading","version":1,"readingMode":"progressive","question":question,
            "scope":args["scope"],"readingSelection":selection,"preparation":prepare,"items":[],"sources":catalog["items"],
            "preparationSources":sources,"catalog":catalog,"coverage":listing["coverage"],"warnings":listing["warnings"],"omitted":[],
            "characters":0,"maxCharacters":budget,"partialCoverage":true,
            "snapshot":{"version":1,"workspaceId":crate::workspace_id(&self.root),"sourceVersions":versions},
            "notice":"初始只提供资料目录；原文通过本任务只读工具按需获取。目录与接续线索不构成原文证据。"});
        bundle["snapshot"]["bundleFingerprint"]=json!(fingerprint(&bundle));
        Ok(bundle)
    }

    pub(crate) fn context_paper_verify(&self,args:&Value)->CoreResult<Value> {
        let bundle=&args["bundle"];
        if bundle["bundleKind"]!="paper-reading"||bundle["version"]!=1||bundle["readingMode"]!="progressive"
            ||bundle["snapshot"]["workspaceId"]!=crate::workspace_id(&self.root)||bundle["question"]!=args["question"]
            ||!bundle["items"].as_array().is_some_and(Vec::is_empty) {return Err("论文目录与工作区、问题或原包结构不一致。".into());}
        let mut canonical=bundle.clone();canonical["snapshot"].as_object_mut().ok_or("论文目录缺少签名。")?.remove("bundleFingerprint");
        if bundle["snapshot"]["bundleFingerprint"]!=fingerprint(&canonical){return Err("论文目录原包已改变，尚未读取或发送。".into());}
        for source in bundle["preparationSources"].as_array().into_iter().flatten() {
            let sha=text(&source["sourceSnapshot"],"contentSha256");
            if !sha.is_empty()&&!text(source,"attachmentKey").is_empty() {
                let check=self.call("sources.check",json!({"paperId":source["paperId"],"attachmentKey":source["attachmentKey"],"expectedSha256":sha,"forceHash":true}))?;
                if check["usable"]!=true||check["snapshot"]["libraryIdentity"]!=source["libraryIdentity"] {return Err("论文原文或文献库身份已变化，旧结果保留；请重新准备受影响资料。".into());}
            }
        }
        let current=self.context_build(&bundle["preparation"])?;
        if bundle["preparation"]["scope"]!=bundle["scope"]||bundle["preparation"]["question"]!=bundle["question"]||bundle["preparation"]["sourcesOnly"]!=true {return Err("论文目录准备参数与原问题或范围不一致。".into());}
        let selected:Vec<_>=current["sources"].as_array().into_iter().flatten().filter(|source|source["level"]!="excluded").map(|source|json!({"paperId":source["paperId"],"attachmentKey":source["attachmentKey"]})).collect();
        if bundle["readingSelection"]!=json!({"kind":"papers","items":selected}) {return Err("论文读取范围与原目录实际来源不一致。".into());}
        let versions:Vec<_>=current["sources"].as_array().into_iter().flatten().map(source_version).collect();
        if bundle["snapshot"]["sourceVersions"]!=json!(versions){return Err("论文附件、来源版本或范围已变化，旧结果保留；请重新准备资料。".into());}
        Ok(json!({"valid":true,"workspaceId":bundle["snapshot"]["workspaceId"],"bundleFingerprint":bundle["snapshot"]["bundleFingerprint"]}))
    }

    pub(crate) fn paper_progressive_tool(&self,tool:&str,args:&Value,scope:&Value,run:&Value)->CoreResult<Value> {
        let bundle=&run["request"]["context"];
        if scope["readingSelection"]!=bundle["readingSelection"]||scope["readingFingerprint"]!=bundle["snapshot"]["bundleFingerprint"]
            {return Err("论文工具范围与当前任务原目录不一致。".into());}
        self.context_paper_verify(&json!({"bundle":bundle,"question":run["request"]["contextQuestion"]}))?;
        if tool=="business.paper.catalog" {return Ok(json!({"catalog":page(bundle["preparationSources"].as_array().ok_or("论文目录缺失。")?,args)}));}
        let mut prepare=bundle["preparation"].clone();prepare["scope"]=bundle["readingSelection"].clone();prepare["sourcesOnly"]=json!(false);
        let limit=args["maxCharacters"].as_u64().unwrap_or(4_000).clamp(200,READ_LIMIT as u64) as usize;
        prepare["maxCharacters"]=json!(limit);prepare["perPaper"]=json!(4);
        let key=text(args,"sourceKey");let paper=text(args,"paperId");let attachment=text(args,"attachmentKey");
        let selected:Vec<_>=bundle["readingSelection"]["items"].as_array().into_iter().flatten().filter(|source|
            (key.is_empty()||source_key(source)==key)&&(paper.is_empty()||source["paperId"]==paper)&&(attachment.is_empty()||source["attachmentKey"]==attachment)).cloned().collect();
        if selected.is_empty(){return Err("论文或附件不在本任务冻结资料范围内。".into());}
        prepare["scope"]=json!({"kind":"papers","items":selected});
        prepare["question"]=if tool=="business.paper.search"{args["query"].clone()}else{bundle["question"].clone()};
        let read=self.context_build(&prepare)?;
        let mut candidates=read["items"].as_array().cloned().unwrap_or_default();
        if tool=="business.paper.open" {
            let page=args["page"].as_u64().ok_or("打开论文原文需要明确物理页。未知页码请改用搜索，不能推测跳转。")?;
            candidates.clear();
            for source in read["sources"].as_array().into_iter().flatten() {
                if !text(source,"level").starts_with("fulltext"){continue;}
                let parser=if source["level"]=="fulltext-mineru"{"mineru"}else{"pdf-text"};
                for mut item in self.passages_of(text(source,"paperId"),text(source,"attachmentKey"),parser)? {
                    if item["page"].as_u64()!=Some(page){continue;}
                    item["paperId"]=source["paperId"].clone();item["attachmentKey"]=source["attachmentKey"].clone();
                    item["paperTitle"]=source["title"].clone();item["level"]=source["level"].clone();
                    item["sourceSnapshot"]=source["sourceSnapshot"].clone();item["libraryIdentity"]=source["libraryIdentity"].clone();
                    candidates.push(item);
                }
            }
        }
        let prior:Vec<_>=run["toolTrace"].as_array().into_iter().flatten().filter(|receipt|receipt["state"]=="completed"&&matches!(text(receipt,"toolId"),"business.paper.search"|"business.paper.open"))
            .flat_map(|receipt|receipt["result"]["items"].as_array().cloned().unwrap_or_default()).collect();
        let used:usize=prior.iter().map(|item|text(item,"quote").chars().count()).sum();
        let total=bundle["maxCharacters"].as_u64().unwrap_or(24_000) as usize;let available=limit.min(total.saturating_sub(used));
        let mut items:Vec<Value>=Vec::new();let mut reused=Vec::new();let mut supplied=0;let mut omitted=0;
        for mut item in candidates {
            let quote=text(&item,"quote");if quote.trim().is_empty(){continue;}
            if let Some(known)=prior.iter().chain(items.iter()).find(|known|known["paperId"]==item["paperId"]&&known["attachmentKey"]==item["attachmentKey"]&&known["id"]==item["id"]&&known["quote"]==item["quote"]){reused.push(known["reference"].clone());continue;}
            let count=quote.chars().count();if count>available.saturating_sub(supplied){omitted+=1;continue;}
            item["reference"]=json!(format!("P{}",prior.len()+items.len()+1));item["sourceKind"]=json!("paper");item["sourceKey"]=json!(source_key(&item));
            item["included"]=json!(true);items.push(item);supplied+=count;
        }
        let sources:Vec<_>=read["sources"].as_array().into_iter().flatten().filter(|source|items.iter().any(|item|source_key(item)==source_key(source))).map(|source|{
            let mut source=source.clone();source["sourceKey"]=json!(source_key(&source));source["sourceKind"]=json!("paper");source
        }).collect();
        self.context_paper_verify(&json!({"bundle":bundle,"question":bundle["question"]}))?;
        Ok(json!({"items":items,"sources":sources,"characters":supplied,"reusedReferences":reused,"readingFingerprint":scope["readingFingerprint"],
            "budget":{"perRead":limit,"total":total,"used":used+supplied,"remaining":total.saturating_sub(used+supplied)},
            "warnings":if omitted>0{json!([{"code":"read-budget","omittedPassages":omitted,"message":"完整片段超过本次或累计正文读取余量，未截断为完整证据；请缩小页段、调整读取量或基于已有原文说明缺口。"}])}else{json!([])},
            "notice":"只引用实际成功读取的P标识；页码与可信度来自原文索引，未知页码不生成跳转。"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Core, Value, Value) {
        let (temp,core)=crate::test_support::core();let path=temp.path().join("paper-reading.pdf");
        std::fs::write(&path,crate::attachment_tests::pdf("Synthetic weight sampling",2)).unwrap();
        let paper=core.save_paper(json!({"id":"local-pdf-paper-reading","title":"Isolated weight sampling paper","source":"local-pdf","pdfPath":path})).unwrap();
        let loaded=core.call("reader.load",json!({"paperId":paper["id"],"attachmentKey":"local"})).unwrap();
        core.call("fulltext.index.pages",json!({"paperId":paper["id"],"attachmentKey":"local","sha256":loaded["sha256"],"pageCount":2,
            "pages":[{"page":1,"text":"Introduction and problem statement."},{"page":2,"text":"Bayes by Backprop weight sampling uses w = mu + sigma * epsilon, with standard normal epsilon. Reparameterization samples stochastic weights."}]})).unwrap();
        let bundle=core.call("context.paper.prepare",json!({"question":"How are stochastic weights sampled?","scope":{"kind":"attachment","paperId":paper["id"],"attachmentKey":"local"},"maxCharacters":24000})).unwrap();
        (temp,core,paper,bundle)
    }
    fn begin(core:&Core,paper:&Value,bundle:&Value)->Value {
        let workspace=crate::workspace_id(&core.root);let origin=json!({"module":"reader","objectId":paper["id"]});
        core.call("model.runs.begin",json!({"id":"paper-reading-run","workspaceId":workspace,"origin":origin,"purpose":"Isolated ordinary paper contract; no model request",
            "request":{"prompt":"Read the necessary page and cite P1","route":{"kind":"agent"},"context":bundle,"contextQuestion":bundle["question"],
            "businessTools":{"formatVersion":1,"workspaceId":workspace,"origin":origin,"paperIds":[paper["id"]],"toolIds":["business.paper.catalog","business.paper.search","business.paper.open","business.reading.rules"],
                "readingSelection":bundle["readingSelection"],"readingFingerprint":bundle["snapshot"]["bundleFingerprint"],"allowNetwork":false,"maxCalls":12}}})).unwrap()["run"].clone()
    }
    fn read(core:&Core,run:&Value,id:&str,args:Value)->Value {
        core.call("business.tools.call",json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":id,"toolId":"business.paper.open","arguments":args})).unwrap()
    }
    #[test]
    fn paper_progressive_reads_original_page_deduplicates_verifies_and_reopens() {
        let (temp,core,paper,bundle)=fixture();let original=bundle.clone();
        assert_eq!(bundle["items"],json!([]));assert!(!bundle.to_string().contains("w = mu"));
        let run=begin(&core,&paper,&bundle);let args=json!({"paperId":paper["id"],"attachmentKey":"local","page":2});
        let rules=core.call("business.tools.call",json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"rules","toolId":"business.reading.rules","arguments":{}})).unwrap();
        assert_eq!(rules["state"],"completed");assert_eq!(rules["result"]["evidence"],false);assert_eq!(text(&rules["result"],"version").len(),64);assert!(!text(&rules["result"],"content").is_empty());
        let receipt=read(&core,&run,"read1",args.clone());assert_eq!(receipt["state"],"completed","{receipt}");
        let item=&receipt["result"]["items"][0];assert!(text(item,"quote").contains("w = mu + sigma * epsilon"));assert_eq!(item["page"],2);assert_eq!(item["pageLinkable"],true);assert_eq!(item["reference"],"P1");
        let repeat=read(&core,&run,"read2",args);assert_eq!(repeat["result"]["items"],json!([]));assert_eq!(repeat["result"]["reusedReferences"],json!(["P1"]));
        let foreign=read(&core,&run,"foreign",json!({"paperId":paper["id"],"attachmentKey":"foreign","page":2}));assert_eq!(foreign["state"],"failed");assert!(foreign["result"].is_null());
        let verified=core.call("business.tools.paper.verify",json!({"workspaceId":run["workspaceId"],"runId":run["id"]})).unwrap();assert_eq!(verified["verifiedReadReceipts"],2);
        let finished=core.call("model.runs.finish",json!({"id":run["id"],"workspaceId":run["workspaceId"],"expectedRevision":1,"state":"completed","result":{"text":"重参数化采样 w = mu + sigma * epsilon，其中 epsilon 服从标准正态 [P1]","toolTrace":[rules,receipt,repeat,foreign]},"proposal":null})).unwrap()["run"].clone();
        drop(core);let reopened=Core::open(temp.path()).unwrap();let saved=reopened.call("model.runs.get",json!({"id":run["id"],"workspaceId":run["workspaceId"]})).unwrap()["run"].clone();
        assert_eq!(saved["result"],finished["result"]);assert_eq!(saved["request"]["context"],original);assert_eq!(saved["toolTrace"].as_array().unwrap().len(),4);
        assert!(reopened.call("business.tools.call",json!({"workspaceId":run["workspaceId"],"runId":run["id"],"callId":"late","toolId":"business.paper.open","arguments":{"page":2}})).is_err());
    }
    #[test]
    fn paper_progressive_changed_source_and_rewritten_directory_are_rejected() {
        let (_temp,core,paper,bundle)=fixture();let run=begin(&core,&paper,&bundle);
        let receipt=read(&core,&run,"read1",json!({"page":2}));assert_eq!(receipt["state"],"completed","{receipt}");
        let mut changed=bundle.clone();changed["readingSelection"]["items"][0]["attachmentKey"]=json!("foreign");changed["snapshot"].as_object_mut().unwrap().remove("bundleFingerprint");changed["snapshot"]["bundleFingerprint"]=json!(fingerprint(&changed));
        assert!(core.context_paper_verify(&json!({"bundle":changed,"question":bundle["question"]})).is_err());
        std::fs::write(text(&paper,"pdfPath"),crate::attachment_tests::pdf("Changed source",2)).unwrap();
        assert!(core.call("business.tools.paper.verify",json!({"workspaceId":run["workspaceId"],"runId":run["id"]})).is_err());
        let failed=read(&core,&run,"changed",json!({"page":2}));assert_eq!(failed["state"],"failed");assert!(failed["result"].is_null());
        assert!(text(&receipt["result"]["items"][0],"quote").contains("w = mu"));
    }
}
