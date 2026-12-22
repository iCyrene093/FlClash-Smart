// SPDX-License-Identifier: GPL-3.0-or-later
//! Tells a dead member from a local outage when every connection fails. The reference takes a
//! dense run of failures for an outage and learns nothing until one succeeds, so a group whose
//! traffic all goes through a dead member stays on it. Here a few of the connections go through
//! other members meanwhile, and nothing is learned from where they went. Once the usual member
//! gets a reply it was an outage and all is as before. Only when it keeps failing, twice over,
//! after others got replies is it put last. TCP only.
use concord_common::ConnRecord;
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash},
    sync::{Arc, atomic::Ordering},
};

/// One connection in this many tries another member, and no more than so many a second.
const SHARE: u64 = 4;
const SCOUTS: usize = 2;
/// Failures without a reply after others got one that count as once, and how often it takes.
/// Once can be an outage that came back.
const MISSES: usize = 3;
const ROUNDS: usize = 2;
/// How long a dead member stays last, by how many times in a row it was found so.
const STEPS: [u64; 4] = [120, 900, 14400, 86400];
const DAY: u64 = 86400;
/// How long a trial lasts without any traffic.
const STALE: u64 = 600;
/// A connection picked during a trial can finish its dial this much later.
const DIALING: u64 = 6;
const WATCHED: usize = 256;
const SENT: usize = 4096;
/// Connections without a reply in a row that start a trial.
const SILENT: usize = 50;

struct Trial {
    began: u64,
    last: u64,
    /// The member that carried the traffic.
    usual: Arc<str>,
    /// When each member failed last.
    failed: HashMap<Arc<str>, u64>,
    /// Another member got a reply here, after the failures counted before.
    heard: Option<u64>,
    misses: usize,
    rounds: usize,
}
struct Dead {
    at: u64,
    until: u64,
    strikes: usize,
    misses: usize,
}
#[derive(Default)]
pub struct Trials {
    now: Option<Trial>,
    /// The current or last trial: when it began and ended, and which site it sent where.
    past: (u64, u64),
    sent: HashSet<(String, Arc<str>)>,
    /// The connections that try another member in this second.
    scouts: (u64, Vec<u64>),
    dead: HashMap<Arc<str>, Dead>,
    /// Connections that ended without a reply since the last one with.
    silent: usize,
    /// When the latest connection that got a reply was opened.
    heard: u64,
    /// Connections open during the trial. A reply counts as it arrives.
    open: Vec<(Arc<str>, u64, Arc<ConnRecord>)>,
}

impl Trials {
    /// Whether `since` can find anything.
    pub fn any(&self) -> bool {
        !self.dead.is_empty()
    }
    /// Whether the connection `flow` identifies is one that tries another member.
    pub fn scout(&mut self, flow: impl Hash, now: u64) -> bool {
        if self.now.is_none() {
            return false;
        }
        let id = BuildHasherDefault::<DefaultHasher>::default().hash_one((flow, now));
        let (at, ids) = &mut self.scouts;
        if *at != now {
            *at = now;
            ids.clear();
        }
        // The same connection can ask more than once.
        if !ids.contains(&id) && id % SHARE == 0 && ids.len() < SCOUTS {
            ids.push(id);
        }
        ids.contains(&id)
    }
    /// Puts another member first in `order` for a scout of `site`, whose own choice was failing:
    /// one that did not fail yet, or else the one that failed the longest ago. `members` holds
    /// `None` for those that cannot be used.
    pub fn send(&mut self, site: &str, members: &[Option<Arc<str>>], order: &mut Vec<usize>) {
        let Some(trial) = &self.now else {
            return;
        };
        let name = |i: usize| members.get(i).and_then(Option::as_ref);
        let failed = |i: usize| name(i).and_then(|n| trial.failed.get(n)).copied();
        let Some(first) = order.first().copied().filter(|&i| failed(i).is_some()) else {
            return;
        };
        let Some(other) = order
            .iter()
            .copied()
            .chain(0..members.len())
            .filter(|&i| i != first && name(i).is_some())
            .min_by_key(|&i| failed(i).unwrap_or(0))
        else {
            return;
        };
        if let Some(name) = name(other)
            && self.sent.len() < SENT
        {
            self.sent.insert((site.to_owned(), name.clone()));
            order.retain(|&i| i != other);
            order.insert(0, other);
        }
    }
    /// When `node` last failed, for as long as that puts it last.
    pub fn since(&self, node: &str, now: u64) -> Option<u64> {
        let dead = self.dead.get(node)?;
        (now < dead.until).then_some(dead.at)
    }
    /// Whether every one of `nodes` failed in the current trial.
    pub fn exhausted<'a>(&self, mut nodes: impl Iterator<Item = &'a str>) -> bool {
        self.now
            .as_ref()
            .is_some_and(|t| nodes.all(|n| t.failed.contains_key(n)))
    }
    /// Every connection failed for a while, the last one through `node`. As long as some of them
    /// had got a reply before, the members did work.
    pub fn begin(&mut self, node: &Arc<str>, now: u64) {
        if self.now.is_none() && self.silent >= SILENT {
            self.past = (now, now);
            self.sent.clear();
            self.now = Some(Trial {
                began: now,
                last: now,
                usual: node.clone(),
                failed: HashMap::from([(node.clone(), now)]),
                heard: None,
                misses: 0,
                rounds: 0,
            });
        }
    }
    /// Keeps an eye on a connection that just opened. Returns whether a trial sent it there.
    pub fn opened(
        &mut self,
        site: &str,
        node: &Arc<str>,
        start: u64,
        record: &Arc<ConnRecord>,
    ) -> bool {
        if self.now.is_some() && self.open.len() < WATCHED {
            self.open.push((node.clone(), start, record.clone()));
        }
        self.sent(site, node, start)
    }
    /// Whether a trial sent a connection of `site` opened at `start` to `node`.
    pub fn sent(&self, site: &str, node: &Arc<str>, start: u64) -> bool {
        let (began, ended) = self.past;
        !self.sent.is_empty()
            && start >= began
            && (self.now.is_some() || start <= ended.saturating_add(DIALING))
            && self.sent.contains(&(site.to_owned(), node.clone()))
    }
    fn end(&mut self, now: u64) -> Option<Trial> {
        let trial = self.now.take()?;
        self.past = (trial.began, now);
        self.open.clear();
        Some(trial)
    }
    /// Looks for replies on open connections. Returns whether that ended a trial.
    pub fn settle(&mut self, now: u64) -> bool {
        let Some(trial) = &self.now else {
            return false;
        };
        if now.saturating_sub(trial.last) > STALE {
            self.end(now);
            return true;
        }
        let mut replied = Vec::new();
        self.open.retain(|(node, start, record)| {
            let heard = record.download.load(Ordering::Relaxed) > 0;
            if heard {
                replied.push((node.clone(), *start));
            }
            !heard && !record.is_closed()
        });
        let mut ended = false;
        for (node, start) in replied {
            ended |= self.replied(&node, start, now);
        }
        ended
    }
    /// A connection opened at `start` got a reply. Returns whether that ended a trial.
    pub fn replied(&mut self, node: &Arc<str>, start: u64, now: u64) -> bool {
        self.heard = self.heard.max(start);
        self.silent = 0;
        if self.dead.get(node).is_some_and(|d| start >= d.at) {
            self.dead.remove(node);
        }
        let Some(trial) = &mut self.now else {
            return false;
        };
        if start < trial.began {
            return false;
        }
        if trial.usual == *node {
            self.end(now);
            return true;
        }
        trial.failed.remove(node);
        if trial.heard.is_none() && trial.failed.get(&trial.usual).is_none_or(|at| start >= *at) {
            trial.heard = Some(now);
        }
        false
    }
    /// A connection opened at `start` failed without a reply. Returns whether that is all there
    /// is to learn from it.
    pub fn failed(&mut self, node: &Arc<str>, start: u64, now: u64) -> bool {
        self.silent = self.silent.saturating_add(1);
        if let Some(trial) = &mut self.now {
            trial.last = now;
            let at = trial.failed.entry(node.clone()).or_insert(now);
            if start >= *at {
                *at = now;
            }
            if trial.usual != *node || trial.heard.is_none_or(|heard| start < heard) {
                return true;
            }
            trial.misses += 1;
            if trial.misses < MISSES {
                return true;
            }
            // The next reply has to come on a connection opened after this.
            trial.failed.insert(node.clone(), now);
            trial.misses = 0;
            trial.heard = None;
            trial.rounds += 1;
            if trial.rounds >= ROUNDS {
                // The network works, so the others that failed meanwhile are no better.
                for (name, _) in self.end(now).into_iter().flat_map(|t| t.failed) {
                    self.bury(name, now);
                }
            }
            return true;
        }
        let Some(dead) = self.dead.get_mut(node) else {
            return false;
        };
        if start < dead.until {
            // Opened before that was known, or there was nobody else to send it to.
            return true;
        }
        dead.misses += 1;
        if dead.misses >= MISSES && self.heard > dead.at {
            self.bury(node.clone(), now);
        }
        true
    }
    fn bury(&mut self, node: Arc<str>, now: u64) {
        let strikes = self.dead.get(&node).map_or(0, |d| d.strikes + 1);
        let step = STEPS.get(strikes).or(STEPS.last());
        self.dead.insert(
            node,
            Dead {
                at: now,
                until: now + step.copied().unwrap_or(DAY),
                strikes,
                misses: 0,
            },
        );
    }
    pub fn clean(&mut self, now: u64) {
        self.dead.retain(|_, d| now.saturating_sub(d.until) <= DAY);
        self.settle(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SITE: &str = "*.example.org";

    fn name(i: usize) -> Arc<str> {
        format!("n{i}").into()
    }
    /// A burst of connections every second. Everybody picks the first member that is not last.
    /// Returns how many went through each member, per second.
    fn drive(
        trials: &mut Trials,
        from: u64,
        seconds: u64,
        works: impl Fn(usize, u64) -> bool,
    ) -> Vec<Vec<usize>> {
        let names: Vec<_> = (0..4).map(name).collect();
        let members: Vec<_> = names.iter().cloned().map(Some).collect();
        (from..from + seconds)
            .map(|now| {
                let mut used = vec![0; 4];
                let picks: Vec<_> = (0..60u64)
                    .map(|flow| {
                        let mut order: Vec<_> = (0..4).collect();
                        order.sort_by_key(|&i| trials.since(&names[i], now));
                        if trials.scout(flow, now) {
                            trials.send(SITE, &members, &mut order);
                        }
                        order[0]
                    })
                    .collect();
                for i in picks {
                    used[i] += 1;
                    if works(i, now) {
                        trials.replied(&names[i], now, now);
                    } else if !trials.failed(&names[i], now, now) {
                        trials.begin(&names[i], now);
                    }
                }
                used
            })
            .collect()
    }

    #[test]
    fn a_dead_member_gives_way_and_gets_its_turn_again() {
        let mut trials = Trials::default();
        drive(&mut trials, 1000, 5, |_, _| true);
        let used = drive(&mut trials, 1005, 60, |i, _| i != 0);
        let moved = used.iter().position(|u| u[0] == 0).unwrap();
        assert!(moved <= 10, "{moved}");
        assert!(used[moved..].iter().all(|u| u[1] == 60));
        // It is tried again later, and stays once it works.
        let used = drive(&mut trials, 1300, 20, |_, _| true);
        assert!(used.iter().all(|u| u[0] == 60));
        assert!(!trials.any());
    }

    #[test]
    fn an_outage_moves_nobody() {
        for outage in [3, 30, 900] {
            let mut trials = Trials::default();
            drive(&mut trials, 1000, 5, |_, _| true);
            let used = drive(&mut trials, 1005, outage, |_, _| false);
            assert!(used.iter().all(|u| u[0] >= 60 - SCOUTS));
            let used = drive(&mut trials, 1005 + outage, 5, |_, _| true);
            assert!(used[0][0] >= 60 - SCOUTS);
            assert!(used[1..].iter().all(|u| u[0] == 60));
        }
        // One that keeps coming back for a moment is no different.
        let mut trials = Trials::default();
        let used = drive(&mut trials, 1000, 600, |_, now| now % 7 == 0);
        assert!(used.iter().all(|u| u[0] >= 60 - SCOUTS));
    }

    #[test]
    fn only_what_a_trial_sent_is_left_out() {
        let mut trials = Trials::default();
        let usual = name(0);
        for _ in 0..SILENT {
            assert!(!trials.failed(&usual, 100, 101));
        }
        trials.begin(&usual, 101);
        let members = [Some(name(0)), None, Some(name(2))];
        let mut order = vec![0];
        trials.send(SITE, &members, &mut order);
        assert_eq!(order, [2, 0]);
        assert!(trials.sent(SITE, &name(2), 102));
        assert!(!trials.sent(SITE, &name(2), 100));
        assert!(!trials.sent("*.example.net", &name(2), 102));
        // The choice of a site that did not fail is a test of its own.
        let mut order = vec![2, 0];
        trials.send("*.example.net", &members, &mut order);
        assert_eq!(order, [2, 0]);
        assert!(trials.exhausted(["n0"].into_iter()));
        assert!(!trials.exhausted(["n0", "n2"].into_iter()));
        assert!(trials.replied(&usual, 103, 104));
        assert!(trials.sent(SITE, &name(2), 104 + DIALING));
        assert!(!trials.sent(SITE, &name(2), 105 + DIALING));
        // Replies in between mean that the members work.
        for _ in 0..SILENT {
            trials.failed(&usual, 200, 201);
            trials.replied(&usual, 199, 201);
        }
        trials.begin(&usual, 201);
        assert!(!trials.exhausted(["n0"].into_iter()));
    }
}
