// SPDX-License-Identifier: GPL-3.0-or-later
//! Members a site gave no reply through. The reference counts failures per member and stops
//! excluding once a third of the group is out, and a rare request never reaches its count, so
//! either way a site can stay on a member that no longer reaches it. Here one unanswered
//! connection puts the member last until the site has answered through another one, whatever the
//! traffic. A member that leaves one new site after another without a reply is put last for the
//! others too, or each of them would have to find out by itself. TCP and UDP are kept apart.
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
    /// Another member got a reply on a connection opened at `start`.
    fn blame(&mut self, start: u64, now: u64, steps: &[u64]) {
        if self.at <= start && !self.blamed {
            self.blamed = true;
            let step = steps.get(usize::from(self.strikes)).or(steps.last());
            self.until = now + step.copied().unwrap_or(DAY);
        }
    }
}
/// The member a site last answered through. One lost reply between good ones is common, and
/// changing the exit for it would do more harm than the retry.
struct Proven {
    node: Arc<str>,
    at: u64,
    /// The end of the last connection without a reply since, and how many there were in a row.
    missed: Option<(u64, usize)>,
    cuts: Cuts,
}
/// Replies that broke off. Some servers end that way on their own, whatever the exit, so these
/// only count in a row and for a site that is known to finish its replies. A few changes that did
/// not cure it say the same, and then the site gets one more try a day.
#[derive(Default)]
struct Cuts {
    node: Option<Arc<str>>,
    count: usize,
    last: u64,
    moved: u64,
    moves: usize,
    /// Finished replies in a row.
    whole: usize,
}
const CUTS: usize = 3;
const MOVES: usize = 6;
/// Finished replies in a row that show a change of the exit was the cure.
const CURED: usize = 20;
const DAY: u64 = 86400;
/// How long a reply speaks for its member.
const PROVEN: u64 = 600;
/// A member without any reply since `last`. A proxy can accept every connection, and even pass the
/// health check, while nothing behind it answers.
#[derive(Default)]
struct Silent {
    /// The sites it left without a reply, one after another.
    sites: Vec<String>,
    since: u64,
    last: u64,
    doubt: Option<Doubt>,
    /// Already started over once, see `OUTAGE`. A second time takes a reply of its own.
    excused: bool,
}
/// When a group that did get replies falls silent as a whole, the local network is the likelier
/// cause. Its members keep their places for this long, and start over once one gets a reply.
const OUTAGE: u64 = 300;
/// Sites in a row that make it the member rather than the sites.
const SITES: usize = 3;
/// As `BACKOFF`. The first step is short, because an outage of the local network looks the same.
const SILENT: [u64; 4] = [120, 900, 14400, 86400];

#[derive(Default)]
pub struct Doubts {
    sites: HashMap<String, HashMap<Arc<str>, Doubt>>,
    proven: HashMap<String, Proven>,
    /// By transport.
    silent: [HashMap<Arc<str>, Silent>; 2],
    /// When the latest connection that got a reply was opened, by transport.
    heard: [u64; 2],
}

const UDP: &str = "u/";
/// Where a site's marks for one transport are kept.
pub fn place(site: &str, udp: bool) -> std::borrow::Cow<'_, str> {
    if udp {
        format!("{UDP}{site}").into()
    } else {
        site.into()
    }
}

impl Doubts {
    pub fn clear(&mut self) {
        self.sites.clear();
        self.proven.clear();
        self.silent = Default::default();
        self.heard = Default::default();
    }
    /// Whether the group got replies before `silent` stopped, and none since.
    fn hushed(heard: u64, silent: &Silent) -> bool {
        heard > 0 && heard < silent.since && !silent.excused
    }
    fn heard(&self, site: &str) -> u64 {
        let [tcp, udp] = self.heard;
        if site.starts_with(UDP) { udp } else { tcp }
    }
    fn silent(&self, site: &str) -> &HashMap<Arc<str>, Silent> {
        let [tcp, udp] = &self.silent;
        if site.starts_with(UDP) { udp } else { tcp }
    }
    fn silent_mut(&mut self, site: &str) -> &mut HashMap<Arc<str>, Silent> {
        let [tcp, udp] = &mut self.silent;
        if site.starts_with(UDP) { udp } else { tcp }
    }
    /// Whether `since` can find anything for `site`.
    pub fn contains(&self, site: &str) -> bool {
        self.sites.contains_key(site) || self.silent(site).values().any(|s| s.doubt.is_some())
    }
    /// Drops what was learned from `since` on, when the local network turns out to be at fault.
    pub fn forget(&mut self, since: u64) {
        self.retain(|d| d.at < since);
        for nodes in &mut self.silent {
            nodes.retain(|_, s| s.last < since);
        }
        for proven in self.proven.values_mut() {
            proven.missed = proven.missed.filter(|&(at, _)| at < since);
            if proven.cuts.last >= since {
                proven.cuts.node = None;
            }
        }
    }
    pub fn clean(&mut self, now: u64) {
        self.retain(|d| now.saturating_sub(d.until.max(d.at)) <= DAY);
        self.proven.retain(|_, p| now.saturating_sub(p.at) <= DAY);
        for nodes in &mut self.silent {
            nodes.retain(|_, s| {
                now.saturating_sub(s.doubt.map_or(s.last, |d| d.until.max(d.at))) <= DAY
            });
        }
    }
    fn retain(&mut self, keep: impl Fn(&Doubt) -> bool) {
        self.sites.retain(|_, nodes| {
            nodes.retain(|_, d| keep(d));
            !nodes.is_empty()
        });
    }
    /// When `node` last failed `site`, for as long as that puts it last.
    pub fn since(&self, site: &str, node: &str, now: u64) -> Option<u64> {
        let own = self.sites.get(site).and_then(|nodes| nodes.get(node));
        if let Some(d) = own.filter(|d| d.holds(now)) {
            return Some(d.at);
        }
        let silent = self.silent(site).get(node)?;
        let d = silent.doubt?;
        let heard = self.heard(site);
        if Self::hushed(heard, silent) && now.saturating_sub(heard) <= OUTAGE {
            return None;
        }
        // Not for a site that did get its replies through this member. It finds out by itself.
        let proven = self
            .proven
            .get(site)
            .is_some_and(|p| *p.node == *node && now.saturating_sub(p.at) <= DAY);
        (!proven && d.holds(now)).then_some(d.at)
    }
    fn no_reply(&mut self, site: &str, node: &Arc<str>, start: u64, now: u64) {
        let nodes = self.silent_mut(site);
        if nodes.len() >= LIMIT && !nodes.contains_key(node) {
            return;
        }
        let silent = nodes.entry(node.clone()).or_default();
        // Connections of one moment can all fail to the same short fault.
        if start < silent.last {
            return;
        }
        if let Some(d) = &mut silent.doubt {
            silent.last = now;
            d.strikes = d.strikes.saturating_add(u8::from(d.blamed));
            d.at = now;
            d.blamed = false;
        } else if !silent.sites.iter().any(|s| s == site) {
            silent.last = now;
            if silent.sites.is_empty() {
                silent.since = now;
            }
            silent.sites.push(site.to_owned());
            if silent.sites.len() >= SITES {
                silent.sites = Vec::new();
                silent.doubt = Some(Doubt {
                    at: now,
                    until: 0,
                    strikes: 0,
                    blamed: false,
                });
            }
        }
    }
    fn replied(&mut self, site: &str, node: &Arc<str>, start: u64) {
        let [tcp, udp] = &mut self.heard;
        let heard = if site.starts_with(UDP) { udp } else { tcp };
        *heard = start.max(*heard);
        let nodes = self.silent_mut(site);
        if nodes.get(node).is_some_and(|s| s.last <= start) {
            nodes.remove(node);
        }
    }
    /// A connection opened at `start` ended without any reply.
    pub fn unanswered(&mut self, site: &str, node: &Arc<str>, start: u64, now: u64) {
        self.no_reply(site, node, start, now);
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
        self.put_last(site, node, start, now);
    }
    /// A connection opened at `start` got a part of a reply before it failed.
    pub fn cut(&mut self, site: &str, node: &Arc<str>, start: u64, now: u64) {
        self.replied(site, node, start);
        let Some(proven) = self.proven.get_mut(site) else {
            return;
        };
        if now.saturating_sub(proven.at) > DAY {
            return;
        }
        let cuts = &mut proven.cuts;
        cuts.whole = 0;
        if cuts.node.as_ref() != Some(node) {
            cuts.node = Some(node.clone());
            cuts.count = 0;
        } else if start < cuts.last {
            return;
        }
        cuts.last = now;
        cuts.count += 1;
        if cuts.count < CUTS || cuts.moves >= MOVES && now.saturating_sub(cuts.moved) <= DAY {
            return;
        }
        cuts.moved = now;
        cuts.moves = MOVES.min(cuts.moves + 1);
        cuts.node = None;
        self.put_last(site, node, start, now);
    }
    fn put_last(&mut self, site: &str, node: &Arc<str>, start: u64, now: u64) {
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
        let heard = self.heard(site);
        self.replied(site, node, start);
        for (name, silent) in self.silent_mut(site) {
            if name == node || silent.last > start {
                continue;
            }
            if Self::hushed(heard, silent) {
                *silent = Silent {
                    last: silent.last,
                    excused: true,
                    ..Default::default()
                };
            } else if let Some(d) = &mut silent.doubt {
                d.blame(start, now, &SILENT);
            }
        }
        if let Some(proven) = self.proven.get_mut(site) {
            if proven.at <= start {
                proven.node = node.clone();
                proven.at = now;
                proven.missed = None;
                let cuts = &mut proven.cuts;
                if cuts.node.as_ref() == Some(node) {
                    cuts.node = None;
                }
                cuts.whole += 1;
                if cuts.whole >= CURED {
                    cuts.moves = 0;
                }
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
                        cuts: Cuts::default(),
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
            if name != node {
                d.blame(start, now, &BACKOFF);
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
    fn replies_that_break_off_only_count_where_replies_used_to_finish() {
        let names: Vec<Arc<str>> = (0..9).map(|i| Arc::from(format!("n{i}"))).collect();
        let mut d = Doubts::default();
        // A server that always ends this way moves nobody.
        for i in 0..50 {
            d.cut(SITE, &names[0], 9000 + i * 10, 9005 + i * 10);
        }
        assert!(!d.contains(SITE));
        d.answered(SITE, &names[0], 10_000, 10_001);
        for i in 0..2 {
            d.cut(SITE, &names[0], 10_010 + i * 10, 10_015 + i * 10);
        }
        // A finished reply in between starts over.
        d.answered(SITE, &names[0], 10_040, 10_041);
        d.cut(SITE, &names[0], 10_050, 10_055);
        assert!(!d.contains(SITE));
        // A site that does it whatever the exit, always or most of the time, stops moving.
        for good in [0, 2, 5] {
            d.clear();
            d.answered(SITE, &names[0], 1, 2);
            let mut moved = 0;
            for i in 1..2000 {
                let now = i * 40;
                let node = names
                    .iter()
                    .min_by_key(|n| d.since(SITE, n, now).unwrap_or(0))
                    .unwrap()
                    .clone();
                if good > 0 && i % (good + 3) == 0 {
                    d.answered(SITE, &node, now, now + 1);
                    continue;
                }
                let before = d.since(SITE, &node, now);
                d.cut(SITE, &node, now, now + 5);
                moved += usize::from(d.since(SITE, &node, now + 5) != before);
            }
            assert_eq!(moved, MOVES);
        }
        // A change that cures it leaves the next fault its full number of changes.
        d.clear();
        d.answered(SITE, &names[0], 1, 2);
        for round in 0..20 {
            let t = 1000 + round * 1000;
            let node = &names[round as usize % 8];
            for i in 0..3 {
                d.cut(SITE, node, t + i * 10, t + i * 10 + 5);
            }
            assert!(d.since(SITE, node, t + 30).is_some(), "round {round}");
            for i in 0..CURED as u64 {
                d.answered(SITE, &names[8], t + 40 + i * 10, t + 41 + i * 10);
            }
        }
        // A local outage takes the count back as well.
        d.clear();
        d.answered(SITE, &names[0], 1, 2);
        d.cut(SITE, &names[0], 10, 11);
        d.cut(SITE, &names[0], 12, 13);
        d.forget(5);
        d.cut(SITE, &names[0], 14, 15);
        assert!(!d.contains(SITE));
    }

    #[test]
    fn a_member_that_answers_no_site_is_put_last_for_new_ones() {
        let (a, b): (Arc<str>, Arc<str>) = ("a".into(), "b".into());
        let mut d = Doubts::default();
        d.answered("known", &a, 1, 2);
        // Sites that failed at the same moment, or the same one again, count once.
        for (site, start, end) in [("1", 10, 15), ("2", 11, 16), ("1", 20, 25), ("3", 30, 35)] {
            d.unanswered(site, &a, start, end);
        }
        assert_eq!(d.since("new", &a, 36), None);
        // One reply is enough to start over.
        d.answered("4", &a, 40, 41);
        for i in 0..3 {
            assert_eq!(d.since("new", &a, 100), None);
            d.unanswered(&format!("x{i}"), &a, 50 + i * 10, 55 + i * 10);
        }
        // The whole group went silent, so it takes a reply through another member, or time.
        assert!(d.contains("new"));
        assert_eq!(d.since("new", &a, 100), None);
        assert_eq!(d.since("new", &a, 41 + OUTAGE), Some(75));
        // Neither UDP nor a site it did answer.
        assert_eq!(d.since(&place("new", true), &a, 100), None);
        assert_eq!(d.since("known", &a, 100), None);
        // That reply ends the outage, and it starts over.
        d.answered("new", &b, 80, 81);
        assert_eq!(d.since("other", &a, 82), None);
        // Silent while the other member works: a try after 2 minutes, then ever less often.
        for i in 0..3 {
            assert_eq!(d.since("other", &a, 100), None);
            d.unanswered(&format!("v{i}"), &a, 82 + i * 5, 83 + i * 5);
            d.answered("new", &b, 84 + i * 5, 85 + i * 5);
        }
        assert!(d.since("other", &a, 100).is_some());
        let mut now = 95;
        for step in [120, 900, 14400, 86400, 86400] {
            if step != 120 {
                d.answered("new", &b, now, now + 1);
            }
            assert!(d.since("other", &a, now + step - 5).is_some());
            assert_eq!(d.since("other", &a, now + 1 + step), None);
            now += step + 10;
            d.unanswered(&format!("y{now}"), &a, now, now + 5);
            assert!(d.since("other", &a, now + 5).is_some());
            now += 10;
        }
        d.answered("z", &a, now, now + 1);
        assert_eq!(d.since("other", &a, now + 1), None);
        // A local outage takes it back.
        for i in 0..3 {
            d.unanswered(&format!("w{i}"), &a, now + 50 + i * 10, now + 55 + i * 10);
        }
        let later = now + 1 + OUTAGE;
        assert!(d.since("other", &a, later).is_some());
        d.forget(now + 60);
        assert_eq!(d.since("other", &a, later), None);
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
