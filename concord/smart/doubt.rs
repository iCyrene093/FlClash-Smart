// SPDX-License-Identifier: GPL-3.0-or-later
//! Members a site gave no reply through. The reference counts failures per member and stops
//! excluding once a third of the group is out, and a rare request never reaches its count, so
//! either way a site can stay on a member that no longer reaches it. Here one unanswered
//! connection puts the member last until another one has been tried, whatever the traffic.
use std::{collections::HashMap, sync::Arc};

const LIMIT: usize = 4096;
/// How long a member stays last once the site has answered through another one, by how many
/// times in a row it failed while others worked.
const BACKOFF: [u64; 3] = [900, 14400, 86400];

#[derive(Clone, Copy, Debug)]
struct Doubt {
    /// The end of the last unanswered connection.
    at: u64,
    /// Not last anymore from here on, once `blamed`.
    until: u64,
    strikes: u8,
    /// Another member got a reply since, so the site itself was up.
    blamed: bool,
}
impl Doubt {
    fn holds(&self, now: u64) -> bool {
        !self.blamed || now < self.until
    }
}
/// The member a site last answered through. One lost reply between good ones is common, and
/// changing the exit for it would do more harm than the retry.
struct Proven {
    node: Arc<str>,
    at: u64,
    /// The end of the last connection without a reply since, and how many there were in a row.
    missed: Option<(u64, usize)>,
}
/// How long a reply speaks for its member.
const PROVEN: u64 = 600;
#[derive(Default)]
pub struct Doubts {
    sites: HashMap<String, HashMap<Arc<str>, Doubt>>,
    proven: HashMap<String, Proven>,
}

impl Doubts {
    pub fn clear(&mut self) {
        self.sites.clear();
        self.proven.clear();
    }
    pub fn contains(&self, site: &str) -> bool {
        self.sites.contains_key(site)
    }
    /// Drops what was learned from `since` on, when the local network turns out to be at fault.
    pub fn forget(&mut self, since: u64) {
        self.retain(|d| d.at < since);
        for proven in self.proven.values_mut() {
            proven.missed = proven.missed.filter(|&(at, _)| at < since);
        }
    }
    pub fn clean(&mut self, now: u64) {
        self.retain(|d| now.saturating_sub(d.until.max(d.at)) <= 86400);
        self.proven
            .retain(|_, p| now.saturating_sub(p.at) <= PROVEN);
    }
    fn retain(&mut self, keep: impl Fn(&Doubt) -> bool) {
        self.sites.retain(|_, nodes| {
            nodes.retain(|_, d| keep(d));
            !nodes.is_empty()
        });
    }
    /// When `node` last failed `site`, for as long as that puts it last.
    pub fn since(&self, site: &str, node: &str, now: u64) -> Option<u64> {
        let d = self.sites.get(site)?.get(node)?;
        d.holds(now).then_some(d.at)
    }
    /// A connection opened at `start` ended without any reply.
    pub fn unanswered(&mut self, site: &str, node: &Arc<str>, start: u64, now: u64) {
        if let Some(proven) = self.proven.get_mut(site)
            && proven.node == *node
            && now.saturating_sub(proven.at) <= PROVEN
        {
            // The more members look bad, the likelier the site itself is, and the less a change
            // would help.
            let others = self.sites.get(site).map_or(0, |nodes| {
                nodes.values().filter(|d| d.holds(now)).take(2).count()
            });
            let count = match proven.missed {
                Some((at, _)) if start < at => return,
                Some((_, count)) => count + 1,
                None => 1,
            };
            proven.missed = Some((now, count));
            if count < 2 + others {
                return;
            }
        }
        if self.sites.len() >= LIMIT && !self.sites.contains_key(site) {
            self.clean(now);
            if self.sites.len() >= LIMIT {
                return;
            }
        }
        let nodes = self.sites.entry(site.to_owned()).or_default();
        let room = nodes.len() < LIMIT;
        match nodes.get_mut(node) {
            // Opened before the last failure was known, so it adds nothing to it.
            Some(d) if start < d.at => {}
            Some(d) => {
                d.strikes = d.strikes.saturating_add(u8::from(d.blamed));
                d.at = now;
                d.blamed = false;
            }
            None if room => {
                nodes.insert(
                    node.clone(),
                    Doubt {
                        at: now,
                        until: 0,
                        strikes: 0,
                        blamed: false,
                    },
                );
            }
            None => {}
        }
    }
    /// A connection opened at `start` got a reply.
    pub fn answered(&mut self, site: &str, node: &Arc<str>, start: u64, now: u64) {
        if let Some(proven) = self.proven.get_mut(site) {
            if proven.at <= start {
                *proven = Proven {
                    node: node.clone(),
                    at: now,
                    missed: None,
                };
            }
        } else {
            if self.proven.len() >= LIMIT {
                self.proven
                    .retain(|_, p| now.saturating_sub(p.at) <= PROVEN);
            }
            if self.proven.len() < LIMIT {
                self.proven.insert(
                    site.to_owned(),
                    Proven {
                        node: node.clone(),
                        at: now,
                        missed: None,
                    },
                );
            }
        }
        let Some(nodes) = self.sites.get_mut(site) else {
            return;
        };
        if nodes.get(node).is_some_and(|d| d.at <= start) {
            nodes.remove(node);
        }
        for (name, d) in nodes.iter_mut() {
            if name != node && d.at <= start && !d.blamed {
                d.blamed = true;
                let step = usize::from(d.strikes).min(BACKOFF.len() - 1);
                d.until = now + BACKOFF.get(step).copied().unwrap_or(86400);
            }
        }
        if nodes.is_empty() {
            self.sites.remove(site);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SITE: &str = "*.example.org";

    /// One request every `step` seconds for `requests` requests, always through the member that
    /// failed least recently among the best ones. Returns who carried each.
    fn drive(
        members: usize,
        step: u64,
        requests: u64,
        ok: impl Fn(usize, u64) -> bool,
    ) -> Vec<usize> {
        let names: Vec<Arc<str>> = (0..members).map(|i| Arc::from(format!("n{i}"))).collect();
        let mut doubts = Doubts::default();
        (0..requests)
            .map(|i| {
                let now = 1_000_000 + i * step;
                let pick = (0..members)
                    .min_by_key(|&n| (doubts.since(SITE, &names[n], now).unwrap_or(0), n))
                    .unwrap();
                if ok(pick, i) {
                    doubts.answered(SITE, &names[pick], now, now + 1);
                } else {
                    doubts.unanswered(SITE, &names[pick], now, now + 1);
                }
                pick
            })
            .collect()
    }

    #[test]
    fn the_only_working_member_is_found_at_any_request_rate() {
        for members in [2, 6, 12] {
            for step in [5, 120, 4000, 40_000] {
                let picks = drive(members, step, 400, |n, _| n == members - 1);
                assert_eq!(picks[members - 1], members - 1, "every {step}s");
                let failed = picks.iter().filter(|&&n| n != members - 1).count();
                // At most one try per member and day after the first round.
                let days = (400 * step / 86400) as usize + 4;
                assert!(
                    failed <= (members - 1) * days,
                    "{failed} of 400 every {step}s"
                );
            }
        }
    }

    #[test]
    fn a_site_that_is_down_for_everyone_condemns_nobody() {
        // Down for 100 requests, then back: the preferred member returns within its first step.
        let picks = drive(4, 30, 400, |_, i| i >= 100);
        assert_eq!(picks[..4], [0, 1, 2, 3]);
        let back = 100 + (BACKOFF[0] / 30) as usize + 1;
        assert!(
            picks[back..].iter().all(|&n| n == 0),
            "{:?}",
            &picks[95..140]
        );
    }

    #[test]
    fn a_reply_clears_the_member_and_late_failures_do_not_add_up() {
        let (a, b): (Arc<str>, Arc<str>) = ("a".into(), "b".into());
        let mut d = Doubts::default();
        for _ in 0..20 {
            d.unanswered(SITE, &a, 100, 110);
        }
        d.answered(SITE, &b, 111, 112);
        assert_eq!(d.since(SITE, &a, 112 + 899), Some(110));
        assert_eq!(d.since(SITE, &a, 112 + 900), None);
        // A connection older than the failure proves nothing, a newer one clears it.
        d.unanswered(SITE, &a, 2000, 2010);
        d.answered(SITE, &a, 1999, 2020);
        assert!(d.since(SITE, &a, 2020).is_some());
        d.answered(SITE, &a, 2011, 2021);
        assert!(!d.contains(SITE));
    }

    #[test]
    fn one_lost_reply_keeps_the_exit_and_two_in_a_row_change_it() {
        let a: Arc<str> = "a".into();
        let mut d = Doubts::default();
        for round in 0..50 {
            let t = 1000 + round * 100;
            d.answered(SITE, &a, t, t + 1);
            d.unanswered(SITE, &a, t + 10, t + 20);
            // Opened before the first loss was known.
            d.unanswered(SITE, &a, t + 15, t + 21);
            assert!(!d.contains(SITE));
        }
        d.unanswered(SITE, &a, 5930, 5940);
        assert_eq!(d.since(SITE, &a, 5940), Some(5940));
        // With others in doubt as well, it takes more to leave the one that still works.
        let mut d = Doubts::default();
        d.unanswered(SITE, &"b".into(), 1, 2);
        d.unanswered(SITE, &"c".into(), 3, 4);
        d.answered(SITE, &a, 5, 6);
        for i in 0..4 {
            assert_eq!(d.since(SITE, &a, 100), None, "after {i}");
            d.unanswered(SITE, &a, 10 + i * 10, 15 + i * 10);
        }
        assert!(d.since(SITE, &a, 100).is_some());
        // A reply from long ago no longer speaks for the member.
        let mut d = Doubts::default();
        d.answered(SITE, &a, 100, 101);
        d.unanswered(SITE, &a, 700, 102 + PROVEN);
        assert!(d.contains(SITE));
    }

    #[test]
    fn a_local_outage_can_be_taken_back() {
        let a: Arc<str> = "a".into();
        let mut d = Doubts::default();
        d.unanswered(SITE, &a, 100, 110);
        d.unanswered("other.test", &a, 40, 50);
        d.forget(100);
        assert!(!d.contains(SITE) && d.contains("other.test"));
        d.clean(50 + 86401);
        assert!(!d.contains("other.test"));
    }
}
