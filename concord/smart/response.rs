// SPDX-License-Identifier: GPL-3.0-or-later
//! vernesong/mihomo component/smart/response.go and exit.go.
use super::exits::Subject;
use concord_download::{FetchError, FetchErrorKind, FetchHead};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Action {
    Ignore,
    Reachable,
    Record,
}
#[derive(Debug, Copy, Clone)]
pub struct Verdict {
    pub action: Action,
    pub reason: &'static str,
    pub ttl: std::time::Duration,
    pub control: bool,
    pub unproven: bool,
    /// This member was asked only to check another member's response.
    pub comparison: bool,
}
impl Verdict {
    pub fn regional(&self) -> bool {
        matches!(
            self.reason,
            "region unavailable" | "forbidden" | "origin error"
        )
    }
    /// No answer came back at all, which is the member's fault if the site answers anyone else.
    pub(super) fn silent(&self) -> bool {
        self.unproven || self.reason == "probe timed out"
    }
    fn untrusted(&self) -> bool {
        matches!(
            self.reason,
            "unknown certificate authority" | "certificate hostname mismatch"
        )
    }
    #[cfg(test)]
    fn refusal(&self) -> bool {
        self.regional() || self.untrusted()
    }
}
fn ignore(reason: &'static str) -> Verdict {
    Verdict {
        reason,
        action: Action::Ignore,
        ttl: std::time::Duration::ZERO,
        control: false,
        unproven: false,
        comparison: false,
    }
}
fn record(ttl: u64, reason: &'static str) -> Verdict {
    record_duration(std::time::Duration::from_secs(ttl), reason)
}
fn record_duration(ttl: std::time::Duration, reason: &'static str) -> Verdict {
    Verdict {
        action: Action::Record,
        ttl: ttl.clamp(
            std::time::Duration::from_secs(60),
            std::time::Duration::from_secs(1800),
        ),
        ..ignore(reason)
    }
}
#[cfg(test)]
pub fn classify(head: &FetchHead, body: &[u8], now: u64) -> Verdict {
    classify_at(head, body, std::time::Duration::from_secs(now))
}
pub fn classify_at(head: &FetchHead, body: &[u8], now: std::time::Duration) -> Verdict {
    let get = |key: &str| head.header(key).unwrap_or("").trim();
    if get("cf-mitigated").eq_ignore_ascii_case("challenge")
        || matches!(
            get("x-amzn-waf-action").to_ascii_lowercase().as_str(),
            "challenge" | "captcha"
        )
    {
        return record(600, "challenge");
    }
    let retry = get("retry-after");
    let after = retry
        .parse::<i64>()
        .ok()
        .filter(|v| *v > 0)
        .map(|v| std::time::Duration::from_secs(v as u64))
        .or_else(|| {
            httpdate::parse_http_date(retry)
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .checked_sub(now)
                .filter(|v| !v.is_zero())
        });
    let ttl = after
        .or_else(|| {
            u64::try_from(get("x-ratelimit-reset").parse::<i64>().ok()?)
                .ok()?
                .checked_sub(now.as_secs())
                .filter(|&v| v > 0)
                .map(std::time::Duration::from_secs)
        })
        .unwrap_or(std::time::Duration::from_secs(600));
    let exhausted = get("x-ratelimit-remaining") == "0";
    if head.status == 429 || head.status == 403 && (after.is_some() || exhausted) {
        return record_duration(ttl, "rate limited");
    }
    if head.status == 200 && exhausted {
        return record_duration(ttl, "quota exhausted");
    }
    let text = String::from_utf8_lossy(body)
        .to_lowercase()
        .replace('_', " ");
    if contains(&text, PHRASES) {
        return record(1800, "region unavailable");
    }
    match head.status {
        403 => record(600, "forbidden"),
        451 => record(1800, "unavailable for legal reasons"),
        421 => ignore("misdirected request"),
        300..=399 => {
            let s = get("location").to_lowercase();
            if contains(&s, LOCATIONS) || contains(&s, GEOGRAPHY) && contains(&s, DENIAL) {
                record(1800, "region unavailable")
            } else {
                ignore("redirect")
            }
        }
        405 | 501 => ignore("method not allowed"),
        500.. if after.is_some() => record_duration(ttl, "overloaded"),
        500..
            if contains(
                &String::from_utf8_lossy(body),
                &["cf-error-details", "cf-error-overview", "cf.errors.css"],
            ) =>
        {
            record(300, "edge error")
        }
        500.. => record(300, "origin error"),
        200.. => Verdict {
            action: Action::Reachable,
            control: head.status < 300,
            ..ignore("answered")
        },
        _ => ignore("unknown status"),
    }
}
fn contains(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}
pub fn error(e: &FetchError) -> Verdict {
    if matches!(e.kind, FetchErrorKind::Timeout) {
        return record(300, "probe timed out");
    }
    if matches!(e.kind, FetchErrorKind::Tls) {
        let msg = e.to_string().to_lowercase();
        if contains(
            &msg,
            &["notvalidforname", "hostname mismatch", "not valid for"],
        ) {
            return record(600, "certificate hostname mismatch");
        }
        if contains(&msg, &["unknownissuer", "unknown authority", "unknown ca"]) {
            return record(600, "unknown certificate authority");
        }
    }
    Verdict {
        unproven: true,
        ..ignore("probe failed")
    }
}
const LIMIT: usize = 4096;
#[derive(Default)]
struct Node {
    at: u64,
    failed: u64,
    #[cfg(test)]
    pending: Option<u64>,
    #[cfg(test)]
    unproven: bool,
}
#[derive(Default)]
struct Hold {
    #[cfg(test)]
    seen: HashMap<Arc<str>, u64>,
    updated: u64,
    until: u64,
    #[cfg(test)]
    probation: bool,
}
/// Members asked after the first refusal before a site counts as refusing everyone.
const CONTROLS: usize = 3;
/// A trial outlives its probes only when their answers were lost.
const TRIAL: u64 = 60;
/// How long an answer through one member vouches for the site against another's refusal.
const VOUCHED: u64 = 120;
/// Members one host refused or left without an answer, until another member shows whether the
/// host serves others.
#[derive(Default)]
struct Trial {
    since: u64,
    refused: Vec<(Subject, Verdict)>,
    asked: Vec<Arc<str>>,
    waiting: usize,
}
/// What one verdict settles.
#[derive(Default)]
pub struct Judged {
    /// The verdict itself counts.
    pub own: bool,
    /// Earlier ones it proves to be the member's fault.
    pub others: Vec<(Subject, Verdict)>,
    /// Only another member can tell the member's fault from the host's own rule.
    pub compare: bool,
}
#[derive(Default)]
pub struct Throttle {
    nodes: HashMap<(String, Arc<str>), Node>,
    windows: HashMap<String, (u64, u8)>,
    hosts: HashMap<String, Hold>,
    trials: HashMap<String, Trial>,
    vouched: HashMap<String, (Arc<str>, u64, SystemTime)>,
}
impl Throttle {
    /// Only overlapping probes can corroborate a new connection. The site
    /// may have changed its policy since an earlier successful request.
    pub fn require_since(&mut self, host: &str, end: SystemTime) {
        if self.vouched.get(host).is_some_and(|(_, _, at)| *at <= end) {
            self.vouched.remove(host);
        }
    }

    pub fn allow(&mut self, site: &str, node: &Arc<str>, now: u64) -> bool {
        let key = (site.to_owned(), node.clone());
        if let Some(n) = self.nodes.get(&key) {
            let gap = if n.failed > 0 && now.saturating_sub(n.failed) < 600 {
                30
            } else {
                120
            };
            if now.saturating_sub(n.at) < gap {
                return false;
            }
        } else if self.nodes.len() >= LIMIT {
            self.nodes.retain(|_, v| now.saturating_sub(v.at) <= 600);
            if self.nodes.len() >= LIMIT {
                return false;
            }
        }
        if self.windows.len() >= LIMIT {
            self.windows.retain(|_, v| now.saturating_sub(v.0) < 60);
            if self.windows.len() >= LIMIT && !self.windows.contains_key(site) {
                return false;
            }
        }
        let w = self.windows.entry(site.into()).or_default();
        if now.saturating_sub(w.0) >= 60 {
            *w = (now, 0)
        }
        if w.1 >= 6 {
            return false;
        }
        w.1 += 1;
        self.nodes.entry(key).or_default().at = now;
        true
    }
    #[cfg(test)]
    pub fn pending(&mut self, site: &str, node: &Arc<str>, now: u64) {
        if let Some(n) = self.nodes.get_mut(&(site.into(), node.clone())) {
            n.pending = Some(now);
            n.unproven = false;
        }
    }
    pub fn finish(&mut self, site: &str, node: &Arc<str>, verdict: Verdict, now: u64) {
        if let Some(n) = self.nodes.get_mut(&(site.into(), node.clone())) {
            #[cfg(test)]
            {
                n.pending = None;
                n.unproven = verdict.unproven;
            }
            if verdict.unproven || verdict.action == Action::Record {
                n.failed = now
            }
        }
    }
    #[cfg(test)]
    pub fn stalled(&mut self, site: &str, node: &Arc<str>, now: u64) -> bool {
        self.nodes
            .get_mut(&(site.into(), node.clone()))
            .is_some_and(|n| {
                std::mem::take(&mut n.unproven)
                    || n.pending.is_some_and(|start| now.saturating_sub(start) > 2)
            })
    }
    pub fn held(&self, host: &str, now: u64) -> bool {
        self.hosts.get(host).is_some_and(|v| v.until > now)
    }
    /// Hosts refuse `/robots.txt` to everyone as often as they refuse one exit, so a verdict
    /// counts against a member only once the host has treated another one better: any answer
    /// proves a silent probe wrong, but only a plain one proves a refusal wrong.
    pub fn judge(&mut self, sub: &Subject, v: Verdict, control: bool, now: u64) -> Judged {
        let host = sub.host.as_str();
        if self
            .trials
            .get(host)
            .is_some_and(|t| now.saturating_sub(t.since) > TRIAL)
        {
            self.trials.remove(host);
        }
        let reachable = v.action == Action::Reachable;
        let mut others = Vec::new();
        if let Some(trial) = self.trials.get_mut(host) {
            if control {
                trial.waiting = trial.waiting.saturating_sub(1);
            }
            if !v.silent() && !v.untrusted() {
                let mut open = Vec::new();
                for (other, verdict) in std::mem::take(&mut trial.refused) {
                    if other.node == sub.node {
                        continue;
                    }
                    if reachable || verdict.silent() {
                        others.push((other, verdict));
                    } else {
                        open.push((other, verdict));
                    }
                }
                trial.refused = open;
            }
        }
        if reachable {
            self.hosts.remove(host);
            self.trials.remove(host);
            if self.vouched.len() >= LIMIT {
                self.vouched
                    .retain(|_, (_, at, _)| now.saturating_sub(*at) <= VOUCHED);
            }
            if self.vouched.len() < LIMIT || self.vouched.contains_key(host) {
                self.vouched
                    .insert(host.into(), (sub.node.clone(), now, SystemTime::now()));
            }
            return Judged {
                own: true,
                others,
                compare: false,
            };
        }
        // Keep timeouts in the trial for the host's backoff. An unanswered
        // control is never applied as evidence against that member.
        if v.action == Action::Record || v.unproven && !control {
            if self.held(host, now) {
                return Judged {
                    others,
                    ..Default::default()
                };
            }
            if self
                .vouched
                .get(host)
                .is_some_and(|(node, at, _)| *node != sub.node && now.saturating_sub(*at) <= VOUCHED)
            {
                return Judged {
                    own: true,
                    others,
                    compare: false,
                };
            }
            if self.trials.len() >= LIMIT && !self.trials.contains_key(host) {
                self.trials
                    .retain(|_, t| now.saturating_sub(t.since) <= TRIAL);
                if self.trials.len() >= LIMIT {
                    return Judged {
                        others,
                        ..Default::default()
                    };
                }
            }
            let trial = self.trials.entry(host.into()).or_insert_with(|| Trial {
                since: now,
                ..Default::default()
            });
            trial.refused.retain(|(other, _)| other.node != sub.node);
            trial.refused.push((sub.clone(), v));
            if !trial.asked.contains(&sub.node) {
                trial.asked.push(sub.node.clone());
            }
        } else if self
            .trials
            .get(host)
            .is_some_and(|t| t.refused.is_empty() && t.waiting == 0)
        {
            self.trials.remove(host);
        }
        Judged {
            own: false,
            others,
            compare: self.trials.get(host).is_some_and(|t| !t.refused.is_empty()),
        }
    }
    /// The next member to ask, spread over `candidates` because neighbors often share an exit.
    pub fn next_control(&mut self, host: &str, candidates: &[Arc<str>]) -> Option<Arc<str>> {
        let trial = self.trials.get_mut(host)?;
        if trial.asked.len() > CONTROLS {
            return None;
        }
        let left: Vec<_> = candidates
            .iter()
            .filter(|name| !trial.asked.contains(name))
            .collect();
        let step = 2 * trial.asked.len().saturating_sub(1) + 1;
        let node = Arc::clone(left.get(step * left.len() / (2 * CONTROLS))?);
        trial.asked.push(node.clone());
        trial.waiting += 1;
        Some(node)
    }
    /// The probe of `node` could not start.
    pub fn skip_control(&mut self, host: &str, node: &str) {
        if let Some(trial) = self.trials.get_mut(host) {
            trial.asked.retain(|name| &**name != node);
            trial.waiting = trial.waiting.saturating_sub(1);
        }
    }
    /// Ends a trial nobody is left to ask in: stop asking about the host for a while and return
    /// the members it refused, none of them at fault. `None` while a control is still out.
    pub fn settle(&mut self, host: &str, now: u64) -> Option<Vec<Subject>> {
        if self.trials.get(host)?.waiting > 0 {
            return None;
        }
        let refused = self.trials.remove(host)?.refused;
        if self.hosts.len() >= LIMIT {
            self.hosts
                .retain(|_, h| now.saturating_sub(h.updated) <= 3600);
        }
        if self.hosts.len() < LIMIT || self.hosts.contains_key(host) {
            let hold = self.hosts.entry(host.into()).or_default();
            hold.updated = now;
            hold.until = now + if refused.len() >= CONTROLS { 1800 } else { 600 };
        }
        Some(refused.into_iter().map(|(sub, _)| sub).collect())
    }
    /// The reference's rule, kept to check the shared bookkeeping against it.
    #[cfg(test)]
    pub fn backoff(&mut self, host: &str, node: &Arc<str>, v: Verdict, now: u64) -> bool {
        if v.action == Action::Reachable {
            self.hosts.remove(host);
            return false;
        }
        if host.is_empty() || node.is_empty() || !v.refusal() {
            return false;
        }
        if self.hosts.len() >= LIMIT && !self.hosts.contains_key(host) {
            self.hosts
                .retain(|_, h| now.saturating_sub(h.updated) <= 3600);
            if self.hosts.len() >= LIMIT {
                return false;
            }
        }
        let h = self.hosts.entry(host.into()).or_default();
        if h.until > now {
            return true;
        }
        h.updated = now;
        if !h.probation {
            h.seen.retain(|_, at| now.saturating_sub(*at) <= 3600);
            h.seen.insert(node.clone(), now);
            if h.seen.len() < 3 {
                return false;
            }
        }
        h.seen.clear();
        h.probation = !h.probation;
        h.until = now + 1800;
        true
    }
}
#[derive(Default)]
pub struct Bucket {
    last: Option<u64>,
    credit: u64,
}
impl Bucket {
    pub fn take(&mut self, ms: u64) -> bool {
        let elapsed = self.last.map_or(5000, |last| ms.saturating_sub(last));
        self.last = Some(ms);
        self.credit = self.credit.saturating_add(elapsed).min(5000);
        if self.credit < 500 {
            return false;
        }
        self.credit -= 500;
        true
    }
}
const LOCATIONS: &[&str] = &[
    "app-unavailable-in-region",
    "/welcome/unavailable",
    "unavailable-in-region",
    "region-unavailable",
    "not-available-in-your-region",
    "unsupported-region",
];
const GEOGRAPHY: &[&str] = &[
    "region",
    "country",
    "location",
    "geo-block",
    "geoblock",
    "geo-restrict",
    "georestrict",
];
const DENIAL: &[&str] = &[
    "unavailable",
    "not-available",
    "notavailable",
    "unsupported",
    "blocked",
    "restricted",
    "denied",
];
const PHRASES: &[&str] = &[
    "not available in your region",
    "not available in your country",
    "not available in your area",
    "not available in your location",
    "not available in your territory",
    "unavailable in your region",
    "unavailable in your country",
    "not available in this region",
    "not available in this country",
    "not available in the region",
    "unsupported country",
    "unsupported region",
    "region is not supported",
    "country is not supported",
    "not supported in your country",
    "not supported in your region",
    "blocked in your region",
    "blocked in your country",
    "geo-blocked",
    "geoblocked",
    "geo-restricted",
    "georestricted",
    "地区不可用",
    "所在地区不可用",
    "不支持您所在的",
    "您所在的地区",
    "お住まいの地域",
    "お住まいの国",
    "地域ではご利用",
];

#[cfg(test)]
mod trial_tests {
    use super::*;

    const HOST: &str = "api.example.org";
    const T: u64 = 1_000_000;

    fn sub(node: &str) -> Subject {
        Subject {
            group: "s".into(),
            node: node.into(),
            target: String::new(),
            site: "*.example.org".into(),
            host: HOST.into(),
            prefer: false,
        }
    }
    fn status(status: u16) -> Verdict {
        classify(
            &FetchHead {
                status,
                headers: Vec::new(),
            },
            b"",
            T,
        )
    }
    fn failed(kind: FetchErrorKind) -> Verdict {
        error(&FetchError::new(kind, "x".to_owned()))
    }
    fn names(list: &[(Subject, Verdict)]) -> Vec<&str> {
        list.iter().map(|(sub, _)| &*sub.node).collect()
    }
    fn members(n: usize) -> Vec<Arc<str>> {
        (0..n).map(|i| Arc::from(format!("n{i:02}"))).collect()
    }

    /// Asks members until the trial ends, and returns who is at fault and who was asked.
    fn run(first: Verdict, others: impl Fn(&str) -> Verdict) -> (Vec<String>, Vec<Arc<str>>) {
        let mut t = Throttle::default();
        let mut fault = Vec::new();
        let mut asked = Vec::new();
        let mut judged = t.judge(&sub("n00"), first, false, T);
        assert!(!judged.own);
        while judged.compare {
            let Some(node) = t.next_control(HOST, &members(12)) else {
                assert!(t.settle(HOST, T).is_some());
                assert!(t.held(HOST, T));
                break;
            };
            asked.push(node.clone());
            let v = others(&node);
            judged = t.judge(&sub(&node), v, true, T);
            fault.extend(names(&judged.others).into_iter().map(str::to_owned));
            if judged.own && v.action == Action::Record {
                fault.push(node.to_string());
            }
        }
        (fault, asked)
    }

    #[test]
    fn a_site_that_treats_everyone_alike_blames_nobody() {
        for v in [
            status(403),
            status(500),
            status(429),
            failed(FetchErrorKind::Timeout),
            failed(FetchErrorKind::Connection),
        ] {
            let (fault, asked) = run(v, |_| v);
            assert!(fault.is_empty(), "{} {fault:?}", v.reason);
            assert_eq!(asked.len(), CONTROLS);
        }
    }

    #[test]
    fn a_site_that_answers_another_member_blames_the_refused_ones() {
        for v in [
            status(403),
            status(500),
            failed(FetchErrorKind::Timeout),
            failed(FetchErrorKind::Connection),
        ] {
            let (fault, asked) = run(v, |_| status(200));
            assert_eq!(fault, ["n00"], "{}", v.reason);
            assert_eq!(asked.len(), 1);
        }
        // The first control shares the refusal, the second shows it is not the site's rule.
        let first = run(status(403), |_| status(403)).1[0].clone();
        let (fault, _) = run(status(403), |n| {
            status(if n == &*first { 403 } else { 200 })
        });
        assert_eq!(fault, ["n00", &*first]);
    }

    #[test]
    fn any_answer_shows_a_silent_probe_was_the_members_fault() {
        let silent = failed(FetchErrorKind::Connection);
        assert_eq!(run(silent, |_| status(302)).0, ["n00"]);
        assert_eq!(run(silent, |_| status(403)).0, ["n00"]);
        // A redirect does not prove that a refusal is unfair.
        assert!(run(status(403), |_| status(302)).0.is_empty());
    }

    #[test]
    fn a_recent_answer_vouches_for_the_site_and_an_old_one_does_not() {
        let mut t = Throttle::default();
        assert!(t.judge(&sub("n01"), status(200), false, T).own);
        assert!(!t.judge(&sub("n01"), status(403), false, T + 1).own);
        assert!(t.judge(&sub("n00"), status(403), false, T + VOUCHED).own);
        assert!(
            !t.judge(&sub("n00"), status(403), false, T + VOUCHED + 1)
                .own
        );
    }

    #[test]
    fn nobody_is_blamed_without_someone_to_compare_with() {
        let mut t = Throttle::default();
        assert!(t.judge(&sub("n00"), status(403), false, T).compare);
        assert!(t.next_control(HOST, &[]).is_none());
        assert_eq!(t.settle(HOST, T).unwrap().len(), 1);
        assert!(t.held(HOST, T + 599) && !t.held(HOST, T + 600));
        // A probe that could not start leaves the member to be asked later.
        let mut t = Throttle::default();
        t.judge(&sub("n00"), status(403), false, T);
        let node = t.next_control(HOST, &members(2)).unwrap();
        assert!(t.settle(HOST, T).is_none(), "still waiting for {node}");
        t.skip_control(HOST, &node);
        assert_eq!(t.next_control(HOST, &members(2)), Some(node));
    }
}
