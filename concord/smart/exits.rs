// SPDX-License-Identifier: GPL-3.0-or-later
//! Node exit labels, vernesong/mihomo component/smart/exit.go.
use super::learning::Geo;
use concord_download::{FetchRequest, Fetcher};
use std::{net::IpAddr, sync::Arc, time::Duration};
const URLS: [&str; 3] = [
    "https://www.cloudflare.com/cdn-cgi/trace",
    "https://api.ip.sb/geoip",
    "https://ipwho.is/",
];
pub fn parse(body: &[u8]) -> (String, Option<IpAddr>) {
    let mut region = String::new();
    let mut ip = None;
    for line in String::from_utf8_lossy(body).lines() {
        match line.trim().split_once('=') {
            Some(("loc", v)) if v.trim().len() == 2 => region = v.trim().to_ascii_lowercase(),
            Some(("ip", v)) => ip = v.trim().parse().ok(),
            _ => {}
        }
    }
    if !region.is_empty() {
        return (region, ip);
    }
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) {
        let code = v
            .get("country_code")
            .unwrap_or(&serde_json::Value::Null)
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                v.get("country")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
            })
            .unwrap_or("")
            .trim();
        if code.len() == 2 {
            return (
                code.to_ascii_lowercase(),
                v.get("ip")
                    .unwrap_or(&serde_json::Value::Null)
                    .as_str()
                    .and_then(|s| s.trim().parse().ok()),
            );
        }
    }
    (String::new(), None)
}
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Label {
    #[serde(default)]
    pub key: String,
    pub region: String,
    pub asn: String,
    pub at: u64,
    pub tried: u64,
}
impl Label {
    pub fn due(&self, now: u64) -> bool {
        now.saturating_sub(self.at) >= 6 * 3600 && now.saturating_sub(self.tried) >= 900
    }
}
use super::response;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
const LIMIT: usize = 4096;
pub fn identity(ip: IpAddr) -> String {
    let bytes = match ip {
        IpAddr::V4(a) => Sha256::digest(a.octets()),
        IpAddr::V6(a) => Sha256::digest(a.octets()),
    };
    use std::fmt::Write;
    let mut key = String::with_capacity(12);
    for b in bytes.iter().take(6) {
        let _ = write!(key, "{b:02x}");
    }
    key
}
#[derive(Clone)]
pub struct Subject {
    pub group: Arc<str>,
    pub node: Arc<str>,
    pub target: String,
    pub site: String,
    pub host: String,
    pub prefer: bool,
}
#[derive(Clone, Copy)]
pub enum Kind {
    Node,
    Trace,
    Status,
    /// A status asked through a member only to compare another one's refusal with.
    Control,
}
impl Kind {
    pub fn is_status(self) -> bool {
        matches!(self, Kind::Status | Kind::Control)
    }
}
pub enum Answer {
    Label(Label),
    Miss(bool),
    Verdict(response::Verdict),
}
// Only probe ordinary DNS names. Never turn an IP literal, a local name
// or an authority containing credentials into a background request.
pub fn probe_host(host: &str) -> bool {
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    name.len() <= 253
        && name.contains('.')
        && ![".localhost", ".local", ".internal", ".home.arpa"]
            .iter()
            .any(|s| name.ends_with(s))
        && name
            .rsplit('.')
            .next()
            .is_some_and(|v| v.bytes().any(|b| b.is_ascii_alphabetic()))
        && name.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

#[cfg(test)]
#[test]
fn probes_reject_local_names_ip_literals_and_url_syntax() {
    for name in [
        "localhost",
        "router.local",
        "a.LOCALHOST.",
        "host.home.arpa",
        "192.168.0.1",
        "127.1",
        "foo@host.com",
        "test.org:8443",
        "foo.org/path",
    ] {
        assert!(!probe_host(name), "{name}");
    }
    assert!(probe_host("cdn.example.com"));
}

pub async fn probe(s: &Subject, kind: Kind, fetcher: Arc<dyn Fetcher>, geo: Option<Geo>) -> Answer {
    let status = kind.is_status();
    let trace = matches!(kind, Kind::Trace);
    let url = format!(
        "https://{}/{}",
        s.host,
        if status {
            "robots.txt"
        } else {
            "cdn-cgi/trace"
        }
    );
    let urls: &[&str] = if status || trace {
        &[url.as_str()]
    } else {
        &URLS
    };
    for url in urls {
        let req = FetchRequest {
            url: (*url).into(),
            headers: vec![("Accept-Encoding".into(), "identity".into())],
            via_proxy: Some(s.node.to_string()),
            limit: if status { 4096 } else { 2048 },
            timeout: Duration::from_secs(8),
        };
        match fetcher.smart_probe(req, trace).await {
            Err(e) if status => return Answer::Verdict(response::error(&e)),
            Ok((head, body)) if status => {
                return Answer::Verdict(response::classify_at(
                    &head,
                    &body,
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default(),
                ));
            }
            Ok((head, body)) => {
                if head.is_success() {
                    let (region, ip) = parse(&body);
                    if !region.is_empty() {
                        let asn = ip
                            .zip(geo.as_ref())
                            .filter(|_| s.prefer)
                            .map(|(ip, g)| {
                                g(ip).0.split_whitespace().next().unwrap_or("").to_owned()
                            })
                            .unwrap_or_default();
                        let at = super::learning::now();
                        return Answer::Label(Label {
                            key: ip.map(identity).unwrap_or_default(),
                            region,
                            asn,
                            at,
                            tried: at,
                        });
                    }
                }
                if trace {
                    return Answer::Miss(true);
                }
            }
            Err(_) => {}
        }
    }
    Answer::Miss(false)
}
#[derive(Default)]
struct Evidence {
    fail: HashMap<String, u64>,
    until: u64,
    lease: u64,
    expires: u64,
    owner: String,
}
#[derive(Default)]
pub struct Tracker {
    keys: HashMap<String, Evidence>,
    control: HashMap<(String, String), u64>,
}
impl Tracker {
    pub fn note(&mut self, key: &str, id: &str, success: bool, now: u64) -> bool {
        if key.is_empty() || id.is_empty() {
            return false;
        }
        self.control.retain(|_, t| now.saturating_sub(*t) <= 600);
        self.keys.retain(|_, e| {
            e.fail.retain(|_, t| now.saturating_sub(*t) <= 600);
            !e.fail.is_empty() || e.until.saturating_add(21600) > now || e.expires > now
        });
        if success {
            let pair = (key.to_owned(), id.to_owned());
            if self.control.len() < 16 || self.control.contains_key(&pair) {
                self.control.insert(pair, now);
            }
        } else {
            if self.keys.len() >= LIMIT && !self.keys.contains_key(key) {
                return false;
            }
            let e = self.keys.entry(key.into()).or_default();
            if e.until > now {
                e.until = now + 1800;
                e.lease = 0;
                e.expires = 0;
                return false;
            }
            if e.fail.len() < LIMIT {
                e.fail.insert(id.into(), now);
            }
        }
        let mut raised = false;
        for (name, e) in &mut self.keys {
            if e.fail.len() >= 2
                && self
                    .control
                    .keys()
                    .any(|(other, exit)| other != name && !e.fail.contains_key(exit))
            {
                e.until = now + 1800;
                e.lease = 0;
                e.expires = 0;
                e.fail.clear();
                raised = true;
            }
        }
        raised
    }
    pub fn suspected(&self, key: &str, now: u64) -> bool {
        self.keys
            .get(key)
            .is_some_and(|e| e.until > now || e.lease > now)
    }
    pub fn defer(&mut self, key: &str, node: &str, now: u64) -> bool {
        let Some(e) = self.keys.get_mut(key) else {
            return false;
        };
        if e.until > now || e.lease > now {
            return true;
        }
        if e.until > 0 {
            e.until = 0;
            if e.expires == 0 {
                e.expires = now + 21600
            }
        }
        if e.expires <= now {
            return false;
        }
        e.owner = node.into();
        e.lease = now + 8;
        true
    }
    pub fn claim(&mut self, key: &str, node: &str, now: u64) -> bool {
        let Some(e) = self.keys.get_mut(key) else {
            return false;
        };
        if e.lease > now {
            return e.owner == node;
        }
        if e.until <= now && e.expires <= now {
            return false;
        }
        e.owner = node.into();
        e.lease = now + 8;
        if e.until > now {
            e.expires = e.until
        }
        true
    }
    pub fn clear(&mut self, key: &str) {
        self.keys.remove(key);
    }
}
#[derive(Default)]
pub struct Site {
    pub labels: HashMap<Arc<str>, Label>,
    pending: std::collections::HashSet<Arc<str>>,
    pub held: HashMap<Arc<str>, (bool, u64)>,
    pub updated: u64,
    pub host: String,
    pub backfill: u64,
    witnesses: HashMap<Arc<str>, u64>,
    no_trace: u64,
    regions: Tracker,
    networks: Tracker,
}
impl Site {
    // A failed trace leaves a retry timestamp, but must not prevent late
    // node-level evidence from releasing a held response.
    pub fn begin_trace(&mut self, node: &Arc<str>, at: u64) {
        self.pending.insert(node.clone());
        self.labels.entry(node.clone()).or_default().tried = at;
    }
    pub fn tracing(&self, node: &str) -> bool {
        self.pending.contains(node)
    }
    pub fn due(&self, node: &str, now: u64) -> bool {
        self.no_trace <= now && self.labels.get(node).is_none_or(|l| l.due(now))
    }
    pub fn complete(&mut self, node: &Arc<str>, result: Answer, now: u64) {
        self.updated = now;
        self.pending.remove(node);
        match result {
            Answer::Label(l) => {
                self.labels.insert(node.clone(), l);
                self.witnesses.clear();
                self.no_trace = 0;
            }
            Answer::Miss(witness) => {
                if let Some(l) = self.labels.get_mut(node) {
                    l.tried = now;
                }
                if witness {
                    self.witnesses
                        .retain(|_, at| now.saturating_sub(*at) < 21600);
                    self.witnesses.insert(node.clone(), now);
                    if self.witnesses.len() >= 2 {
                        self.no_trace = now + 21600;
                        self.witnesses.clear();
                    }
                }
            }
            _ => {}
        }
    }
    pub fn label<'a>(&'a self, node: &str, fallback: Option<&'a Label>) -> Option<&'a Label> {
        self.labels
            .get(node)
            .filter(|l| !l.region.is_empty() || !l.asn.is_empty())
            .or_else(|| fallback.filter(|l| !l.region.is_empty() || !l.asn.is_empty()))
    }
    pub fn apply(
        &mut self,
        node: &str,
        fallback: Option<&Label>,
        control: bool,
        prefer: bool,
        now: u64,
    ) -> bool {
        let Some(l) = self.label(node, fallback).cloned() else {
            return false;
        };
        let id = if l.key.is_empty() { node } else { &l.key };
        let mut raised = self.regions.note(&l.region, id, control, now);
        if prefer {
            raised |= self.networks.note(&l.asn, id, control, now);
        }
        if control {
            self.clear(&l, prefer);
        }
        raised
    }
    pub fn clear(&mut self, l: &Label, prefer: bool) {
        self.regions.clear(&l.region);
        if prefer {
            self.networks.clear(&l.asn)
        }
    }
    pub fn suspect(&self, node: &str, fallback: Option<&Label>, prefer: bool, now: u64) -> bool {
        self.label(node, fallback).is_some_and(|l| {
            self.regions.suspected(&l.region, now) || prefer && self.networks.suspected(&l.asn, now)
        })
    }
    pub fn defer(&mut self, node: &str, fallback: Option<&Label>, prefer: bool, now: u64) -> bool {
        let Some(l) = self.label(node, fallback).cloned() else {
            return false;
        };
        (prefer && self.networks.defer(&l.asn, node, now))
            || self.regions.defer(&l.region, node, now)
    }
    pub fn fallback(
        &mut self,
        node: &str,
        fallback: Option<&Label>,
        prefer: bool,
        now: u64,
    ) -> bool {
        let Some(l) = self.label(node, fallback).cloned() else {
            return true;
        };
        let asn = prefer && self.networks.suspected(&l.asn, now);
        if asn && !self.networks.claim(&l.asn, node, now) {
            return false;
        }
        if self.regions.suspected(&l.region, now) && !self.regions.claim(&l.region, node, now) {
            if asn && let Some(e) = self.networks.keys.get_mut(&l.asn) {
                e.lease = 0;
            }
            return false;
        }
        true
    }
}

#[test]
fn failed_trace_can_use_late_global_evidence_without_early_reprobe() {
    let node: Arc<str> = "exit".into();
    let mut site = Site::default();
    site.begin_trace(&node, 100_000);
    assert!(site.tracing(&node));
    site.complete(&node, Answer::Miss(false), 100_001);
    assert!(!site.tracing(&node));
    assert!(!site.due(&node, 100_002));
    let global = Label {
        region: "sg".into(),
        ..Label::default()
    };
    assert_eq!(site.label(&node, Some(&global)).unwrap().region, "sg");
    assert!(site.due(&node, 100_901));
}
