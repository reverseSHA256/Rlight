//! SSRF guard: address rules plus a caching DNS resolver that applies them.
use ipnet::IpNet;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rustc_hash::FxHashMap;
use std::{net::{IpAddr, Ipv4Addr, SocketAddr}, sync::{Arc, Mutex}, time::{Duration, Instant}};

#[derive(Debug)]
pub struct BlockedAddr(pub String);
impl std::fmt::Display for BlockedAddr {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "address blocked by network policy: {}", self.0) }
}
impl std::error::Error for BlockedAddr {}

pub struct IpRules { pub allow_private: bool, allow: Vec<IpNet>, block: Vec<IpNet> }
impl IpRules {
    /// "10.0.0.0/8" blocks, "-10.1.0.0/16" allows; plain addresses work too.
    pub fn new(allow_private: bool, cidrs: &[String]) -> anyhow::Result<Self> {
        let (mut allow, mut block) = (vec![], vec![]);
        for c in cidrs.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
            let (list, s) = match c.strip_prefix('-') { Some(r) => (&mut allow, r), None => (&mut block, c) };
            let net = s.parse::<IpNet>().or_else(|_| s.parse::<IpAddr>().map(IpNet::from)).map_err(|_| anyhow::anyhow!("bad CIDR: {c}"))?;
            list.push(net);
        }
        Ok(Self { allow_private, allow, block })
    }
    pub fn allowed(&self, ip: IpAddr) -> bool {
        let inner = embedded_v4(ip).map(IpAddr::V4);
        let hit = |l: &[IpNet]| l.iter().any(|n| n.contains(&ip) || inner.is_some_and(|i| n.contains(&i)));
        if hit(&self.allow) { return true }
        if hit(&self.block) { return false }
        self.allow_private || !(is_private(ip) || inner.is_some_and(is_private))
    }
}

/// IPv4 address carried inside an IPv6 one (mapped, compatible, NAT64, 6to4).
fn embedded_v4(ip: IpAddr) -> Option<Ipv4Addr> {
    let IpAddr::V6(v6) = ip else { return None };
    let s = v6.segments();
    let v4 = |a: u16, b: u16| Ipv4Addr::new((a >> 8) as u8, a as u8, (b >> 8) as u8, b as u8);
    match s {
        [0, 0, 0, 0, 0, 0xffff, a, b] | [0, 0, 0, 0, 0xffff, 0, a, b] | [0x64, 0xff9b, 0, 0, 0, 0, a, b] => Some(v4(a, b)),
        [0, 0, 0, 0, 0, 0, a, b] if !(a == 0 && b <= 1) => Some(v4(a, b)),
        [0x2002, a, b, ..] => Some(v4(a, b)),
        _ => None,
    }
}
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(i) => {
            let o = i.octets();
            i.is_loopback() || i.is_private() || i.is_link_local() || i.is_broadcast() || i.is_documentation() || i.is_multicast()
                || o[0] == 0 || o[0] >= 240 || (o[0] == 100 && o[1] & 0xc0 == 64) || (o[0] == 198 && o[1] & 0xfe == 18) || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        }
        IpAddr::V6(i) => {
            let s = i.segments();
            i.is_loopback() || i.is_unspecified() || i.is_multicast() || s[0] & 0xfe00 == 0xfc00 || s[0] & 0xffc0 == 0xfe80 || s[0] & 0xffc0 == 0xfec0
                || (s[0] == 0x2001 && s[1] == 0xdb8) || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
        }
    }
}

const DNS_TTL: Duration = Duration::from_secs(60);
type Slot = Arc<tokio::sync::Mutex<Option<(Instant, Arc<[SocketAddr]>)>>>;
#[derive(Default)]
pub struct DnsCache(Mutex<FxHashMap<String, Slot>>);

/// Name resolution with a short cache; one lookup per host at a time.
pub struct GuardedResolver { pub rules: Arc<IpRules>, pub cache: Arc<DnsCache>, pub exempt: Option<String> }
impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let (rules, cache) = (self.rules.clone(), self.cache.clone());
        let exempt = self.exempt.as_deref() == Some(name.as_str());
        Box::pin(async move {
            let host = name.as_str();
            let slot = {
                let mut m = cache.0.lock().unwrap();
                if m.len() > 20_000 { m.clear() }
                match m.get(host) { Some(s) => s.clone(), None => m.entry(host.to_string()).or_default().clone() }
            };
            let mut g = slot.lock().await;
            let addrs = match &*g {
                Some((t, a)) if t.elapsed() < DNS_TTL => a.clone(),
                _ => {
                    let a: Arc<[SocketAddr]> = tokio::net::lookup_host((host, 0)).await?.collect::<Vec<_>>().into();
                    *g = Some((Instant::now(), a.clone()));
                    a
                }
            };
            drop(g);
            let ok: Vec<SocketAddr> = addrs.iter().copied().filter(|a| exempt || rules.allowed(a.ip())).collect();
            if ok.is_empty() && !addrs.is_empty() { return Err(Box::new(BlockedAddr(host.to_string())) as Box<dyn std::error::Error + Send + Sync>) }
            Ok(Box::new(ok.into_iter()) as Addrs)
        })
    }
}
