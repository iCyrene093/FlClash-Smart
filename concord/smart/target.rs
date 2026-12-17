// SPDX-License-Identifier: GPL-3.0-or-later
//! vernesong/mihomo component/smart/target.go, with InitCache enabled.
use super::tables;
use crate::public_suffix;
use std::collections::{HashMap, HashSet};

pub fn wildcard(host: &str, ip: &str) -> String {
    if host.is_empty() {
        return ip.to_owned();
    }
    let h = host.to_lowercase();
    let domain = public_suffix::registrable_domain(&h);
    let reg = match domain.as_deref() {
        Some(d) if d != h => d,
        _ => {
            let Some((before, _)) = h.rsplit_once('.') else {
                return h;
            };
            &h[before.rfind('.').map_or(0, |p| p + 1)..]
        }
    };
    if h == reg {
        return if h.matches('.').count() == 1 {
            format!("*.{h}")
        } else {
            h
        };
    }
    let sub = h.strip_suffix(reg).unwrap_or("").trim_end_matches('.');
    if let Some((_, last)) = sub.rsplit_once('.') {
        let digits = last.bytes().filter(u8::is_ascii_digit).count();
        let letters = last.bytes().filter(u8::is_ascii_lowercase).count();
        let random = (last.len() >= 8 && last.bytes().all(|b| b.is_ascii_hexdigit()))
            || (letters > 0 && digits > 0 && (last.len() > 10 || digits * 10 > last.len() * 6));
        if !random && !last.is_empty() && digits + letters == last.len() {
            return format!("*.{last}.{reg}");
        }
    }
    format!("*.{reg}")
}

pub fn rule(kind: &str, payload: &str) -> String {
    if payload.is_empty()
        || (kind == "GeoIP"
            && payload.len() == 2
            && payload.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return String::new();
    }
    match kind {
        "Domain" | "DomainSuffix" | "DomainKeyword" | "DomainRegex" | "DomainWildcard"
        | "GeoSite" | "GeoIP" | "IPASN" | "IPCIDR" | "IpCidr" | "IPSuffix" | "RuleSet"
        | "SubRules" | "AND" | "OR" | "NOT" | "And" | "Or" | "Not" => format!("{kind} [{payload}]"),
        _ => String::new(),
    }
}
#[derive(PartialEq)]
enum Kind {
    Broad,
    Named,
    Service,
}
fn kind(target: &str) -> Kind {
    let Some((kind, name)) = target.strip_suffix(']').and_then(|s| s.rsplit_once(" [")) else {
        return Kind::Broad;
    };
    let lower = name.to_lowercase();
    let n = lower
        .split('@')
        .next()
        .unwrap_or("")
        .strip_prefix('!')
        .unwrap_or_else(|| lower.split('@').next().unwrap_or(""));
    let broad = matches!(
        n,
        "cn" | "private"
            | "gfw"
            | "greatfire"
            | "ads-all"
            | "oc-cn-domain"
            | "china-domain"
            | "china-ip"
            | "tor"
    );
    let wide = match kind {
        "RuleSet" | "GeoSite" => {
            broad
                || ["category-", "geolocation-", "tld-"]
                    .iter()
                    .any(|p| n.starts_with(p))
                || n.strip_prefix("as")
                    .is_some_and(|v| tables::SHARED_ASNS.contains(&v))
        }
        "GeoIP" | "SrcGeoIP" => {
            broad
                || (n.len() == 2 && n.bytes().all(|b| b.is_ascii_alphabetic()))
                || matches!(n, "cloudflare" | "cloudfront" | "fastly")
        }
        _ => return Kind::Service,
    };
    if wide { Kind::Broad } else { Kind::Named }
}
pub fn needs(key: &str, count: usize, distinct: usize) -> bool {
    match kind(key) {
        Kind::Broad => true,
        Kind::Named => count >= 10000 || distinct >= 6,
        Kind::Service => false,
    }
}
pub fn number(asn: &str) -> &str {
    let raw = asn.split_whitespace().next().unwrap_or("");
    let n = raw.strip_prefix("AS").unwrap_or(raw);
    if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !tables::SHARED_ASNS.contains(&n) {
        n
    } else {
        ""
    }
}
pub fn key(prefer: bool, asn: &str, rule: &str, site: &str, marked: bool, need: bool) -> String {
    let target = if rule.is_empty() { site } else { rule };
    if !prefer || !need || target.is_empty() {
        return target.to_owned();
    }
    if !marked && !number(asn).is_empty() {
        return number(asn).to_owned();
    }
    if !site.is_empty() {
        site.to_owned()
    } else {
        target.to_owned()
    }
}

const LIMIT: usize = 4096;
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct Links {
    sites: HashSet<String>,
    evidence: HashMap<String, HashMap<String, u32>>,
    #[serde(skip)]
    diversity: HashMap<String, HashSet<String>>,
    #[serde(skip)]
    claims: HashMap<String, String>,
}
impl Links {
    pub fn resolve(
        &mut self,
        prefer: bool,
        asn: &str,
        rule: &str,
        site: &str,
        s: &super::features::Sample,
        remember: bool,
    ) -> String {
        if !prefer {
            return key(false, "", rule, site, false, false);
        }
        let n = number(asn);
        let mut distinct = 0;
        if !n.is_empty()
            && kind(rule) == Kind::Named
            && (self.diversity.len() < LIMIT || self.diversity.contains_key(rule))
        {
            let set = self.diversity.entry(rule.to_owned()).or_default();
            if set.len() < 6 && remember {
                set.insert(n.to_owned());
            }
            distinct = set.len() + usize::from(!set.contains(n));
        }
        let need = needs(rule, s.rule_count, distinct);
        if need
            && let Some(owner) = self.claims.get(n)
            && owner != "-"
        {
            return owner.clone();
        }
        let named = !s.raw_host.is_empty();
        if need && named && n.is_empty() && remember && self.sites.len() < LIMIT {
            self.sites.insert(site.to_owned());
        }
        key(
            prefer,
            n,
            rule,
            site,
            named && self.sites.contains(site),
            need,
        )
    }
    pub fn success(&mut self, rule: &str, asn: &str) {
        let n = number(asn);
        if n.is_empty()
            || kind(rule) != Kind::Named
            || (self.evidence.len() >= LIMIT && !self.evidence.contains_key(rule))
        {
            return;
        }
        let networks = self.evidence.entry(rule.to_owned()).or_default();
        if networks.len() >= 6 && !networks.contains_key(n) {
            return;
        }
        let hits = networks.entry(n.to_owned()).or_default();
        *hits = hits.saturating_add(1);
        if *hits == 4 || (*hits == 1 && networks.len() >= 2) {
            self.rebuild();
        }
    }
    #[cfg(test)]
    pub fn owners(&self) -> &HashMap<String, String> {
        &self.claims
    }
    pub fn rebuild(&mut self) {
        self.claims.clear();
        for (rule, nets) in &self.evidence {
            for (asn, count) in nets {
                if nets.len() >= 2 || *count >= 4 {
                    self.claims
                        .entry(asn.clone())
                        .and_modify(|s| *s = "-".into())
                        .or_insert_with(|| rule.clone());
                }
            }
        }
    }
}
