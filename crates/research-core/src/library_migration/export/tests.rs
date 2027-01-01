//! Pending Rust tests. Python reference assertions do not execute this module.
use super::*;
fn fixture()->Value {serde_json::from_str(include_str!("../../../../../tests/citation-fixtures.json")).unwrap()}
fn setup(format:Format)->(Request,Vec<Value>,BTreeMap<String,String>) {
    let fixture=fixture();
    let request=Request{contract_version:1,format,selected_ids:fixture["selectedIds"].as_array().unwrap().iter().map(|v|v.as_str().unwrap().to_string()).collect()};
    (request,fixture["items"].as_array().unwrap().clone(),BTreeMap::from([("S04".into(),"E0007".into())]))
}
#[test]
fn selected_order_and_duplicate_ids_are_stable() {
    let(mut request,items,articles)=setup(Format::CslJson);request.selected_ids.push("S03".into());
    let output=render(&request,&items,&articles).unwrap();
    assert_eq!(output.selected_ids,vec!["S03","S01","S04","S02","S10"]);
    assert_eq!(output.duplicate_selected_ids,vec!["S03"]);
    assert_eq!(serde_json::from_str::<Value>(&output.content).unwrap().as_array().unwrap().len(),5);
}
#[test]
fn csl_keeps_names_date_precision_article_and_unicode_title() {
    let(request,items,articles)=setup(Format::CslJson);let output=render(&request,&items,&articles).unwrap();
    let parsed:Value=serde_json::from_str(&output.content).unwrap();
    assert_eq!(parsed[1]["author"],items[0]["author"]);
    assert_eq!(parsed[1]["issued"]["date-parts"],json!([[2024,5]]));
    assert_eq!(parsed[2]["number"],"E0007");assert!(parsed[2].get("page").is_none());
    assert_eq!(parsed[4]["title"],items[9]["title"]);
}
#[test]
fn ris_does_not_invent_pages_and_preserves_doi_and_authors() {
    let(request,items,articles)=setup(Format::Ris);let output=render(&request,&items,&articles).unwrap();
    let s04=output.content.split("TY  - JOUR\n").find(|s|s.contains("ID  - S04\n")).unwrap();
    assert!(s04.contains("C7  - E0007\n"));assert!(!s04.contains("SP  -"));
    assert!(s04.contains("DO  - 10.0000/workbench.fixture.not-real\n"));
    assert!(output.content.contains("AU  - 欧阳, 例一\nAU  - 司马, 样二\nAU  - 合成研究中心,\n"));
}
#[test]
fn bibtex_special_characters_are_literal_data() {
    assert_eq!(formats::bib_escape("&{}%_#$"),"\\&\\{\\}\\%\\_\\#\\$");
    assert_eq!(formats::bib_escape("\\write18"),"{\\textbackslash{}}write18");
    let(request,items,articles)=setup(Format::Bibtex);let output=render(&request,&items,&articles).unwrap();
    assert_eq!(output.content.matches("@article{").count(),5);
    assert!(output.content.contains("eid = {E0007}"));
}
#[test]
fn privacy_values_are_omitted_from_content_and_report() {
    let(mut request,mut items,articles)=setup(Format::CslJson);request.selected_ids=vec!["S01".into()];
    items[0]["notes"]=json!("SECRET_NOTE");items[0]["filePath"]=json!("SECRET_PATH");
    items[0]["URL"]=json!("https://example.invalid/x?token=SECRET_URL");
    let output=render(&request,&items,&articles).unwrap();
    let serialized=serde_json::to_string(&output).unwrap();assert!(!serialized.contains("SECRET_"));
    assert!(!output.losses.is_empty());
}
#[test]
fn conflicts_invalid_date_and_unknown_selection_are_rejected() {
    let(mut request,mut items,mut articles)=setup(Format::Ris);
    articles.insert("S04".into(),"other".into());assert!(render(&request,&items,&articles).is_err());
    articles.clear();items[0]["issued"]=json!({"date-parts":[[2023,2,29]]});assert!(render(&request,&items,&articles).is_err());
    request.selected_ids=vec!["missing".into()];assert!(render(&request,&items,&articles).is_err());
}
#[test]
fn repeat_export_does_not_mutate_input_or_invent_locator_pages() {
    let(request,items,articles)=setup(Format::Ris);let before=items.clone();
    let first=render(&request,&items,&articles).unwrap();let second=render(&request,&items,&articles).unwrap();
    assert_eq!(first.content,second.content);assert_eq!(items,before);assert_eq!(items[0]["page"],"11-19");
}
#[test]
fn a_metadata_adapter_keeps_typed_creators_and_separates_article_number() {
    let mut losses=Vec::new();
    let(item,article)=adapter::convert(&json!({"id":"local-1","itemType":"journalArticle","title":"Title","authors":[{"lastName":"欧阳","firstName":"例一"},{"literal":"Synthetic Lab"}],"date":"2025-03","articleNumber":"E1","summary":"SECRET"}),"local-1",&mut losses).unwrap();
    assert_eq!(item["author"][0]["family"],"欧阳");assert_eq!(item["issued"]["date-parts"],json!([[2025,3]]));
    assert_eq!(article.as_deref(),Some("E1"));assert!(item.get("summary").is_none());assert!(!losses.is_empty());
}
#[test]
fn save_helper_refuses_existing_directory_without_writing() {
    let(request,items,articles)=setup(Format::Ris);let output=render(&request,&items,&articles).unwrap();
    // Existing directory: no file can be created and no product directory is changed.
    assert!(files::write_new_bundle(std::path::Path::new(env!("CARGO_MANIFEST_DIR")),&output).is_err());
}
