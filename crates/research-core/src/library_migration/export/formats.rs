use super::{loss,Format,Loss};
use serde_json::Value;
use std::collections::BTreeMap;

fn scalar<'a>(item:&'a Value,key:&str)->&'a str {item[key].as_str().unwrap_or("")}
fn single_line(value:&str,id:&str,field:&str,losses:&mut Vec<Loss>)->String {
    let flat=value.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat!=value {loss(losses,id,field,"WHITESPACE_NORMALIZED");}
    flat
}
pub(super) fn bib_escape(value:&str)->String {
    let mut output=String::new();
    for ch in value.chars() {
        match ch {
            '\\'=>output.push_str("{\\textbackslash{}}"),
            '{'=>output.push_str("\\{"),'}'=>output.push_str("\\}"),
            '&'|'%'|'#'|'_'|'$'=>{output.push('\\');output.push(ch);},
            '~'=>output.push_str("{\\textasciitilde{}}"),
            '^'=>output.push_str("{\\textasciicircum{}}"),
            _=>output.push(ch),
        }
    }
    output
}
fn creator(person:&Value,format:Format,id:&str,role:&str,losses:&mut Vec<Loss>)->String {
    if let Some(literal)=person["literal"].as_str() {
        let name=single_line(literal,id,role,losses);
        return if format==Format::Bibtex {format!("{{{}}}",bib_escape(&name))} else {
            loss(losses,id,role,"RIS_CORPORATE_AUTHOR_TRAILING_COMMA_INTEROP_UNVERIFIED");format!("{name},")
        };
    }
    let mut family=Vec::new();
    for field in ["non-dropping-particle","dropping-particle","family"] {
        if let Some(value)=person[field].as_str() {family.push(single_line(value,id,role,losses));}
    }
    let family=family.join(" ");
    let given=single_line(scalar(person,"given"),id,role,losses);
    let suffix=single_line(scalar(person,"suffix"),id,role,losses);
    if format==Format::Bibtex {
        if person.get("non-dropping-particle").is_some() || person.get("dropping-particle").is_some() || person.get("comma-suffix").is_some() {loss(losses,id,role,"NAME_PARTICLE_OR_SUFFIX_SEMANTICS_FLATTENED");}
        let mut parts=vec![format!("{{{}}}",bib_escape(&family))];
        if !suffix.is_empty(){parts.push(format!("{{{}}}",bib_escape(&suffix)));}
        if !given.is_empty(){parts.push(format!("{{{}}}",bib_escape(&given)));}
        parts.join(", ")
    } else {
        loss(losses,id,role,"RIS_TYPED_PERSON_NAME_FLATTENED");
        [family,given,suffix].into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(", ")
    }
}
fn simple_date(item:&Value,field:&str,id:&str,losses:&mut Vec<Loss>)->Option<Vec<u64>> {
    let value=item.get(field)?;
    if value.get("literal").is_some() || value.get("circa").is_some() || value.get("season").is_some() || value["date-parts"].as_array()?.len()!=1 {
        loss(losses,id,field,"DATE_RANGE_LITERAL_OR_QUALIFIER_UNSUPPORTED");return None;
    }
    Some(value["date-parts"][0].as_array()?.iter().map(|n|n.as_u64().unwrap()).collect())
}
fn date_text(parts:&[u64])->String {
    parts.iter().enumerate().map(|(i,n)|if i==0{format!("{n:04}")}else{format!("{n:02}")}).collect::<Vec<_>>().join("/")
}
fn ris_line(out:&mut String,tag:&str,value:&str,id:&str,field:&str,losses:&mut Vec<Loss>) {
    out.push_str(&format!("{tag}  - {}\n",single_line(value,id,field,losses)));
}
pub(super) fn ris(items:&[Value],articles:&BTreeMap<String,String>,losses:&mut Vec<Loss>)->String {
    let mut out=String::new();
    for item in items {
        let id=scalar(item,"id");
        let kind=match scalar(item,"type") {"article-journal"=>"JOUR","paper-conference"=>"CONF","chapter"=>"CHAP","book"=>"BOOK","report"=>"RPRT","thesis"=>"THES","webpage"=>"ELEC","dataset"=>"DATA",_=>"GEN"};
        ris_line(&mut out,"TY",kind,id,"type",losses);
        ris_line(&mut out,"ID",id,id,"id",losses);
        for(role,tag) in [("author","AU"),("editor","ED")] {
            for person in item[role].as_array().into_iter().flatten() {
                let name=creator(person,Format::Ris,id,role,losses);
                ris_line(&mut out,tag,&name,id,role,losses);
            }
        }
        for(field,tag) in [("title","TI"),("container-title","T2"),("volume","VL"),("issue","IS"),("publisher","PB"),("publisher-place","CY"),("DOI","DO"),("URL","UR"),("language","LA")] {
            if item.get(field).is_some(){ris_line(&mut out,tag,scalar(item,field),id,field,losses);}
        }
        if let Some(parts)=simple_date(item,"issued",id,losses) {
            ris_line(&mut out,"PY",&parts[0].to_string(),id,"issued",losses);
            if parts.len()>1 {ris_line(&mut out,"DA",&date_text(&parts),id,"issued",losses);loss(losses,id,"issued","RIS_PARTIAL_DATE_INTEROP_UNVERIFIED");}
        }
        if let Some(parts)=simple_date(item,"accessed",id,losses) {ris_line(&mut out,"Y2",&date_text(&parts),id,"accessed",losses);loss(losses,id,"accessed","RIS_ACCESS_DATE_INTEROP_UNVERIFIED");}
        if let Some(page)=item["page"].as_str() {
            match page.split_once('-') {
                Some((first,last)) if first.parse::<u64>().is_ok() && last.parse::<u64>().is_ok()=>{ris_line(&mut out,"SP",first,id,"page",losses);ris_line(&mut out,"EP",last,id,"page",losses);},
                _=>{ris_line(&mut out,"SP",page,id,"page",losses);if page.contains(['-','–',',']){loss(losses,id,"page","RIS_PAGE_RANGE_PRESERVED_IN_SINGLE_SP");}},
            }
        }
        if let Some(article)=articles.get(id){ris_line(&mut out,"C7",article,id,"articleNumber",losses);loss(losses,id,"articleNumber","RIS_C7_INTEROP_UNVERIFIED");}
        else if item.get("number").is_some(){loss(losses,id,"number","GENERIC_NUMBER_NOT_ASSUMED_ARTICLE_OR_ISSUE");}
        for field in ["ISBN","ISSN"] {if item.get(field).is_some(){ris_line(&mut out,"SN",scalar(item,field),id,field,losses);loss(losses,id,field,"RIS_SN_IDENTIFIER_KIND_NOT_EXPLICIT");}}
        if item.get("version").is_some(){loss(losses,id,"version","UNSUPPORTED_IN_RIS_SUBSET");}
        out.push_str("ER  - \n\n");
    }
    out
}
pub(super) fn bibtex(items:&[Value],articles:&BTreeMap<String,String>,keys:&BTreeMap<String,String>,losses:&mut Vec<Loss>)->String {
    let mut out=String::new();
    for item in items {
        let id=scalar(item,"id");let kind=scalar(item,"type");
        let entry=match kind {"article-journal"=>"article","paper-conference"=>"inproceedings","chapter"=>"incollection","book"=>"book","report"=>"techreport",_=>"misc"};
        if entry=="misc" {loss(losses,id,"type","BIBTEX_TYPE_MAPPED_TO_MISC");}
        out.push_str(&format!("@{entry}{{{},\n",keys[id]));
        let mut fields=Vec::<(String,String)>::new();
        for role in ["author","editor"] {
            let names=item[role].as_array().into_iter().flatten().map(|p|creator(p,Format::Bibtex,id,role,losses)).collect::<Vec<_>>();
            if !names.is_empty(){fields.push((role.into(),names.join(" and ")));}
        }
        let container=if kind=="article-journal"{"journal"}else if matches!(kind,"chapter"|"paper-conference"){"booktitle"}else{"howpublished"};
        for(field,bib) in [("title","title"),("container-title",container),("volume","volume"),("issue","number"),("page","pages"),("publisher","publisher"),("publisher-place","address"),("DOI","doi"),("URL","url"),("language","language"),("ISBN","isbn"),("ISSN","issn")] {
            if item.get(field).is_some(){fields.push((bib.into(),bib_escape(&single_line(scalar(item,field),id,field,losses))));if matches!(field,"DOI"|"URL"|"language"|"ISBN"|"ISSN"){loss(losses,id,field,"BIBTEX_FIELD_EXTENSION_INTEROP_UNVERIFIED");}}
        }
        if let Some(parts)=simple_date(item,"issued",id,losses) {
            fields.push(("year".into(),parts[0].to_string()));
            if parts.len()>1 {fields.push(("month".into(),format!("{:02}",parts[1])));}
            if parts.len()>2 {loss(losses,id,"issued.day","UNSUPPORTED_IN_CLASSIC_BIBTEX");}
        }
        if item.get("accessed").is_some(){loss(losses,id,"accessed","UNSUPPORTED_IN_CLASSIC_BIBTEX");}
        if item.get("version").is_some(){loss(losses,id,"version","UNSUPPORTED_IN_CLASSIC_BIBTEX");}
        if let Some(article)=articles.get(id){fields.push(("eid".into(),bib_escape(&single_line(article,id,"articleNumber",losses))));loss(losses,id,"articleNumber","BIBTEX_EID_EXTENSION_INTEROP_UNVERIFIED");}
        else if item.get("number").is_some(){loss(losses,id,"number","GENERIC_NUMBER_NOT_ASSUMED_ARTICLE_OR_ISSUE");}
        for(key,value) in fields {out.push_str(&format!("  {key} = {{{value}}},\n"));}
        out.push_str("}\n\n");
    }
    out
}
