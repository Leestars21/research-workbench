use super::*;
use reqwest::header::HeaderValue;
use std::collections::VecDeque;

struct Chunks(VecDeque<Vec<u8>>);
impl Body for Chunks {
    async fn next(&mut self) -> CoreResult<Option<Vec<u8>>> { Ok(self.0.pop_front()) }
}
struct Fake {
    dns: VecDeque<Vec<SocketAddr>>, replies: VecDeque<Reply<Chunks>>, pins: Vec<SocketAddr>,
}
impl Transport for Fake {
    type Stream=Chunks;
    async fn resolve(&mut self, host:&str) -> CoreResult<Vec<SocketAddr>> {
        assert_eq!(host,"papers.example.org");
        Ok(self.dns.pop_front().expect("unexpected DNS lookup"))
    }
    async fn get(&mut self, _: &Url, pin:SocketAddr, _:Duration)->CoreResult<Reply<Chunks>> {
        self.pins.push(pin);
        Ok(self.replies.pop_front().expect("unexpected request"))
    }
}
fn pin()->SocketAddr { "93.184.216.34:443".parse().unwrap() }
fn response(status:u16)->Reply<Chunks> {
    let mut headers=HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    headers.insert(LOCATION, HeaderValue::from_static("/next.pdf"));
    Reply{peer:Some(pin()),status,headers,body:Chunks(VecDeque::from([b"%PDF-".to_vec(),b"1.7\n%%EOF\n".to_vec()]))}
}
fn fake(statuses:&[u16])->Fake {
    Fake{dns:statuses.iter().map(|_|vec![pin()]).collect(),replies:statuses.iter().map(|s|response(*s)).collect(),pins:vec![]}
}
fn run(fake:&mut Fake,out:&mut Vec<u8>)->CoreResult<Download>{
    let url=Url::parse("https://papers.example.org/a.pdf").unwrap();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
        .block_on(transfer(fake,&url,out,Instant::now()+TIME))
}
#[test]
fn redirect_requires_fresh_resolution_and_does_not_write_its_body(){
    let mut net=fake(&[302,200]);let mut bytes=Vec::new();
    let result=run(&mut net,&mut bytes).unwrap();
    assert_eq!(net.pins,vec![pin(),pin()]);assert!(net.dns.is_empty());
    assert_eq!(bytes,b"%PDF-1.7\n%%EOF\n");assert_eq!(result.sha,crate::hash(&bytes));
    assert_eq!(result.final_url.path(),"/next.pdf");assert_eq!(result.redirects,1);
}
#[test]
fn reject_mixed_or_nonpublic_answers_before_connect(){
    for bad in ["127.0.0.1:443","169.254.1.1:443","[::1]:443","192.0.2.1:443","10.0.0.1:443","198.18.0.1:443"] {
        let mut net=fake(&[307,200]);net.dns[1].push(bad.parse().unwrap());
        assert!(run(&mut net,&mut Vec::new()).is_err());assert_eq!(net.pins.len(),1);
    }
}
#[test]
fn require_the_exact_pinned_peer_before_body_or_redirect(){
    for peer in [None,Some("93.184.216.35:443".parse().unwrap())] {
        for status in [200,302]{
            let mut net=fake(&[status]);net.replies[0].peer=peer;let mut bytes=Vec::new();
            assert!(run(&mut net,&mut bytes).is_err());assert!(bytes.is_empty());
        }
    }
}
#[test]
fn reject_cross_origin_or_fourth_redirect(){
    for bad in ["//other.example.org/a.pdf","https://other.example.org/x.pdf","/../x.pdf","/%2e/a.pdf","/x.pdf?q=1","http://papers.example.org/a.pdf"] {
        let mut net=fake(&[301]);net.replies[0].headers.insert(LOCATION,HeaderValue::from_static(bad));
        assert!(run(&mut net,&mut Vec::new()).is_err());
    }
    let mut net=fake(&[308,307,303,302]);assert!(run(&mut net,&mut Vec::new()).is_err());assert_eq!(net.pins.len(),4);
}
#[test]
fn refuse_invalid_or_inconsistent_body_metadata(){
    for len in ["52428801","0","9","16","-1"]{
        let mut net=fake(&[200]);net.replies[0].headers.insert(CONTENT_LENGTH,HeaderValue::from_static(len));
        assert!(run(&mut net,&mut Vec::new()).is_err());
    }
    for status in [206,401,403,429,500]{assert!(run(&mut fake(&[status]),&mut Vec::new()).is_err());}
    let mut net=fake(&[200]);net.replies[0].headers.insert(CONTENT_TYPE,HeaderValue::from_static("text/html"));
    assert!(run(&mut net,&mut Vec::new()).is_err());
}
