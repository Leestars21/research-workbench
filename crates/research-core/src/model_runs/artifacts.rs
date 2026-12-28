//! Review records link retained artifacts to actual local objects without writing those objects.
use super::*;

pub(super) fn validate_reviews(run:&Value)->CoreResult<()> {
    if let Some(artifacts)=run["result"]["artifacts"].as_array(){for artifact in artifacts {crate::business_tools::validate_artifact(artifact,run)?;}}
    if let Some(reviews)=run.get("artifactReviews") {
        let reviews=reviews.as_array().filter(|items|items.len()<=1000).ok_or("成果审核记录无效或超限。")?;
        for review in reviews {
            let mut canonical=review.clone();canonical.as_object_mut().ok_or("成果审核记录必须为对象。")?.remove("fingerprint");
            if review["runId"]!=run["id"]||review["workspaceId"]!=run["workspaceId"]||review["fingerprint"]!=fingerprint(&canonical)||!matches!(text(review,"decision"),"rejected"|"continue-requested"|"import-reviewed"|"imported"|"accepted")||!run["result"]["artifacts"].as_array().into_iter().flatten().any(|artifact|artifact["fingerprint"]==review["artifactFingerprint"]) {return Err("成果审核身份、决策或指纹不一致。".into());}
        }
    }
    Ok(())
}
fn candidate<'a>(artifact:&'a Value,candidate_id:&str,run:&Value)->CoreResult<&'a Value> {
    if artifact["kind"]!="skill-discovery" {return Err("候选导入审核只适用于Skill发现成果。".into());}
    let candidate=artifact["data"]["candidates"].as_array().into_iter().flatten().find(|candidate|candidate["id"]==candidate_id).ok_or("成果中没有此候选。")?;
    if !run["toolTrace"].as_array().into_iter().flatten().any(|receipt|receipt["toolId"]=="skill.repository.inspect"&&receipt["state"]=="completed"&&receipt["result"]["completeTree"]==true&&receipt["result"]["source"]["repository"]==candidate["repository"]&&receipt["result"]["source"]["skillPath"]==candidate["skillPath"]&&receipt["result"]["source"]["commit"]==candidate["commit"]) {return Err("候选缺少本任务实际读取的来源与Commit。".into());}
    Ok(candidate)
}
fn imported_source_matches(skill:&Value,candidate:&Value)->bool {
    let source=&skill["upstream"];let provenance=&skill["provenance"];
    let path=source.get("subdirectory").unwrap_or(&source["skillPath"]);
    source["kind"]=="github"&&source["repository"]==candidate["repository"]&&path==&candidate["skillPath"]&&source["resolvedCommit"]==candidate["commit"]&&provenance["sourceKind"]=="github"&&provenance["upstreamCommit"]==candidate["commit"]&&provenance["subdirectory"]==candidate["skillPath"]&&provenance["contentHash"]==skill["treeHash"]&&provenance["localModified"]==false
}
fn graph_payload(value:&Value)->Value {
    let mut nodes=value["nodes"].as_array().into_iter().flatten().map(|node|json!({"id":node["id"],"position":node["position"]})).collect::<Vec<_>>();nodes.sort_by_key(|node|text(node,"id").to_string());
    let mut edges=value["edges"].as_array().into_iter().flatten().map(|edge|json!({"source":edge["source"],"target":edge["target"]})).collect::<Vec<_>>();edges.sort_by_key(|edge|(text(edge,"source").to_string(),text(edge,"target").to_string()));
    json!({"nodes":nodes,"edges":edges})
}
impl Core {
    fn module_artifact_receipt(&self,db:&Connection,run:&Value,artifact:&Value,target:&Value)->CoreResult<Value> {
        crate::business_tools::validate_research_data(artifact,run)?;
        match text(target,"kind") {
            "evidence-matrix"=>{
                if artifact["kind"]!="evidence-matrix"||run["origin"]["module"]!="research"||run["origin"]["objectId"]!="evidence-matrix" {return Err("矩阵采用目标与成果模块不同。".into());}
                let fields=artifact["data"]["fields"].as_array().ok_or("矩阵成果字段无效。")?;
                let cells=artifact["data"]["cells"].as_array().ok_or("矩阵成果单元格无效。")?;
                let targets=target["cells"].as_array().filter(|values|values.len()==cells.len()).ok_or("矩阵采用回执必须包含全部候选单元格。")?;
                if target["fields"]!=!fields.is_empty()||fields.is_empty()&&cells.is_empty(){return Err("矩阵候选没有对应的实际保存内容。".into());}
                if !fields.is_empty() {
                    let raw:String=db.query_row("SELECT value FROM settings WHERE key='evidenceFields'",[],|row|row.get(0)).map_err(|e|err("矩阵字段采用核对",e))?;
                    let saved:Value=serde_json::from_str(&raw).map_err(|e|err("矩阵字段JSON",e))?;
                    if saved!=artifact["data"]["fields"]{return Err("实际保存的矩阵字段与候选不一致。".into());}
                }
                let mut receipt_cells=Vec::new();let mut seen=std::collections::HashSet::new();
                for (candidate,target) in cells.iter().zip(targets) {
                    if !seen.insert(text(target,"id")){return Err("矩阵采用不能重复引用同一单元格。".into());}
                    let raw:String=db.query_row("SELECT data FROM evidence WHERE id=?1",[text(target,"id")],|row|row.get(0)).map_err(|e|err("矩阵单元格采用核对",e))?;
                    let saved:Value=serde_json::from_str(&raw).map_err(|e|err("矩阵单元格JSON",e))?;
                    if saved["updatedAt"]!=target["expectedUpdatedAt"]||["paperId","field","value","quote","page","attachmentKey","basis"].iter().any(|key|candidate.get(key).is_some_and(|value|value!=&saved[key])) {return Err("实际矩阵单元格版本、正文或来源与候选不同。".into());}
                    receipt_cells.push(json!({"id":saved["id"],"updatedAt":saved["updatedAt"],"paperId":saved["paperId"],"field":saved["field"],"dataFingerprint":fingerprint(&saved)}));
                }
                Ok(json!({"kind":"evidence-matrix","fieldsFingerprint":fingerprint(&artifact["data"]["fields"]),"cells":receipt_cells,"contentFingerprint":fingerprint(&artifact["data"]["content"])}))
            },
            "research-graph"=>{
                if artifact["kind"]!="research-graph"||run["origin"]["module"]!="research"||target["mode"]!="create"&&run["origin"]["objectId"]!="research-graph"&&run["origin"]["objectId"]!=target["id"] {return Err("图谱采用目标与成果对象不同。".into());}
                if target["mode"]=="create"&&run["origin"]["objectId"]==target["id"] {return Err("派生图谱不能冒认覆盖来源图谱。".into());}
                let saved=self.graph_read_in_transaction(db,text(target,"id"))?;
                if saved["updatedAt"]!=target["expectedUpdatedAt"]||saved["configFingerprint"]!=target["expectedFingerprint"]||graph_payload(&saved)!=graph_payload(&artifact["data"]) {return Err("已保存图谱版本、节点或引用边与候选不同。".into());}
                Ok(json!({"kind":"research-graph","id":saved["id"],"mode":target["mode"],"sourceObjectId":run["origin"]["objectId"],"updatedAt":saved["updatedAt"],"configFingerprint":saved["configFingerprint"],"contentFingerprint":fingerprint(&artifact["data"]["content"])}))
            },
            "journal-club"=>{
                if artifact["kind"]!="journal-club"||run["origin"]["module"]!="journal-club"||run["origin"]["objectId"]!=target["id"] {return Err("组会采用目标与成果对象不同。".into());}
                let saved=crate::journal_club::load_run(db,text(target,"id"))?;
                let report=&saved["reviewedReport"];
                if saved["workspaceId"]!=run["workspaceId"]||saved["revision"]!=target["expectedRevision"]||saved["updatedAt"]!=target["expectedUpdatedAt"]||report["sourceModelRunId"]!=run["id"]||report["artifactFingerprint"]!=artifact["fingerprint"]||report["text"]!=artifact["data"]["content"]||report["title"]!=artifact["data"]["title"] {return Err("实际组会修订版本、来源或正文与候选不同。".into());}
                Ok(json!({"kind":"journal-club","id":saved["id"],"revision":saved["revision"],"updatedAt":saved["updatedAt"],"contentFingerprint":fingerprint(&report["text"]),"sourceModelRunId":run["id"]}))
            },
            _=>Err("此科研成果保存目标尚不支持。".into())
        }
    }
}
impl Core {
    pub(crate) fn model_artifact_review(&self,args:&Value)->CoreResult<Value> {
        self.model_workspace(args)?;record_size(args)?;
        if args["confirmed"]!=true {return Err("成果审核需要明确确认。".into());}
        if args.as_object().ok_or("成果审核参数必须为对象。")?.keys().any(|key|!["workspaceId","id","expectedRevision","artifactFingerprint","decision","confirmed","candidateId","target"].contains(&key.as_str())) {return Err("成果审核包含不支持的参数。".into());}
        let decision=text(args,"decision");
        if !matches!(decision,"rejected"|"continue-requested"|"import-reviewed"|"imported"|"accepted"){return Err("未知成果审核决定。".into());}
        let target=&args["target"];
        let detail=if decision=="imported" {
            if target["kind"]!="skill"{return Err("已导入成果需绑定真实已安装Skill。".into());}
            self.call("skills.read",json!({"workspaceId":args["workspaceId"],"id":target["id"],"path":"SKILL.md"}))?
        }else{Value::Null};
        let mut db=self.db.lock().map_err(|_|"SQLite锁失效")?;
        let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e|err("成果审核事务",e))?;
        let mut run=row(&tx,required_id(args,"id")?)?.ok_or("成果任务不存在。")?;
        if run["workspaceId"]!=args["workspaceId"]||run["state"]!="completed"{return Err("成果任务身份或状态已变化。".into());}
        let artifact=run["result"]["artifacts"].as_array().into_iter().flatten().find(|artifact|artifact["fingerprint"]==args["artifactFingerprint"]).cloned().ok_or("成果指纹已变化，请重新读取。")?;
        let mut reviews=run["artifactReviews"].as_array().cloned().unwrap_or_default();
        let previous=reviews.iter().rev().find(|review|review["artifactFingerprint"]==artifact["fingerprint"]&&review["candidateId"]==args["candidateId"]);
        if let Some(previous)=previous {
            if previous["decision"]==decision&&previous["target"]==args["target"]{return Ok(json!({"run":self.model_public_run(run)?,"review":previous,"reused":true,"localSaved":true}));}
            if matches!(text(previous,"decision"),"imported"|"accepted"){return Err("成果已绑定保存对象，旧审核不能改写其完成状态。".into());}
        }
        if run["revision"]!=args["expectedRevision"]{return Err("成果任务版本已变化，请重新读取并审核。".into());}
        let mut receipt=Value::Null;
        if matches!(decision,"import-reviewed"|"imported") {
            let candidate=candidate(&artifact,text(args,"candidateId"),&run)?;
            if decision=="imported" {
                let file=&detail["file"];
                let current=self.skill_target_before(&tx,&json!({"kind":"skill","mode":"update","id":target["id"],"expectedRevision":target["expectedRevision"],"expectedTreeHash":target["expectedTreeHash"],"readFiles":[{"path":"SKILL.md","sha256":file["sha256"],"bytes":file["bytes"],"textStatus":file["textStatus"],"text":file["text"]}]}),&json!({"module":"skills","objectId":target["id"]}))?;
                let skill=&current["before"]["skill"];
                if !imported_source_matches(skill,candidate){return Err("已安装Skill的真实来源、Commit、目录或包指纹与候选不一致。".into());}
                receipt=json!({"kind":"skill","id":skill["id"],"revision":skill["revision"],"treeHash":skill["treeHash"],"upstream":skill["upstream"],"provenance":skill["provenance"]});
            }
        }else if decision=="accepted" {
            if ["evidence-matrix","research-graph","journal-club"].contains(&text(target,"kind")) {
                receipt=self.module_artifact_receipt(&tx,&run,&artifact,target)?;
            }else{
            if artifact["kind"]=="skill-discovery"||target["kind"]!="note" {return Err("研究成果采用需绑定已保存的真实笔记。".into());}
            let content=artifact["data"]["content"].as_str().filter(|text|!text.trim().is_empty()).ok_or("可采用成果需在 data.content 提供完整笔记正文。")?;
            let current=target_before(&tx,&json!({"kind":"note","mode":"update","id":target["id"],"expectedUpdatedAt":target["expectedUpdatedAt"]}),&json!({"module":"notes","objectId":target["id"]}))?;
            let note=&current["before"];
            if note["content"]!=content||artifact["data"]["title"].is_string()&&note["title"]!=artifact["data"]["title"] {return Err("已保存笔记的真实正文或标题与成果不一致，未登记采用成功。".into());}
            let project_id=target["projectId"].as_str().or(run["origin"]["projectId"].as_str());
            if let Some(project_id)=project_id {
                if run["origin"]["projectId"].is_string()&&run["origin"]["projectId"]!=project_id{return Err("成果不能改为另一科研项目的采用记录。".into());}
                let raw:String=tx.query_row("SELECT data FROM projects WHERE id=?1",[project_id],|row|row.get(0)).map_err(|e|err("成果项目关联",e))?;
                let project:Value=serde_json::from_str(&raw).map_err(|e|err("成果项目JSON",e))?;
                if !project["noteIds"].as_array().is_some_and(|items|items.contains(&note["id"])){return Err("笔记尚未关联此科研项目，未登记项目采用成功。".into());}
            }
            receipt=json!({"kind":"note","id":note["id"],"updatedAt":note["updatedAt"],"contentFingerprint":fingerprint(&json!(content)),"projectId":project_id});
            }
        }else if !target.is_null(){return Err("拒绝或继续分析决定不能附带保存对象。".into());}
        let mut review=json!({"workspaceId":run["workspaceId"],"runId":run["id"],"artifactFingerprint":artifact["fingerprint"],"candidateId":args["candidateId"],"decision":decision,"target":args["target"],"receipt":receipt,"reviewedAt":now()});
        review["fingerprint"]=json!(fingerprint(&review));reviews.push(review.clone());
        run["artifactReviews"]=json!(reviews);run["revision"]=json!(run["revision"].as_u64().unwrap()+1);run["updatedAt"]=json!(now());
        store(&tx,&run)?;tx.commit().map_err(|e|err("成果审核提交",e))?;
        Ok(json!({"run":self.model_public_run(run)?,"review":review,"reused":false,"localSaved":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn imported_source_uses_actual_commit_and_tree_not_the_requested_branch() {
        let candidate=json!({"repository":"owner/repo","skillPath":"skills/example","commit":"a".repeat(40)});
        let skill=json!({"treeHash":"tree","upstream":{"kind":"github","repository":"owner/repo","subdirectory":"skills/example","revision":"main","resolvedCommit":"a".repeat(40)},"provenance":{"sourceKind":"github","upstreamCommit":"a".repeat(40),"subdirectory":"skills/example","contentHash":"tree","localModified":false}});
        assert!(imported_source_matches(&skill,&candidate));
        let mut wrong=skill.clone();wrong["upstream"]["resolvedCommit"]=json!("main");assert!(!imported_source_matches(&wrong,&candidate));
        let mut modified=skill;modified["provenance"]["localModified"]=json!(true);assert!(!imported_source_matches(&modified,&candidate));
    }
    fn report_run(core:&Core,id:&str)->Value {
        let workspace=crate::workspace_id(&core.root);let origin=json!({"module":"skills","objectId":"deep-research"});
        core.call("model.runs.begin",json!({"id":id,"workspaceId":workspace,"origin":origin,"purpose":"Retained report fixture","request":{"prompt":"Fixture report","route":{"kind":"agent"}}})).unwrap();
        core.call("model.runs.finish",json!({"id":id,"workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Report","artifacts":[{"formatVersion":1,"kind":"deep-research","workspaceId":workspace,"runId":id,"origin":origin,"data":{"title":"Research report","content":"# Research report\n\nActual complete Markdown $x=2$."},"sources":[]}]}})).unwrap()["run"].clone()
    }
    fn review_args(run:&Value,decision:&str,target:Value)->Value {json!({"id":run["id"],"workspaceId":run["workspaceId"],"expectedRevision":run["revision"],"artifactFingerprint":run["result"]["artifacts"][0]["fingerprint"],"decision":decision,"target":target,"confirmed":true})}
    #[test] fn accepted_report_links_exact_actual_note_content_and_reopens_with_its_receipt() {
        let (temp,core)=crate::test_support::core();let run=report_run(&core,"report-accepted");let artifact=&run["result"]["artifacts"][0];
        let note=core.call("notes.save",json!({"title":artifact["data"]["title"],"content":artifact["data"]["content"]})).unwrap()["note"].clone();
        let args=review_args(&run,"accepted",json!({"kind":"note","id":note["id"],"expectedUpdatedAt":note["updatedAt"]}));
        let saved=core.call("model.runs.artifact.review",args.clone()).unwrap();assert_eq!(saved["review"]["receipt"]["id"],note["id"]);assert_eq!(saved["run"]["revision"],3);
        assert_eq!(core.call("model.runs.artifact.review",args).unwrap()["reused"],true);
        drop(core);let reopened=Core::open(temp.path()).unwrap();let restored=reopened.call("model.runs.get",json!({"id":run["id"],"workspaceId":run["workspaceId"]})).unwrap()["run"].clone();assert_eq!(restored["artifactReviews"],saved["run"]["artifactReviews"]);
    }
    #[test] fn wrong_note_body_stale_guard_or_unlinked_project_cannot_claim_report_adoption() {
        let (_temp,core)=crate::test_support::core();let run=report_run(&core,"report-guards");
        let note=core.call("notes.save",json!({"title":"Research report","content":"Different human content"})).unwrap()["note"].clone();
        assert!(core.call("model.runs.artifact.review",review_args(&run,"accepted",json!({"kind":"note","id":note["id"],"expectedUpdatedAt":note["updatedAt"]}))).unwrap_err().contains("真实正文"));
        let edited=core.call("notes.save",json!({"id":note["id"],"expectedUpdatedAt":note["updatedAt"],"title":"Research report","content":run["result"]["artifacts"][0]["data"]["content"]})).unwrap()["note"].clone();
        assert!(core.call("model.runs.artifact.review",review_args(&run,"accepted",json!({"kind":"note","id":edited["id"],"expectedUpdatedAt":"stale"}))).is_err());
        let project=core.call("projects.save",json!({"name":"Unlinked project"})).unwrap();
        assert!(core.call("model.runs.artifact.review",review_args(&run,"accepted",json!({"kind":"note","id":edited["id"],"expectedUpdatedAt":edited["updatedAt"],"projectId":project["id"]}))).unwrap_err().contains("尚未关联"));
        assert!(core.call("model.runs.get",json!({"id":run["id"],"workspaceId":run["workspaceId"]})).unwrap()["run"]["artifactReviews"].is_null());
    }
    #[test] fn artifact_rejection_is_durable_and_wrong_fingerprint_revision_or_confirmation_is_refused() {
        let (_temp,core)=crate::test_support::core();let run=report_run(&core,"review-guards");let valid=review_args(&run,"rejected",Value::Null);
        for (key,value) in [("confirmed",json!(false)),("artifactFingerprint",json!("forged")),("expectedRevision",json!(99)),("workspaceId",json!("foreign"))]{let mut invalid=valid.clone();invalid[key]=value;assert!(core.call("model.runs.artifact.review",invalid).is_err());}
        let saved=core.call("model.runs.artifact.review",valid).unwrap();assert_eq!(saved["review"]["decision"],"rejected");assert_eq!(saved["run"]["artifactReviews"].as_array().unwrap().len(),1);
    }
    fn module_run(core:&Core,id:&str,kind:&str,origin:Value,data:Value,papers:Value)->Value {
        let workspace=crate::workspace_id(&core.root);
        core.call("model.runs.begin",json!({"id":id,"workspaceId":workspace,"origin":origin,"purpose":"Module adoption fixture","request":{"prompt":"Module candidate","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"artifactDataVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.artifact.submit"],"paperIds":papers,"allowNetwork":false,"maxCalls":5}}})).unwrap();
        core.call("model.runs.finish",json!({"id":id,"workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Module candidate","artifacts":[{"formatVersion":1,"kind":kind,"workspaceId":workspace,"runId":id,"origin":origin,"data":data,"sources":[]}]}})).unwrap()["run"].clone()
    }
    #[test] fn matrix_artifact_adoption_checks_actual_saved_fields_cells_and_source_versions() {
        let (temp,core)=crate::test_support::core();
        let paper=core.save_paper(json!({"id":"matrix-paper","key":"MATRIX01","title":"Matrix paper"})).unwrap();
        let data=json!({"title":"证据矩阵成果","content":"完整矩阵分析与候选来源。","fields":[{"name":"强度","description":"破坏强度","query":"strength"}],"cells":[{"paperId":paper["id"],"field":"强度","value":"5 MPa","quote":"Strength is 5 MPa.","page":2,"verification":"pending"}]});
        let run=module_run(&core,"matrix-adoption","evidence-matrix",json!({"module":"research","objectId":"evidence-matrix"}),data.clone(),json!([paper["id"]]));
        let before_fields=core.call("evidence.fields.get",json!({})).unwrap();
        core.call("evidence.fields.set",json!({"fields":data["fields"],"expectedFingerprint":before_fields["fingerprint"]})).unwrap();
        assert!(core.call("evidence.fields.set",json!({"fields":[{"name":"must not overwrite","description":"","query":""}],"expectedFingerprint":before_fields["fingerprint"]})).unwrap_err().contains("原字段未修改"));
        let saved=core.call("evidence.save",data["cells"][0].clone()).unwrap();
        let mut collision=data["cells"][0].clone();collision["id"]=saved["id"].clone();collision["expectedAbsent"]=json!(true);collision["value"]=json!("must not overwrite");assert!(core.call("evidence.save",collision.clone()).unwrap_err().contains("原单元格未覆盖"));
        collision["expectedAbsent"]=json!(false);collision["expectedUpdatedAt"]=json!("stale");assert!(core.call("evidence.save",collision).unwrap_err().contains("已变化"));
        let target=json!({"kind":"evidence-matrix","fields":true,"cells":[{"id":saved["id"],"expectedUpdatedAt":saved["updatedAt"]}]});
        let mut wrong=target.clone();wrong["cells"][0]["expectedUpdatedAt"]=json!("old");assert!(core.call("model.runs.artifact.review",review_args(&run,"accepted",wrong)).is_err());
        core.call("evidence.fields.set",json!({"fields":[{"name":"其他字段","description":"差异","query":"other"}]})).unwrap();assert!(core.call("model.runs.artifact.review",review_args(&run,"accepted",target.clone())).unwrap_err().contains("实际保存"));
        core.call("evidence.fields.set",json!({"fields":data["fields"]})).unwrap();
        let accepted=core.call("model.runs.artifact.review",review_args(&run,"accepted",target)).unwrap();assert_eq!(accepted["review"]["receipt"]["kind"],"evidence-matrix");assert_eq!(accepted["review"]["receipt"]["cells"][0]["id"],saved["id"]);
        drop(core);let restored=Core::open(temp.path()).unwrap().call("model.runs.get",json!({"workspaceId":run["workspaceId"],"id":run["id"]})).unwrap();assert_eq!(restored["run"]["artifactReviews"],accepted["run"]["artifactReviews"]);
    }
    #[test] fn graph_artifact_adoption_checks_actual_saved_nodes_positions_edges_and_guard() {
        let (_temp,core)=crate::test_support::core();
        let a=core.save_paper(json!({"key":"GRAPHA01","title":"Graph A"})).unwrap();let b=core.save_paper(json!({"key":"GRAPHB01","title":"Graph B"})).unwrap();
        core.db.lock().unwrap().execute("INSERT INTO citations(source_id,target_id,data) VALUES(?1,?2,?3)",params![text(&a,"id"),text(&b,"id"),json!({"source":a["id"],"target":b["id"],"kind":"cites"}).to_string()]).unwrap();
        let data=json!({"title":"图谱分析","content":"实际引用关系与后续检查。","nodes":[{"id":a["id"],"position":{"x":1,"y":2}},{"id":b["id"]}],"edges":[{"source":a["id"],"target":b["id"]}]});
        let saved=core.call("graph.save",json!({"name":"实际图谱","nodes":data["nodes"],"edges":data["edges"]})).unwrap();
        let collision=json!({"id":saved["id"],"name":"must not overwrite","nodes":data["nodes"],"edges":data["edges"],"expectedAbsent":true});assert!(core.call("graph.save",collision).unwrap_err().contains("原图未覆盖"));
        assert!(core.call("graph.save",json!({"id":saved["id"],"name":"must not overwrite","nodes":data["nodes"],"edges":data["edges"],"expectedUpdatedAt":"stale"})).unwrap_err().contains("已更新"));
        let run=module_run(&core,"graph-adoption","research-graph",json!({"module":"research","objectId":saved["id"]}),data.clone(),json!([a["id"],b["id"]]));
        let target=json!({"kind":"research-graph","id":saved["id"],"expectedUpdatedAt":saved["updatedAt"],"expectedFingerprint":saved["configFingerprint"]});
        let mut old=target.clone();old["expectedFingerprint"]=json!("old");assert!(core.call("model.runs.artifact.review",review_args(&run,"accepted",old)).is_err());
        let accepted=core.call("model.runs.artifact.review",review_args(&run,"accepted",target)).unwrap();assert_eq!(accepted["review"]["receipt"]["id"],saved["id"]);assert_eq!(accepted["review"]["receipt"]["kind"],"research-graph");
        let derived=core.call("graph.save",json!({"id":"graph-agent-derived","name":data["title"],"nodes":data["nodes"],"edges":data["edges"],"expectedAbsent":true})).unwrap();
        let derived_run=module_run(&core,"graph-derived-adoption","research-graph",json!({"module":"research","objectId":saved["id"]}),data,json!([a["id"],b["id"]]));
        let derived_target=json!({"kind":"research-graph","mode":"create","id":derived["id"],"expectedUpdatedAt":derived["updatedAt"],"expectedFingerprint":derived["configFingerprint"]});
        let adopted=core.call("model.runs.artifact.review",review_args(&derived_run,"accepted",derived_target)).unwrap();assert_eq!(adopted["review"]["receipt"]["sourceObjectId"],saved["id"]);
        assert_eq!(core.call("graph.get",json!({"id":saved["id"]})).unwrap(),saved);
    }
    #[test] fn legacy_research_artifacts_reopen_while_new_versioned_contracts_require_complete_content() {
        let (temp,core)=crate::test_support::core();let workspace=crate::workspace_id(&core.root);let origin=json!({"module":"research","objectId":"library-answer"});
        core.call("model.runs.begin",json!({"id":"legacy-qa-artifact","workspaceId":workspace,"origin":origin,"purpose":"Legacy artifact fixture","request":{"prompt":"Legacy answer","route":{"kind":"agent"}}})).unwrap();
        let artifact=json!({"formatVersion":1,"kind":"literature-qa","workspaceId":workspace,"runId":"legacy-qa-artifact","origin":origin,"data":{"text":"Retained historical answer"},"sources":[]});
        core.call("model.runs.finish",json!({"id":"legacy-qa-artifact","workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Retained historical answer","artifacts":[artifact]}})).unwrap();
        core.call("model.runs.begin",json!({"id":"strict-qa-artifact","workspaceId":workspace,"origin":origin,"purpose":"Versioned artifact fixture","request":{"prompt":"Complete answer","route":{"kind":"agent"},"businessTools":{"formatVersion":1,"artifactDataVersion":1,"workspaceId":workspace,"origin":origin,"toolIds":["business.artifact.submit"],"paperIds":[],"allowNetwork":false,"maxCalls":5}}})).unwrap();
        let incomplete=json!({"formatVersion":1,"kind":"literature-qa","workspaceId":workspace,"runId":"strict-qa-artifact","origin":origin,"data":{"text":"Incomplete new answer"},"sources":[]});
        assert!(core.call("model.runs.finish",json!({"id":"strict-qa-artifact","workspaceId":workspace,"expectedRevision":1,"state":"completed","result":{"text":"Incomplete new answer","artifacts":[incomplete]}})).unwrap_err().contains("data.content"));
        drop(core);let reopened=Core::open(temp.path()).unwrap();let restored=reopened.call("model.runs.get",json!({"workspaceId":workspace,"id":"legacy-qa-artifact"})).unwrap();assert_eq!(restored["run"]["result"]["artifacts"][0]["data"]["text"],"Retained historical answer");
    }
}
