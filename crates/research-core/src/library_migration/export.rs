//! Raw exchange data only. No CSL engine, model, network or filesystem calls.
use crate::{hash, CoreResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
mod formats;
mod normalize;
pub(crate) mod adapter;
pub(crate) mod files;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all="kebab-case")]
pub(crate) enum Format { Ris, Bibtex, CslJson }

#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Request {
    pub contract_version: u32,
    pub format: Format,
    pub selected_ids: Vec<String>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all="camelCase")]
pub(crate) struct Loss {pub item_id:String,pub field:String,pub code:String}

#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct Output {
    pub contract_version:u32,
    pub format:Format,
    pub mime_type:String,
    pub extension:String,
    pub selected_ids:Vec<String>,
    pub duplicate_selected_ids:Vec<String>,
    pub export_keys:BTreeMap<String,String>,
    pub losses:Vec<Loss>,
    pub content:String,
    pub content_sha256:String,
}

pub(crate) fn valid_id(id:&str)->bool {
    !id.is_empty() && id.len()<=256 && id.bytes().all(|b|b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub(crate) fn selection(request:&Request)->CoreResult<(Vec<String>,Vec<String>)> {
    if request.contract_version!=1 || request.selected_ids.is_empty() || request.selected_ids.len()>1000 {return Err("INVALID_EXPORT_CONTRACT".into());}
    let(mut seen,mut ordered,mut duplicates)=(BTreeSet::new(),Vec::new(),Vec::new());
    for id in &request.selected_ids {
        if !valid_id(id) {return Err("INVALID_SELECTED_ID".into());}
        if seen.insert(id.clone()) {ordered.push(id.clone());} else {duplicates.push(id.clone());}
    }
    Ok((ordered,duplicates))
}

fn loss(losses:&mut Vec<Loss>,id:&str,field:&str,code:&str) {
    losses.push(Loss{item_id:id.into(),field:field.into(),code:code.into()});
}

// article_numbers must come from an explicit typed sidecar, never inferred from page/number.
pub(crate) fn render(request:&Request,items:&[Value],article_numbers:&BTreeMap<String,String>)->CoreResult<Output> {
    let(ids,duplicates)=selection(request)?;
    if items.len()>1000 {return Err("TOO_MANY_EXPORT_INPUTS".into());}
    let mut by_id=BTreeMap::new();
    let mut input_bytes=0usize;
    for item in items {
        input_bytes=input_bytes.checked_add(item.to_string().len()).ok_or("EXPORT_INPUT_TOO_LARGE")?;
        if input_bytes>8*1024*1024 {return Err("EXPORT_INPUT_TOO_LARGE".into());}
        let id=item["id"].as_str().ok_or("MISSING_ITEM_ID")?;
        if !valid_id(id) || by_id.insert(id.to_string(),item).is_some() {return Err("DUPLICATE_OR_INVALID_ITEM_ID".into());}
    }
    let(mut records,mut losses,mut keys)=(Vec::new(),Vec::new(),BTreeMap::new());
    for id in &ids {
        let source=by_id.get(id).ok_or("SELECTED_ITEM_NOT_FOUND")?;
        let mut item=normalize::item(source,id,&mut losses)?;
        if let Some(article)=article_numbers.get(id) {
            normalize::text(article,512)?;
            if article.trim().is_empty(){return Err("EMPTY_ARTICLE_NUMBER".into());}
            if item.get("number").is_some_and(|n|n.as_str()!=Some(article)) {return Err("ARTICLE_NUMBER_CONFLICT".into());}
            item["number"]=json!(article);
            loss(&mut losses,id,"articleNumber","CSL_GENERIC_NUMBER_WITH_TYPED_SIDECAR");
        }
        keys.insert(id.clone(),format!("wb_{}",hash(id.as_bytes())));
        records.push(item);
    }
    let content=match request.format {
        Format::CslJson => serde_json::to_string_pretty(&records).map_err(|_|"CSL_SERIALIZE_FAILED")?+"\n",
        Format::Ris => formats::ris(&records,article_numbers,&mut losses),
        Format::Bibtex => formats::bibtex(&records,article_numbers,&keys,&mut losses),
    };
    if content.len()>8*1024*1024 {return Err("EXPORT_TOO_LARGE".into());}
    let(mime,extension)=match request.format {Format::Ris=>("application/x-research-info-systems","ris"),Format::Bibtex=>("application/x-bibtex","bib"),Format::CslJson=>("application/vnd.citationstyles.csl+json","json")};
    Ok(Output{contract_version:1,format:request.format,mime_type:mime.into(),extension:extension.into(),selected_ids:ids,duplicate_selected_ids:duplicates,export_keys:keys,losses,content_sha256:hash(content.as_bytes()),content})
}
