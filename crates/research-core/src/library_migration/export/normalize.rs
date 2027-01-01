use super::{loss,Loss};
use crate::CoreResult;
use serde_json::{json,Map,Value};

pub(super) const FIELDS:&[&str]=&["id","type","title","author","editor","issued","accessed","container-title","volume","issue","page","publisher","publisher-place","DOI","URL","language","version","ISBN","ISSN","number"];

pub(super) fn text(value:&str,max:usize)->CoreResult<()> {
    if value.len()>max || value.chars().any(|c|c.is_control() && !matches!(c,'\n'|'\r'|'\t')) {return Err("INVALID_OR_OVERSIZED_TEXT".into());}
    Ok(())
}

fn date(value:&Value)->CoreResult<Value> {
    let obj=value.as_object().ok_or("INVALID_DATE")?;
    if obj.keys().any(|k|!matches!(k.as_str(),"date-parts"|"literal"|"circa"|"season")) {return Err("UNSUPPORTED_DATE_FIELD".into());}
    if let Some(literal)=obj.get("literal") {
        if obj.contains_key("date-parts") {return Err("AMBIGUOUS_DATE".into());}
        text(literal.as_str().ok_or("INVALID_DATE_LITERAL")?,1024)?;
    } else {
        let parts=obj.get("date-parts").and_then(Value::as_array).ok_or("INVALID_DATE")?;
        if parts.is_empty() || parts.len()>2 {return Err("INVALID_DATE_RANGE".into());}
        for part in parts {
            let array=part.as_array().ok_or("INVALID_DATE_PARTS")?;
            if array.is_empty() || array.len()>3 {return Err("INVALID_DATE_PRECISION".into());}
            let numbers=array.iter().map(|n|n.as_u64().ok_or("INVALID_DATE_PART")).collect::<Result<Vec<_>,_>>()?;
            let y=numbers[0];
            if !(1..=9999).contains(&y) {return Err("INVALID_DATE_YEAR".into());}
            if numbers.len()>1 && !(1..=12).contains(&numbers[1]) {return Err("INVALID_DATE_MONTH".into());}
            if numbers.len()==3 {
                let leap=y%4==0 && (y%100!=0 || y%400==0);
                let days=match numbers[1] {2=>if leap{29}else{28},4|6|9|11=>30,_=>31};
                if numbers[2]<1 || numbers[2]>days {return Err("INVALID_DATE_DAY".into());}
            }
        }
        if parts.len()==2 {
            let left=parts[0].as_array().unwrap(); let right=parts[1].as_array().unwrap();
            if left.len()!=right.len() {return Err("MIXED_DATE_RANGE_PRECISION".into());}
            let left=left.iter().map(|n|n.as_u64().unwrap()).collect::<Vec<_>>();
            let right=right.iter().map(|n|n.as_u64().unwrap()).collect::<Vec<_>>();
            if left>right {return Err("DATE_RANGE_REVERSED".into());}
        }
    }
    if obj.get("circa").is_some_and(|n|!n.is_boolean()) || obj.get("season").is_some_and(|n|!n.as_u64().is_some_and(|v|(1..=4).contains(&v))) {return Err("INVALID_DATE_QUALIFIER".into());}
    Ok(value.clone())
}

pub(super) fn safe_url(value:&str)->bool {
    let Ok(url)=url::Url::parse(value) else{return false;};
    if !matches!(url.scheme(),"http"|"https") || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {return false;}
    let Some(host)=url.host_str() else{return false;};
    let lower=host.to_ascii_lowercase();
    if lower=="localhost" || lower.ends_with(".local") || lower.ends_with(".internal") {return false;}
    match host.trim_matches(['[',']']).parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => !(ip.is_private()||ip.is_loopback()||ip.is_link_local()||ip.is_unspecified()||ip.is_broadcast()),
        Ok(std::net::IpAddr::V6(ip)) => !(ip.is_loopback()||ip.is_unspecified()||(ip.segments()[0]&0xfe00)==0xfc00||(ip.segments()[0]&0xffc0)==0xfe80||ip.to_ipv4_mapped().is_some()),
        Err(_) => true,
    }
}

pub(super) fn item(value:&Value,id:&str,losses:&mut Vec<Loss>)->CoreResult<Value> {
    let object=value.as_object().ok_or("INVALID_CSL_ITEM")?;
    if value.to_string().len()>128*1024 {return Err("ITEM_TOO_LARGE".into());}
    let mut result=Map::new();
    for(key,value) in object {
        if !FIELDS.contains(&key.as_str()) {
            // Do not echo private values or attacker-controlled field names into reports.
            loss(losses,id,"unmapped-field","OMITTED_OUTSIDE_BIBLIOGRAPHIC_ALLOWLIST"); continue;
        }
        let normalized=match key.as_str() {
            "author"|"editor" => {
                let people=value.as_array().ok_or("INVALID_CREATORS")?;
                if people.len()>512 {return Err("TOO_MANY_CREATORS".into());}
                let mut out=Vec::new();
                for person in people {
                    let person=person.as_object().ok_or("UNTYPED_CREATOR_REQUIRES_ADAPTER")?;
                    let literal=person.contains_key("literal");
                    if literal && ["family","given","non-dropping-particle","dropping-particle","suffix"].iter().any(|k|person.contains_key(*k)) {return Err("AMBIGUOUS_CREATOR".into());}
                    if !literal && !person.contains_key("family") {return Err("CREATOR_MISSING_FAMILY_OR_LITERAL".into());}
                    let mut clean=Map::new();
                    for(k,v) in person {
                        if matches!(k.as_str(),"family"|"given"|"literal"|"non-dropping-particle"|"dropping-particle"|"suffix") {
                            let name=v.as_str().ok_or("INVALID_CREATOR_VALUE")?; text(name,2048)?;
                            if name.trim().is_empty() {return Err("EMPTY_CREATOR_VALUE".into());}
                            clean.insert(k.clone(),json!(name));
                        } else if k=="comma-suffix" && v.is_boolean() {clean.insert(k.clone(),v.clone());}
                        else {loss(losses,id,key,"CREATOR_FIELD_OMITTED");}
                    }
                    out.push(Value::Object(clean));
                }
                json!(out)
            },
            "issued"|"accessed" => date(value)?,
            _ => {
                let scalar=value.as_str().ok_or("BIBLIOGRAPHIC_FIELD_MUST_BE_STRING")?;
                text(scalar,if key=="title"{16384}else{8192})?;
                if key=="DOI" && scalar.chars().any(char::is_whitespace){return Err("INVALID_DOI_WHITESPACE".into());}
                if key=="URL" && !safe_url(scalar) {loss(losses,id,"URL","UNSAFE_OR_POTENTIALLY_PRIVATE_URL_OMITTED");continue;}
                json!(scalar)
            },
        };
        result.insert(key.clone(),normalized);
    }
    if result.get("title").and_then(Value::as_str).map(|s|s.trim().is_empty()).unwrap_or(true) {return Err("TITLE_REQUIRED".into());}
    let kind=result.get("type").and_then(Value::as_str).ok_or("TYPE_REQUIRED")?;
    if !["article-journal","article","paper-conference","chapter","book","report","thesis","webpage","dataset"].contains(&kind) {return Err("UNSUPPORTED_CSL_TYPE".into());}
    Ok(Value::Object(result))
}
