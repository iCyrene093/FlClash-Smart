// SPDX-License-Identifier: GPL-3.0-or-later
//! A bounded native snapshot of the records used by smart.go. No endpoints,
//! credentials, raw rule provider URLs or target IP metadata in the profile ID.
use super::{exits::Label, features::History, target::Links};
use concord_common::sync::lock;
use concord_config::Profile;
use concord_platform::HomeDir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak, atomic::AtomicU64},
};

const LIMIT: usize = 4096;
// Version 1 also counted dials that failed because the local network was down.
const VERSION: u32 = 2;
const NO_REPLY_TTL: u64 = 30;
const MAX_FILE: u64 = 16 << 20;
pub(super) const WEEK: u64 = 7 * 86400;
const CLEANUP: u64 = 7200;
/// How long unstable delays put a member behind the others.
pub(super) const UNSTABLE: u64 = 720;
/// How far ahead of the clock a time may lie. Anything later was noted while the clock was
/// wrong, and would otherwise hold until the clock gets there.
const SKEW: u64 = 300;
type Registry = HashMap<PathBuf, Weak<State>>;
static ACTIVE: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);

// Scores are shared by target, but a successful socket proves reachability
// only for its own destination, rule and transport.
#[derive(Clone, Debug, Default, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct PinKey {
    pub(super) target: String,
    rule: String,
    host: String,
    port: u16,
    udp: bool,
}

impl PinKey {
    pub fn new(target: &str, sample: &super::features::Sample) -> Self {
        let host = if sample.raw_host.is_empty() {
            sample.ip.clone()
        } else {
            sample.raw_host.trim_end_matches('.').to_ascii_lowercase()
        };
        Self {
            target: target.into(),
            rule: sample.rule.clone(),
            host,
            port: sample.port,
            udp: sample.udp,
        }
    }

    #[cfg(test)]
    pub fn test(target: &str, udp: bool) -> Self {
        Self {
            target: target.into(),
            udp,
            ..Default::default()
        }
    }
}

type PinNames = Arc<[Arc<str>]>;
pub(super) struct Pin {
    names: PinNames,
    written: u64,
    touched: u64,
    refreshing: bool,
    sequence: u64,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Records {
    #[serde(default)]
    pub stability: HashMap<Arc<str>, (u8, u64)>,
    // This cache is derived from the current members and clock. Never restore stale scores.
    #[serde(skip)]
    pub prefetch: HashMap<String, HashMap<Arc<str>, f64>>,
    #[serde(default)]
    pub answer_hosts: HashMap<String, HashMap<Arc<str>, String>>,
    #[serde(default)]
    pub hosts: HashMap<String, HashMap<Arc<str>, super::ranking::Failure>>,
    #[serde(skip)]
    pub sites: HashMap<String, super::exits::Site>,
    #[serde(skip)]
    pub throttle: super::response::Throttle,
    #[serde(skip)]
    memory: f64,
    #[serde(skip)]
    target_limit: usize,
    #[serde(skip)]
    batch_limit: usize,
    #[serde(skip)]
    tick: u64,
    pub targets: HashMap<String, HashMap<Arc<str>, History>>,
    pub links: Links,
    pub exits: HashMap<Arc<str>, Label>,
    #[serde(skip)]
    pub(super) winners: HashMap<PinKey, Pin>,
    #[serde(skip)]
    pub doubts: super::doubt::Doubts,
    #[serde(skip)]
    pub trials: super::trial::Trials,
    // UDP endpoints whose last member never answered, until the given time.
    #[serde(skip)]
    pub(super) unanswered: HashMap<PinKey, (Arc<str>, u64, u64)>,
    // Last failure, length and start of the current burst.
    #[serde(skip)]
    pub flood: (u64, u32, u64),
    #[serde(skip)]
    pub next_cleanup: u64,
    #[serde(skip)]
    pub count: usize,
}
pub(super) struct FailureEvent<'a> {
    pub site: &'a str,
    pub target: &'a str,
    pub node: &'a Arc<str>,
    pub code: u8,
    pub udp: bool,
    pub now: u64,
    pub max: u32,
    pub limit: usize,
}
impl Records {
    /// Whether `doubt` can find anything.
    pub fn doubted(&self, place: &str, udp: bool) -> bool {
        self.doubts.contains(place) || !udp && self.trials.any()
    }
    /// When `node` last failed, for as long as that puts it last for `place`.
    pub fn doubt(&self, place: &str, udp: bool, node: &str, now: u64) -> Option<u64> {
        self.trials
            .since(node, now)
            .filter(|_| !udp)
            .or_else(|| self.doubts.since(place, node, now))
    }
    // A burst of failures, or one just before a network change, describes the
    // local network. Answers (code 2) come from a completed probe and stay.
    pub fn forget_failures(&mut self, since: u64) {
        self.doubts.forget(since);
        self.hosts.retain(|_, nodes| {
            nodes.retain(|_, f| !matches!(f.code, 3..=5) || f.last < since);
            !nodes.is_empty()
        });
    }
    // Give members condemned by a version 1 snapshot a fresh start.
    fn forgive(&mut self) {
        self.forget_failures(0);
        self.targets.retain(|_, nodes| {
            nodes.retain(|_, h| {
                for w in &mut h.weights {
                    if *w < super::weight::ALLOWED {
                        *w = 0.;
                    }
                }
                h.success > 0
            });
            !nodes.is_empty()
        });
    }
    /// Whether the last cleanup is long enough ago, or the clock was set back since.
    pub fn cleanup_due(&self, now: u64) -> bool {
        now >= self.next_cleanup || self.rewound(now)
    }
    fn rewound(&self, now: u64) -> bool {
        self.next_cleanup > now + CLEANUP + SKEW
    }
    // As a restart does. Winners stay, so that no site changes its exit for this.
    fn rewind(&mut self, now: u64) {
        self.doubts.clear();
        self.trials = Default::default();
        self.throttle = Default::default();
        self.unanswered.clear();
        self.sites.clear();
        self.flood = Default::default();
        for pin in self.winners.values_mut() {
            pin.written = pin.written.min(now);
        }
    }
    pub fn clean(&mut self, now: u64) {
        if self.rewound(now) {
            self.rewind(now);
        }
        for (_, until) in self.stability.values_mut() {
            if *until > now + UNSTABLE + SKEW {
                *until = 0;
            }
        }
        self.doubts.clean(now);
        self.trials.clean(now);
        self.unanswered.retain(|_, (_, until, _)| *until > now);
        self.hosts.retain(|_, m| {
            m.retain(|_, f| {
                f.last <= now + SKEW && (f.until > now || now.saturating_sub(f.last) <= 14400)
            });
            !m.is_empty()
        });
        self.answer_hosts.retain(|site, nodes| {
            let scope = Self::scope(site, false);
            nodes.retain(|n, _| {
                self.hosts
                    .get(&scope)
                    .and_then(|m| m.get(n))
                    .is_some_and(|h| h.code == 2 && h.until > now)
            });
            !nodes.is_empty()
        });
        self.sites
            .retain(|_, s| now.saturating_sub(s.updated) <= 21600);
        self.exits.retain(|_, v| {
            let at = v.at.max(v.tried);
            at <= now + SKEW && now.saturating_sub(at) <= WEEK
        });
        self.targets.retain(|_, nodes| {
            nodes.retain(|_, h| {
                h.last > 0
                    && h.last <= now + SKEW
                    && now.saturating_sub(h.last) <= WEEK
                    && h.weights.iter().all(|w| w.is_finite() && *w >= 0.)
            });
            !nodes.is_empty()
        });
        self.prefetch.clear();
        self.count = self.targets.values().map(HashMap::len).sum();
        if self.count > LIMIT {
            let mut list: Vec<_> = self
                .targets
                .iter()
                .flat_map(|(key, nodes)| {
                    nodes.iter().map(move |(name, h)| {
                        (
                            h.last,
                            h.success.saturating_add(h.failure),
                            key.clone(),
                            name.clone(),
                        )
                    })
                })
                .collect();
            list.sort_unstable();
            for (_, _, key, node) in list.into_iter().take(self.count - LIMIT * 9 / 10) {
                if let Some(nodes) = self.targets.get_mut(&key) {
                    nodes.remove(&node);
                    self.count -= 1;
                }
            }
            self.targets.retain(|_, v| !v.is_empty());
        }
        self.next_cleanup = now + CLEANUP;
    }
    pub fn scope(key: &str, udp: bool) -> String {
        format!("{}{key}", if udp { "u/" } else { "t/" })
    }
    // A block confirmation is distinct from an active exclusion. Errors
    // propagate to the rule only on confirmation, loss and low scores on
    // every event. A stalled host never adds a strike to a different rule.
    pub(super) fn mark_failure(&mut self, event: FailureEvent<'_>) -> bool {
        let FailureEvent {
            site,
            target,
            node,
            code,
            udp,
            now,
            max,
            limit,
        } = event;
        if code == 0 {
            return false;
        }
        let mut note = |key: &str| {
            let scope = Self::scope(key, udp);
            if self.hosts.len() >= LIMIT && !self.hosts.contains_key(&scope) {
                return false;
            }
            let map = self.hosts.entry(scope).or_default();
            if map.len() >= LIMIT && !map.contains_key(node) {
                return false;
            }
            map.entry(node.clone())
                .or_default()
                .note(code, now, udp, max)
                && !self.blocked(key, udp, limit, now)
        };
        let mut confirmed = note(site);
        if (confirmed || matches!(code, 4 | 5)) && !target.is_empty() && target != site {
            confirmed |= note(target);
        }
        confirmed
    }
    pub fn blocked(&self, site: &str, udp: bool, limit: usize, now: u64) -> bool {
        self.hosts.get(&Self::scope(site, udp)).is_some_and(|m| {
            m.values()
                .filter(|h| h.until > now && matches!(h.code, 3..=5))
                .count()
                > limit
        })
    }
    // Resolve the same scopes mark_failure writes, once per candidate list.
    pub(super) fn exclusions(
        &self,
        site: &str,
        target: &str,
        udp: bool,
        now: u64,
    ) -> impl Fn(&str) -> bool {
        let lookup = |key: &str| self.hosts.get(&Self::scope(key, udp));
        let site_map = lookup(site);
        let target_map = if target == site { None } else { lookup(target) };
        move |node| {
            [site_map, target_map]
                .into_iter()
                .flatten()
                .any(|map| map.get(node).is_some_and(|failure| failure.until > now))
        }
    }
    pub fn status(&self, site: &str, key: &str, node: &str, udp: bool, now: u64) -> bool {
        self.exclusions(site, key, udp, now)(node)
    }
    // A late failure or probe must not evict a different member's new win.
    pub fn unpin_member(&mut self, key: &PinKey, node: &str) {
        if self
            .winners
            .get(key)
            .is_some_and(|p| p.names.first().is_some_and(|n| &**n == node))
        {
            self.winners.remove(key);
        }
    }
    pub fn unpin_target(&mut self, target: &str, udp: bool, node: &str) {
        self.winners.retain(|k, p| {
            k.udp != udp || k.target != target || !p.names.first().is_some_and(|n| &**n == node)
        });
    }
    // Only corroborated exit restrictions span both networks (mihomo ExitWatcher).
    pub fn drop_exit_pins(&mut self, target: &str) {
        self.winners.retain(|k, _| k.target != target);
    }
    pub fn adjust(&mut self, usage: f64) -> usize {
        let change = (usage - self.memory).abs();
        let first = self.memory == 0.;
        self.memory = usage;
        if first || change > 0.05 {
            let factor = if usage > 0.9 { 0. } else { (1. - usage) * 0.5 };
            self.target_limit = 500 + (4500. * factor) as usize;
            self.batch_limit = 50 + (250. * factor) as usize;
            self.trim_pins();
        }
        self.batch_limit.max(50)
    }
    fn trim_pins(&mut self) {
        let cap = if self.target_limit == 0 {
            500 / 3
        } else {
            self.target_limit / 4
        };
        if self.winners.len() <= cap {
            return;
        }
        if let Some(key) = self
            .winners
            .iter()
            .min_by_key(|(_, p)| p.touched)
            .map(|(k, _)| k.clone())
        {
            self.winners.remove(&key);
        }
        if self.winners.len() > cap {
            let mut keys: Vec<_> = self
                .winners
                .iter()
                .map(|(k, p)| (p.touched, k.clone()))
                .collect();
            keys.sort_unstable();
            for (_, k) in keys.into_iter().take(self.winners.len() - cap) {
                self.winners.remove(&k);
            }
        }
    }
    pub fn store_history(&mut self, key: String, node: Arc<str>, history: History, now: u64) {
        // An observation can change either score's age. Discard just this
        // target's derived entries so they cannot mask a fresh model result.
        for udp in [false, true] {
            self.prefetch.remove(&Self::scope(&key, udp));
        }
        if self
            .targets
            .entry(key)
            .or_default()
            .insert(node, history)
            .is_none()
        {
            self.count += 1;
        }
        if self.count > LIMIT || self.cleanup_due(now) {
            self.clean(now);
        }
    }
    pub fn prefetch(&mut self, now: u64, member: impl Fn(&str) -> bool) {
        let mut active = Vec::new();
        for (key, rows) in &self.targets {
            for udp in [false, true] {
                if let Some(last) = rows
                    .values()
                    .filter(|h| h.protocol_weight(udp) > 0.)
                    .map(|h| h.last)
                    .max()
                {
                    active.push((last, key, udp));
                }
            }
        }
        active.sort_unstable_by(|a, b| b.cmp(a));
        let mut fresh = HashMap::new();
        for (_, key, udp) in active.into_iter().take(self.target_limit.max(500) / 2) {
            let Some(rows) = self.targets.get(key) else {
                continue;
            };
            let scope = Self::scope(key, udp);
            let mut weights = HashMap::new();
            for (n, h) in rows {
                let w = h.protocol_weight(udp) * super::weight::decay(h.last, now, 0.4);
                if w > 0. && member(n) {
                    let old = self
                        .prefetch
                        .get(&scope)
                        .and_then(|m| m.get(n))
                        .copied()
                        .filter(|v| *v > 0. && (w - *v).abs() / v <= 0.1);
                    weights.insert(n.clone(), old.unwrap_or(w));
                }
            }
            if !weights.is_empty() {
                fresh.insert(scope, weights);
            }
        }
        self.prefetch = fresh;
    }
    // Hits change LRU position but leave the expiry time intact. Serve stale
    // results until the background worker has recomputed the candidate list.
    pub fn lookup(&mut self, key: &PinKey, now: u64) -> (Option<PinNames>, bool) {
        let Some(p) = self.winners.get_mut(key) else {
            return (None, false);
        };
        self.tick = self.tick.wrapping_add(1);
        p.touched = self.tick;
        (Some(p.names.clone()), now.saturating_sub(p.written) >= 600)
    }
    #[cfg(test)]
    pub fn pin(&mut self, key: PinKey, node: &Arc<str>, now: u64) {
        self.pin_open(key, node, now, 0);
    }
    pub fn pin_open(&mut self, key: PinKey, node: &Arc<str>, now: u64, sequence: u64) {
        self.tick = self.tick.wrapping_add(1);
        if key.udp {
            if self.newer_silence(&key, now, sequence) {
                return;
            }
            self.unanswered.remove(&key);
        }
        if let Some(p) = self.winners.get_mut(&key) {
            // Concurrent tasks can enqueue their opening events out of order.
            if sequence < p.sequence {
                return;
            }
            if p.names.first() == Some(node) {
                p.sequence = sequence;
                p.touched = self.tick;
                return;
            }
        }
        self.winners.insert(
            key,
            Pin {
                names: Arc::from([node.clone()]),
                written: now,
                touched: self.tick,
                refreshing: false,
                sequence,
            },
        );
        self.trim_pins();
    }
    // Feedback for an earlier association may be queued after a later one.
    fn newer_silence(&self, key: &PinKey, now: u64, sequence: u64) -> bool {
        self.unanswered
            .get(key)
            .is_some_and(|(_, until, seq)| *until > now && *seq > sequence)
    }
    // Mirrors PinCache.NoReply. The next request to this UDP endpoint tries
    // another member first. Never penalize the node or undo a newer reply.
    pub fn no_reply(&mut self, key: PinKey, node: &Arc<str>, now: u64, sequence: u64) {
        if self.newer_silence(&key, now, sequence) {
            return;
        }
        if let Some(p) = self.winners.get(&key) {
            if p.sequence > sequence || p.names.first() != Some(node) {
                return;
            }
            self.winners.remove(&key);
        }
        if self.unanswered.len() >= LIMIT {
            self.unanswered.retain(|_, (_, until, _)| *until > now);
            if self.unanswered.len() >= LIMIT {
                return;
            }
        }
        self.unanswered
            .insert(key, (node.clone(), now + NO_REPLY_TTL, sequence));
    }
    pub fn unanswered(&self, key: &PinKey, now: u64) -> Option<Arc<str>> {
        self.unanswered
            .get(key)
            .filter(|(_, until, _)| *until > now)
            .map(|(node, _, _)| node.clone())
    }
    pub fn request_refresh(&mut self, key: &PinKey, send: impl FnOnce() -> bool) {
        if let Some(p) = self.winners.get_mut(key)
            && !p.refreshing
        {
            p.refreshing = send();
        }
    }
    pub fn refresh(&mut self, key: PinKey, now: u64, member: impl Fn(&str) -> bool) {
        let Some(p) = self.winners.get_mut(&key) else {
            return;
        };
        if !std::mem::take(&mut p.refreshing) || now.saturating_sub(p.written) < 600 {
            return;
        }
        let mut rows: Vec<_> =
            if let Some(pre) = self.prefetch.get(&Self::scope(&key.target, key.udp)) {
                pre.iter().map(|(n, w)| (n, *w)).collect()
            } else if let Some(nodes) = self.targets.get(&key.target) {
                nodes
                    .iter()
                    .map(|(n, h)| {
                        (
                            n,
                            h.protocol_weight(key.udp) * super::weight::decay(h.last, now, 0.4),
                        )
                    })
                    .collect()
            } else {
                return;
            };
        rows.retain(|(n, w)| *w > 0. && member(n));
        if !rows.is_empty() {
            rows.sort_unstable_by(|(a, x), (b, y)| y.total_cmp(x).then_with(|| a.cmp(b)));
            p.names = rows.into_iter().map(|(n, _)| n.clone()).collect();
            p.written = now;
        }
    }
    fn snapshot(&self) -> Self {
        Self {
            stability: self.stability.clone(),
            answer_hosts: self.answer_hosts.clone(),
            hosts: self.hosts.clone(),
            targets: self.targets.clone(),
            links: self.links.clone(),
            exits: self.exits.clone(),
            ..Default::default()
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    groups: HashMap<Arc<str>, Records>,
}
impl Snapshot {
    // The limit applies to the whole profile. A busy group must not permanently
    // prevent checkpoints for every other group. Compact only the disk copy.
    fn encode(mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let mut sink = Bounded {
                bytes: &mut bytes,
                limit,
            };
            match serde_json::to_writer(&mut sink, &self) {
                Ok(()) => return Ok(bytes),
                Err(error) if error.io_error_kind() == Some(io::ErrorKind::FileTooLarge) => {}
                Err(error) => return Err(error.into()),
            }
            let mut trimmed = false;
            for group in self.groups.values_mut() {
                // Discard older targets first, retaining each group's most recent one.
                let mut ages: Vec<_> = group
                    .targets
                    .iter()
                    .map(|(key, nodes)| {
                        (
                            nodes.values().map(|h| h.last).max().unwrap_or(0),
                            key.clone(),
                        )
                    })
                    .collect();
                if ages.len() > 1 {
                    ages.sort_unstable();
                    let count = ages.len().div_ceil(4);
                    for (_, key) in ages.into_iter().take(count) {
                        group.targets.remove(&key);
                    }
                    trimmed = true;
                }
            }
            if !trimmed {
                // Auxiliary failure/ASN metadata alone can exceed the cap.
                for group in self.groups.values_mut() {
                    let targets = std::mem::take(&mut group.targets);
                    *group = Records {
                        targets,
                        ..Default::default()
                    };
                }
                bytes.clear();
                serde_json::to_writer(
                    Bounded {
                        bytes: &mut bytes,
                        limit,
                    },
                    &self,
                )?;
                return Ok(bytes);
            }
        }
    }
}

struct Bounded<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
}
impl io::Write for Bounded<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct State {
    pub groups: HashMap<Arc<str>, Mutex<Records>>,
    file: String,
    // Serializes only feedback from overlapping generations, never the relay.
    pub update: Mutex<()>,
    // Only a network change retires feedback from earlier profile loads.
    pub min_generation: AtomicU64,
    writer: Mutex<()>,
}
fn identity(profile: &Profile) -> String {
    let mut hash = Sha256::new();
    for p in &profile.proxies {
        hash.update(format!(
            "{:?}",
            (&p.name, p.kind.type_name(), p.kind.server())
        ));
    }
    for p in &profile.proxy_providers {
        hash.update(p.name.as_bytes());
        if let Some(url) = p.raw.get("url").and_then(|v| v.as_str()) {
            hash.update(url.as_bytes());
        }
        if let Some(path) = p.raw.get("path").and_then(|v| v.as_str()) {
            hash.update(path.as_bytes());
        }
    }
    for g in &profile.groups {
        hash.update(format!(
            "{:?}",
            (
                &g.name,
                g.kind == concord_config::group::GroupKind::Smart,
                &g.proxies,
                &g.use_providers,
                g.prefer_asn
            )
        ));
    }
    use std::fmt::Write as _;
    let mut name = String::from("smart-");
    for byte in hash.finalize() {
        let _ = write!(name, "{byte:02x}");
    }
    name.push_str(".json");
    name
}
impl State {
    // Called on the profile builder's blocking thread. Overlapping generations
    // share the same state and write lock until both queues have drained.
    pub fn open(profile: &Profile, home: &HomeDir, now: u64) -> Arc<Self> {
        let file = identity(profile);
        let key = home.root().join(&file);
        let mut active = lock(&ACTIVE);
        active.retain(|_, w| w.strong_count() > 0);
        if let Some(s) = active.get(&key).and_then(Weak::upgrade) {
            return s;
        }
        let mut data = home
            .read_bounded(&file, MAX_FILE)
            .ok()
            .and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok())
            .filter(|v| matches!(v.version, 1 | VERSION))
            .map(|mut v| {
                if v.version < VERSION {
                    v.groups.values_mut().for_each(Records::forgive);
                }
                v.groups
            })
            .unwrap_or_default();
        let groups = profile
            .groups
            .iter()
            .filter(|g| g.kind == concord_config::group::GroupKind::Smart)
            .map(|g| {
                let mut records = data.remove(g.name.as_str()).unwrap_or_default();
                records.clean(now);
                records.links.rebuild();
                (Arc::from(g.name.as_str()), Mutex::new(records))
            })
            .collect();
        let state = Arc::new(Self {
            groups,
            file,
            update: Mutex::new(()),
            min_generation: AtomicU64::new(0),
            writer: Mutex::new(()),
        });
        active.insert(key, Arc::downgrade(&state));
        state
    }
    pub fn save(&self, home: &HomeDir) -> io::Result<()> {
        let _write = lock(&self.writer);
        let groups = self
            .groups
            .iter()
            .map(|(name, s)| (name.clone(), lock(s).snapshot()))
            .collect();
        let bytes = Snapshot {
            version: VERSION,
            groups,
        }
        .encode(MAX_FILE as usize)?;
        home.write_private(&self.file, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::learning::tests::CONFIG;
    use super::*;
    use crate::tests::profile;

    #[test]
    fn same_config_shares_only_while_live_and_bad_snapshots_are_recoverable() {
        let tmp = tempfile::tempdir().unwrap();
        let home = HomeDir::new(tmp.path());
        let p = profile(CONFIG);
        let other = profile(
            &CONFIG
                .replace("name: a,", "name: another,")
                .replace("[a,b]", "[another,b]"),
        );
        let file = identity(&p);
        home.write_private(&file, b"{truncated").unwrap();
        let s = State::open(&p, &home, 100);
        assert!(Arc::ptr_eq(&s, &State::open(&p, &home, 101)));
        assert!(!Arc::ptr_eq(&s, &State::open(&other, &home, 101)));
        let mut rec = lock(s.groups.get("s").unwrap());
        assert!(rec.targets.is_empty());
        rec.pin(PinKey::test("site", true), &"b".into(), 100);
        rec.targets.entry("site".into()).or_default().insert(
            "a".into(),
            History {
                last: 100,
                success: 8,
                ..Default::default()
            },
        );
        drop(rec);
        s.save(&home).unwrap();
        drop(s);
        let s = State::open(&p, &home, 100 + WEEK);
        let rec = lock(s.groups.get("s").unwrap());
        assert!(rec.winners.is_empty());
        assert_eq!(rec.count, 1);
        drop(rec);
        drop(s);
        let expired = State::open(&p, &home, 101 + WEEK);
        assert!(lock(expired.groups.get("s").unwrap()).targets.is_empty());
        drop(expired);
        home.write_private(&file, br#"{"version":9,"groups":{}}"#)
            .unwrap();
        let new = State::open(&p, &home, 101);
        assert!(lock(new.groups.get("s").unwrap()).targets.is_empty());
    }
    #[test]
    fn fresh_history_supersedes_prefetch_and_compaction_preserves_recent_targets() {
        let mut r = Records::default();
        for at in 1..=12 {
            r.store_history(
                at.to_string(),
                "a".into(),
                History {
                    last: at,
                    weights: [1., 2.],
                    ..Default::default()
                },
                at,
            );
        }
        r.prefetch(12, |_| true);
        assert!(r.prefetch.contains_key("t/12"));
        r.store_history(
            "12".into(),
            "a".into(),
            History {
                last: 13,
                weights: [3., 2.],
                ..Default::default()
            },
            13,
        );
        assert!(!r.prefetch.contains_key("t/12") && !r.prefetch.contains_key("u/12"));
        assert!(r.prefetch.contains_key("t/11"));
        let snap = Snapshot {
            version: 1,
            groups: HashMap::from([("s".into(), r.snapshot()), ("t".into(), r.snapshot())]),
        };
        let limit = serde_json::to_vec(&snap).unwrap().len() / 2;
        let bytes = snap.encode(limit).unwrap();
        assert!(bytes.len() <= limit);
        let restored: Snapshot = serde_json::from_slice(&bytes).unwrap();
        for g in restored.groups.values() {
            assert!(g.prefetch.is_empty());
            assert!(!g.targets.contains_key("1"));
            assert_eq!(g.targets["12"]["a"].weights, [3., 2.]);
        }
        assert_eq!(r.count, 12);
    }

    #[test]
    fn local_failures_are_taken_back_and_silence_yields_to_newer_replies() {
        let mut r = Records::default();
        let (a, b): (Arc<str>, Arc<str>) = ("a".into(), "b".into());
        for (node, code, now) in [(&a, 4, 100), (&b, 4, 200), (&b, 2, 100)] {
            r.mark_failure(FailureEvent {
                site: if code == 2 { "answered" } else { "site" },
                target: "",
                node,
                code,
                udp: false,
                now,
                max: 5,
                limit: 2,
            });
        }
        r.forget_failures(150);
        assert!(r.status("site", "", "a", false, 201));
        assert!(!r.status("site", "", "b", false, 201));
        for (name, success, weight) in [("a", 0, 0.2), ("b", 3, 0.2), ("c", 3, 0.9)] {
            r.targets.entry("rule".into()).or_default().insert(
                name.into(),
                History {
                    success,
                    weights: [weight, 0.],
                    ..Default::default()
                },
            );
        }
        r.forgive();
        assert!(!r.status("site", "", "a", false, 201));
        assert!(r.hosts.contains_key("t/answered"));
        assert!(!r.targets["rule"].contains_key("a"));
        assert_eq!(r.targets["rule"]["b"].weights, [0., 0.]);
        assert_eq!(r.targets["rule"]["c"].weights, [0.9, 0.]);

        let key = PinKey::test("q", true);
        r.pin_open(key.clone(), &a, 300, 5);
        r.no_reply(key.clone(), &a, 301, 4);
        r.no_reply(key.clone(), &b, 301, 9);
        assert!(r.lookup(&key, 301).0.is_some() && r.unanswered(&key, 301).is_none());
        r.no_reply(key.clone(), &a, 301, 5);
        r.pin_open(key.clone(), &b, 302, 4);
        r.no_reply(key.clone(), &b, 302, 3);
        assert!(r.lookup(&key, 302).0.is_none());
        assert_eq!(r.unanswered(&key, 302), Some(a));
        assert_eq!(r.unanswered(&key, 331), None);
        r.pin_open(key.clone(), &b, 303, 6);
        assert_eq!(r.unanswered(&key, 304), None);
    }

    #[test]
    fn capacity_eviction_favors_recent_targets() {
        let mut r = Records::default();
        for at in 1..=LIMIT + 1 {
            r.targets.entry(at.to_string()).or_default().insert(
                "a".into(),
                History {
                    last: at as u64,
                    ..Default::default()
                },
            );
        }
        r.clean((LIMIT + 1) as u64);
        assert!(r.count <= LIMIT);
        assert!(!r.targets.contains_key("1"));
        assert!(r.targets.contains_key(&(LIMIT + 1).to_string()));
    }

    #[test]
    fn late_feedback_cannot_replace_the_newer_exit() {
        let mut r = Records::default();
        r.pin_open(PinKey::test("site", false), &"new".into(), 100, 10);
        r.pin_open(PinKey::test("site", false), &"old".into(), 101, 9);
        r.pin_open(PinKey::test("site", true), &"udp".into(), 101, 8);
        assert_eq!(
            &*r.lookup(&PinKey::test("site", false), 102).0.unwrap()[0],
            "new"
        );
        assert_eq!(
            &*r.lookup(&PinKey::test("site", true), 102).0.unwrap()[0],
            "udp"
        );
    }
    #[test]
    fn times_noted_by_a_clock_that_ran_ahead_do_not_outlive_it() {
        let real = 1_700_000_000;
        let ahead = real + 30 * 86400;
        let node: Arc<str> = "a".into();
        let fail = |r: &mut Records, now| {
            r.mark_failure(FailureEvent {
                site: "site",
                target: "site",
                node: &node,
                code: 4,
                udp: false,
                now,
                max: 5,
                limit: 3,
            });
            r.stability.insert(node.clone(), (2, now + UNSTABLE));
        };
        let restored = |r: &Records| -> Records {
            serde_json::from_slice(&serde_json::to_vec(r).unwrap()).unwrap()
        };
        let mut r = Records::default();
        fail(&mut r, ahead);
        r.exits.insert(
            node.clone(),
            Label {
                at: ahead,
                ..Label::default()
            },
        );
        // Loaded after a restart with the right time.
        let mut loaded = restored(&r);
        loaded.clean(real);
        assert!(!loaded.status("site", "site", "a", false, real));
        // The grade survives, only the hold does not.
        assert_eq!(loaded.stability["a"], (2, 0));
        assert!(loaded.exits.is_empty());

        // Set back while it runs.
        r.clean(ahead);
        let pin = PinKey::test("site", false);
        r.pin(pin.clone(), &node, ahead);
        r.doubts.unanswered("site", &node, ahead, ahead);
        assert!(!r.cleanup_due(ahead + 1));
        assert!(!r.cleanup_due(ahead - SKEW));
        assert!(r.cleanup_due(real));
        r.clean(real);
        assert!(!r.cleanup_due(real + 1));
        assert!(!r.status("site", "site", "a", false, real));
        assert!(!r.doubted("site", false));
        let (names, expired) = r.lookup(&pin, real + 600);
        assert_eq!(names.unwrap().first(), Some(&node));
        assert!(expired);

        // A right clock keeps all of it, for as long as it was meant to last.
        let mut r = Records::default();
        fail(&mut r, real);
        for now in [real - 60, real, real + 700] {
            let mut r = restored(&r);
            r.clean(now);
            assert!(r.status("site", "site", "a", false, now));
            assert!(r.stability["a"].1 > now);
        }
    }
    #[test]
    fn stale_refresh_keeps_new_winner_and_separates_networks() {
        let mut r = Records::default();
        assert_eq!(r.adjust(0.5), 112);
        assert_eq!(r.adjust(0.53), 112);
        assert_eq!(r.adjust(0.91), 50);
        r.pin(PinKey::test("site", false), &"old".into(), 100);
        for (name, w) in [("b", 2.), ("a", 1.), ("c", 2.)] {
            r.targets.entry("site".into()).or_default().insert(
                name.into(),
                History {
                    last: 100,
                    weights: [w, 0.],
                    ..Default::default()
                },
            );
        }
        r.clean(700);
        r.prefetch(700, |_| true);
        assert!(!r.prefetch.contains_key("u/site"));
        assert!(r.lookup(&PinKey::test("site", false), 700).1);
        r.request_refresh(&PinKey::test("site", false), || true);
        r.request_refresh(&PinKey::test("site", false), || panic!("duplicate"));
        r.refresh(PinKey::test("site", false), 700, |_| true);
        assert_eq!(
            &*r.lookup(&PinKey::test("site", false), 701).0.unwrap(),
            &[Arc::<str>::from("b"), "c".into(), "a".into()]
        );
        r.request_refresh(&PinKey::test("site", false), || true);
        r.pin(PinKey::test("site", false), &"a".into(), 1301);
        r.refresh(PinKey::test("site", false), 1301, |_| true);
        assert_eq!(
            &*r.lookup(&PinKey::test("site", false), 1302).0.unwrap(),
            &[Arc::<str>::from("a")]
        );
    }
}
