use crate::{text, CoreResult};
use serde_json::Value;
use std::collections::HashSet;

fn valid_text(value: &Value) -> bool { value.as_str().is_some_and(|value| value.chars().count() <= 500_000) }
fn valid_id(value: &Value) -> bool { value.as_str().is_some_and(|value| !value.trim().is_empty() && value.len() <= 200) }
pub(crate) fn validate_research_data(artifact: &Value, run: &Value) -> CoreResult<()> {
    let kind=text(artifact,"kind");
    if !["project-report","literature-qa","literature-review","evidence-matrix","research-graph","journal-club"].contains(&kind) {return Ok(());}
    let data=&artifact["data"];
    if !valid_text(&data["title"])||text(data,"title").trim().is_empty()||text(data,"title").chars().count()>500||!valid_text(&data["content"])||text(data,"content").trim().is_empty() {return Err("科研成果需要完整标题与data.content正文。".into());}
    let allowed=run["request"]["businessTools"].get("paperIds").and_then(Value::as_array);
    let paper=|value:&Value|valid_id(value)&&allowed.is_none_or(|papers|papers.contains(value));
    if kind=="evidence-matrix" {
        let fields=data["fields"].as_array().filter(|values|values.len()<=30).ok_or("矩阵候选缺少字段列表或超过预算。")?;
        let mut seen=HashSet::new();
        for field in fields {if !field.is_object()||!valid_id(&field["name"])||text(field,"name").chars().count()>60||!valid_text(&field["description"])||text(field,"description").chars().count()>400||!valid_text(&field["query"])||text(field,"query").chars().count()>200||!seen.insert(text(field,"name")){return Err("矩阵候选字段无效或重复。".into());}}
        let cells=data["cells"].as_array().filter(|values|values.len()<=500).ok_or("矩阵候选缺少单元格列表或超过预算。")?;
        let mut seen=HashSet::new();
        for cell in cells {if !cell.is_object()||!paper(&cell["paperId"])||!valid_id(&cell["field"])||!valid_text(&cell["value"])||!valid_text(&cell["quote"])||cell["verification"]!="pending"||!cell["page"].is_null()&&!cell["page"].as_u64().is_some_and(|value|value>0)||!seen.insert((text(cell,"paperId"),text(cell,"field"))) {return Err("矩阵候选文献、来源或待核验状态无效。".into());}}
    }
    if kind=="research-graph" {
        let nodes=data["nodes"].as_array().filter(|values|!values.is_empty()&&values.len()<=300).ok_or("图谱候选需要1至300个节点。")?;
        let mut ids=HashSet::new();
        for node in nodes {
            if !paper(&node["id"])||node.as_object().is_none_or(|fields|fields.keys().any(|key|!["id","position"].contains(&key.as_str())))||!ids.insert(text(node,"id")) {return Err("图谱候选节点超出真实文献范围或包含派生字段。".into());}
            if !node["position"].is_null()&&(!node["position"]["x"].as_f64().is_some_and(f64::is_finite)||!node["position"]["y"].as_f64().is_some_and(f64::is_finite)){return Err("图谱位置无效。".into());}
        }
        let edges=data["edges"].as_array().filter(|values|values.len()<=600).ok_or("图谱候选引用边无效或超过预算。")?;
        let mut seen=HashSet::new();
        for edge in edges {if edge.as_object().is_none_or(|fields|fields.keys().any(|key|!["source","target"].contains(&key.as_str())))||!ids.contains(text(edge,"source"))||!ids.contains(text(edge,"target"))||edge["source"]==edge["target"]||!seen.insert((text(edge,"source"),text(edge,"target"))){return Err("图谱候选边不属于节点集合或重复。".into());}}
    }
    if kind=="journal-club" {
        let sections=data["sections"].as_array().filter(|values|values.len()==9).ok_or("组会成果需要完整九节。")?;
        let mut seen=HashSet::new();
        for section in sections {if !section.is_object()||!crate::journal_club::SECTION_IDS.contains(&text(section,"id"))||!seen.insert(text(section,"id"))||!valid_text(&section["title"])||!valid_text(&section["text"])||!section["figureIds"].as_array().is_some_and(|values|values.iter().all(valid_id))||!section["sourceReferences"].as_array().is_some_and(|values|values.iter().all(valid_id)){return Err("组会小节、图片或来源列表无效。".into());}}
    }
    Ok(())
}
