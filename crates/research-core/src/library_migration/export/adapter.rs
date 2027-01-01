//! Exact-ID A-library snapshot -> typed bibliographic CSL subset.
use super::{loss,render,selection,Loss,Output,Request};
use crate::{err,Core,CoreResult};
use rusqlite::{named_params,OptionalExtension};
use serde_json::{json,Value};
use std::collections::BTreeMap;

pub(super) fn convert(metadata:&Value,id:&str,losses:&mut Vec<Loss>)->CoreResult<(Value,Option<String>)> {
    if metadata["id"].as_str()!=Some(id){return Err("PAPER_IDENTITY_MISMATCH".into());}
    let mut item=json!({"id":id});
    let kind=match metadata["itemType"].as_str().or_else(||metadata["type"].as_str()) {
        Some("journalArticle"|"article-journal")=>"article-journal",Some("conferencePaper"|"paper-conference")=>"paper-conference",Some("bookSection"|"chapter")=>"chapter",Some("book")=>"book",Some("report")=>"report",Some("thesis")=>"thesis",Some("webpage")=>"webpage",Some("dataset")=>"dataset",Some("article")=>"article",_=>{loss(losses,id,"type","TYPE_MISSING_OR_UNSUPPORTED_USING_GENERIC_ARTICLE");"article"},
    };
    item["type"]=json!(kind);
    let mappings=[("title","title"),("doi","DOI"),("DOI","DOI"),("venue","container-title"),("container-title","container-title"),("volume","volume"),("issue","issue"),("pages","page"),("page","page"),("publisher","publisher"),("publisherPlace","publisher-place"),("publisher-place","publisher-place"),("url","URL"),("URL","URL"),("language","language"),("version","version"),("issn","ISSN"),("ISSN","ISSN"),("isbn","ISBN"),("ISBN","ISBN")];
    for(from,to) in mappings {
        if let Some(value)=metadata.get(from) {
            if item.get(to).is_some_and(|old|old!=value){return Err("METADATA_ALIAS_CONFLICT".into());}
            item[to]=value.clone();
        }
    }
    for(from,to) in [("authors","author"),("author","author"),("editors","editor"),("editor","editor")] {
        if let Some(people)=metadata.get(from) {
            if item.get(to).is_some(){return Err("CREATOR_ALIAS_CONFLICT".into());}
            let people=people.as_array().ok_or("INVALID_CREATORS")?;
            let mut converted=Vec::new();
            for person in people {
                if let Some(name)=person.as_str(){converted.push(json!({"literal":name}));loss(losses,id,to,"UNTYPED_CREATOR_AS_LITERAL_NO_NAME_GUESSING");}
                else if person.get("family").is_some()||person.get("literal").is_some(){converted.push(person.clone());}
                else if let Some(last)=person["lastName"].as_str(){
                    let mut name=json!({"family":last});
                    if let Some(first)=person["firstName"].as_str().filter(|s|!s.is_empty()){name["given"]=json!(first);}
                    converted.push(name);
                }else if let Some(name)=person["name"].as_str(){converted.push(json!({"literal":name}));loss(losses,id,to,"UNTYPED_CREATOR_AS_LITERAL_NO_NAME_GUESSING");}
                else{return Err("CREATOR_REQUIRES_TYPED_ADAPTER".into());}
            }
            item[to]=json!(converted);
        }
    }
    if let Some(issued)=metadata.get("issued"){item["issued"]=issued.clone();}
    else {
        let mut parts=None;
        if let Some(date)=metadata["date"].as_str() {
            let tokens=date.split('-').collect::<Vec<_>>();
            if (1..=3).contains(&tokens.len()) && tokens[0].len()==4 && tokens.iter().skip(1).all(|s|s.len()==2) && tokens.iter().all(|s|s.bytes().all(|b|b.is_ascii_digit())) {
                parts=Some(tokens.iter().map(|s|s.parse::<u64>().map_err(|_|"INVALID_DATE")).collect::<Result<Vec<_>,_>>()?);
            }else{loss(losses,id,"date","UNPARSED_DATE_OMITTED");}
        }
        if parts.is_none(){
            if let Some(year)=metadata.get("year") {
                let year=year.as_u64().or_else(||year.as_str().and_then(|s|s.parse().ok())).ok_or("INVALID_YEAR")?;
                parts=Some(vec![year]);
            }
        }
        if let Some(parts)=parts{item["issued"]=json!({"date-parts":[parts]});}
    }
    if let Some(accessed)=metadata.get("accessed"){item["accessed"]=accessed.clone();}
    let article=metadata.get("articleNumber").map(|v|v.as_str().map(str::to_string).ok_or("INVALID_ARTICLE_NUMBER")).transpose()?;
    if let Some(number)=metadata.get("number"){item["number"]=number.clone();}
    let consumed=["id","key","source","itemType","type","authors","author","editors","editor","issued","date","year","accessed","articleNumber","number"];
    if let Some(object)=metadata.as_object(){
        for key in object.keys(){
            if !consumed.contains(&key.as_str()) && !mappings.iter().any(|(from,_)|*from==key.as_str()){loss(losses,id,"unmapped-field","OMITTED_OUTSIDE_BIBLIOGRAPHIC_ALLOWLIST");}
        }
    }
    Ok((item,article))
}

impl Core {
    pub(crate) fn library_migration_ops(&self,op:&str,args:&Value)->Option<CoreResult<Value>> {
        if op!="localLibrary.export.preview"{return None;}
        Some((||{
            let request:Request=serde_json::from_value(args.clone()).map_err(|_|"INVALID_EXPORT_REQUEST")?;
            let(ids,_)=selection(&request)?;
            let(mut items,mut articles,mut losses)=(Vec::new(),BTreeMap::new(),Vec::new());
            {
                let mut db=self.db.lock().map_err(|_|"SQLite lock unavailable")?;
                let tx=db.transaction().map_err(|e|err("EXPORT_SNAPSHOT",e))?;
                let mut total_bytes=0usize;
                for id in ids {
                    let raw: String=tx.query_row("SELECT p.metadata FROM library_records r JOIN papers p ON p.id=r.paper_id WHERE r.paper_id=:paper_id",named_params!{":paper_id":id},|r|r.get(0)).optional().map_err(|e|err("EXPORT_READ",e))?.ok_or("SELECTED_LOCAL_ITEM_NOT_FOUND")?;
                    total_bytes=total_bytes.checked_add(raw.len()).ok_or("EXPORT_INPUT_TOO_LARGE")?;
                    if total_bytes>8*1024*1024{return Err("EXPORT_INPUT_TOO_LARGE".into());}
                    let metadata:Value=serde_json::from_str(&raw).map_err(|_|"INVALID_STORED_METADATA")?;
                    let(item,article)=convert(&metadata,&id,&mut losses)?;
                    items.push(item);if let Some(article)=article{articles.insert(id,article);}
                }
                tx.commit().map_err(|e|err("EXPORT_SNAPSHOT",e))?;
            }
            let mut output:Output=render(&request,&items,&articles)?;
            output.losses.splice(0..0,losses);
            serde_json::to_value(output).map_err(|_|"EXPORT_SERIALIZATION_FAILED".into())
        })())
    }
}
