//! Only the committed-source adapter can supply the initial URL. Redirects are manual.
use super::{files::MAX_PDF, CoreResult};
use reqwest::header::{HeaderMap, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, LOCATION, TRANSFER_ENCODING};
use sha2::{Digest, Sha256};
use std::{io::Write, net::{IpAddr, SocketAddr}, time::{Duration, Instant}};
use url::Url;

const MAX_HOPS: usize = 3;
const TIME: Duration = Duration::from_secs(30);
const TIMEOUT: &str = "获取 PDF 超时，请重新核对来源";

fn clean(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 2048 && !raw.starts_with("//")
        && raw.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'%' | b'\\' | b'?' | b'#'))
        && !raw.split('/').any(|part| matches!(part, "." | ".."))
}

pub(super) fn approved_url(raw: &str, page: &Url) -> CoreResult<Url> {
    if !clean(raw) { return Err("PDF 地址含不支持的字符或路径".into()); }
    let url = Url::parse(raw).map_err(|_| "PDF 地址无效")?;
    let host = url.domain().ok_or("只接受完整的 HTTPS 域名")?;
    let valid_host = host.contains('.') && host.len() <= 253 && host.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    if !valid_host || url.scheme() != "https" || url.port().is_some() || url.origin() != page.origin()
        || !url.username().is_empty() || url.password().is_some() || url.as_str() != raw
        || !url.path().to_ascii_lowercase().ends_with(".pdf") || url.path().starts_with("//") {
        return Err("仅允许原网页同源的标准 HTTPS PDF 地址".into());
    }
    Ok(url)
}

pub(super) fn from_meta(page: &Url, raw: &str) -> CoreResult<Url> { redirect(page,raw) }

fn redirect(current: &Url, raw: &str) -> CoreResult<Url> {
    if !clean(raw) { return Err("拒绝不安全的 PDF 跳转".into()); }
    if raw.starts_with("https://") { return approved_url(raw, current); }
    if raw.contains(':') { return Err("跳转协议或路径不受支持".into()); }
    let next = current.join(raw).map_err(|_| "跳转地址无效")?;
    approved_url(next.as_str(), current)
}

// Match the pinned PDF policy. Reject mixed answers, including any IPv6 result.
fn public(addr: SocketAddr) -> bool {
    let IpAddr::V4(ip) = addr.ip() else { return false; };
    let [a,b,c,_] = ip.octets();
    addr.port() == 443 && !matches!((a,b,c),
        (0 | 10 | 127 | 224..=255, _, _) | (100, 64..=127, _) | (169,254,_) |
        (172,16..=31,_) | (192,168,_) | (192,0,0 | 2) | (192,88,99) |
        (198,18 | 19,_) | (198,51,100) | (203,0,113))
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> CoreResult<Option<&'a str>> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let first = values.next().map(|v| v.to_str()).transpose().map_err(|_| "响应头编码无效")?;
    if values.next().is_some() { return Err("响应头重复".into()); }
    Ok(first)
}

fn size(headers: &HeaderMap) -> CoreResult<Option<u64>> {
    let mime = single(headers, CONTENT_TYPE.as_str())?.unwrap_or("").split(';').next().unwrap_or("").trim();
    if !mime.eq_ignore_ascii_case("application/pdf") ||
        !single(headers, CONTENT_ENCODING.as_str())?.unwrap_or("identity").eq_ignore_ascii_case("identity") {
        return Err("服务器未返回未压缩的 PDF".into());
    }
    let declared = single(headers, CONTENT_LENGTH.as_str())?;
    if let Some(te) = single(headers, TRANSFER_ENCODING.as_str())? {
        if declared.is_some() || !te.eq_ignore_ascii_case("chunked") { return Err("响应长度有歧义".into()); }
    }
    let Some(raw) = declared else { return Ok(None); };
    if !raw.bytes().all(|b| b.is_ascii_digit()) { return Err("PDF 长度无效".into()); }
    let length = raw.parse::<u64>().map_err(|_| "PDF 长度无效")?;
    if !(1..=MAX_PDF).contains(&length) { return Err("PDF 大小超出限制".into()); }
    Ok(Some(length))
}

trait Body {
    async fn next(&mut self) -> CoreResult<Option<Vec<u8>>>;
}
struct Reply<B> {
    peer: Option<SocketAddr>, status: u16, headers: HeaderMap, body: B,
}
trait Transport {
    type Stream: Body;
    async fn resolve(&mut self, host: &str) -> CoreResult<Vec<SocketAddr>>;
    async fn get(&mut self, url: &Url, pin: SocketAddr, remaining: Duration) -> CoreResult<Reply<Self::Stream>>;
}
struct Direct;
impl Body for reqwest::Response {
    async fn next(&mut self) -> CoreResult<Option<Vec<u8>>> {
        self.chunk().await.map(|chunk| chunk.map(|b| b.to_vec())).map_err(|_| "PDF 数据流中断".into())
    }
}
impl Transport for Direct {
    type Stream = reqwest::Response;
    async fn resolve(&mut self, host: &str) -> CoreResult<Vec<SocketAddr>> {
        // Absolute name prevents a local DNS search suffix from changing the target.
        let absolute = format!("{host}.");
        let ips = tokio::net::lookup_host((absolute.as_str(), 443)).await.map_err(|_| "无法核验来源域名")?;
        Ok(ips.take(9).collect())
    }
    async fn get(&mut self, url: &Url, pin: SocketAddr, remaining: Duration) -> CoreResult<Reply<Self::Stream>> {
        let host = url.domain().ok_or("缺少 HTTPS 域名")?;
        // A fresh client per hop keeps TLS verification on the original hostname while pinning the socket.
        let client = reqwest::Client::builder().use_rustls_tls().https_only(true).no_proxy()
            .redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never()).referer(false)
            .no_gzip().no_brotli().no_deflate().no_zstd().http1_only()
            .timeout(remaining).connect_timeout(remaining.min(Duration::from_secs(8))).resolve(host,pin)
            .build().map_err(|_| "无法建立受限 HTTPS 客户端")?;
        let response = client.get(url.clone()).header("Accept", "application/pdf").header("Accept-Encoding", "identity")
            .send().await.map_err(|_| "HTTPS 连接或证书核验失败")?;
        if response.url() != url { return Err("目标地址发生变化".into()); }
        Ok(Reply { peer: response.remote_addr(), status: response.status().as_u16(),
            headers: response.headers().clone(), body: response })
    }
}

pub(super) struct Download {
    pub sha: String, pub bytes: u64, pub final_url: Url, pub redirects: usize,
}
fn remaining(deadline: Instant) -> CoreResult<Duration> {
    deadline.checked_duration_since(Instant::now()).filter(|t| !t.is_zero()).ok_or_else(|| TIMEOUT.into())
}
async fn transfer<T: Transport>(transport: &mut T, start: &Url, dest: &mut impl Write, deadline: Instant) -> CoreResult<Download> {
    let mut url = approved_url(start.as_str(), start)?;
    for redirects in 0..=MAX_HOPS {
        remaining(deadline)?;
        let ips = transport.resolve(url.domain().ok_or("缺少域名")?).await?;
        if ips.is_empty() || ips.len() > 8 || !ips.iter().copied().all(public) { return Err("DNS 未返回可核验的公网 IPv4 地址".into()); }
        let pin = ips[0];
        let mut reply = transport.get(&url, pin, remaining(deadline)?).await?;
        remaining(deadline)?;
        if reply.peer != Some(pin) { return Err("实际连接地址与本次核准的地址不符".into()); }
        match reply.status {
            301 | 302 | 303 | 307 | 308 => {
                if redirects == MAX_HOPS { return Err("PDF 跳转超过 3 次".into()); }
                let location = single(&reply.headers, LOCATION.as_str())?.ok_or("缺少跳转地址")?;
                url = redirect(&url, location)?;
                continue;
            }
            200 => (),
            401 | 403 => return Err("来源要求授权，已停止获取".into()),
            429 => return Err("来源限制访问频率，已停止获取".into()),
            _ => return Err("来源未返回完整 PDF".into()),
        }
        let expected = size(&reply.headers)?;
        let mut bytes = 0u64;
        let mut digest = Sha256::new();
        let mut head = Vec::new();
        while let Some(chunk) = reply.body.next().await? {
            remaining(deadline)?;
            bytes = bytes.checked_add(chunk.len() as u64).ok_or("大小溢出")?;
            if bytes > MAX_PDF || expected.is_some_and(|n| bytes > n) { return Err("PDF 流超过批准大小".into()); }
            head.extend_from_slice(&chunk[..chunk.len().min(9 - head.len())]);
            digest.update(&chunk);
            dest.write_all(&chunk).map_err(|_| "无法写入 PDF 暂存区")?;
        }
        remaining(deadline)?;
        if expected.is_some_and(|n| n != bytes) { return Err("PDF 长度与声明不一致".into()); }
        if head.len() < 9 || !head.starts_with(b"%PDF-") || !matches!(head[8], b'\n' | b'\r') ||
            !((&head[5..7] == b"1." && matches!(head[7], b'0'..=b'7')) || &head[5..8] == b"2.0") {
            return Err("PDF 文件头或版本无效".into());
        }
        return Ok(Download { sha: format!("{:x}",digest.finalize()), bytes, final_url:url, redirects });
    }
    Err("未获取 PDF".into())
}

pub(super) fn fetch(url: &Url, dest: &mut impl Write, lifetime: Duration) -> CoreResult<Download> {
    let deadline = Instant::now() + TIME.min(lifetime);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| "网络运行时不可用")?;
    let result = runtime.block_on(async {
        tokio::time::timeout(remaining(deadline)?, transfer(&mut Direct, url, dest, deadline))
            .await.map_err(|_| TIMEOUT)?
    });
    runtime.shutdown_background();
    result
}

#[cfg(test)]
mod tests;
