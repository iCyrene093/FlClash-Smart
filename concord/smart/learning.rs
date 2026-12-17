//! Score closed flows off the relay path. One bounded queue, model and CSV
//! writer per active configuration, shared by all its Smart groups.
use super::{
    features::{History, Sample},
    model::{FEATURES, Features, LIMIT, Model},
    tables,
};
use crate::{shared::Shared, strategy::destination_key};
use concord_common::{Address, ConnRecord, ConnStep, EndReason, FlowMeta, Network, sync::lock};
use concord_config::{Profile, group::GroupKind};
use concord_download::FetchRequest;
use concord_platform::HomeDir;
use indexmap::IndexMap;
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, atomic::Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const MODEL: &str = "Model.bin";
const CSV: &str = "smart_weight_data.csv";
const URL: &str = "https://github.com/vernesong/mihomo/releases/download/LightGBM-Model/Model.bin";
const MAX_ENTRIES: usize = 4096;
type Geo = Arc<dyn Fn(IpAddr) -> (String, String) + Send + Sync>;
type Weights = IndexMap<String, HashMap<Arc<str>, f64>>;

struct Policy {
    model: bool,
    prefer_asn: bool,
    sample_rate: u32,
    weights: Mutex<Weights>,
    hosts: Mutex<IndexMap<String, String>>,
}

impl Policy {
    fn target(&self, site: String, asn: &str, udp: bool, remember: bool) -> String {
        let protocol = if udp { "udp" } else { "tcp" };
        if self.prefer_asn {
            let number = asn
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_start_matches("AS");
            if number.parse::<u32>().is_ok() && !tables::SHARED_ASNS.contains(&number) {
                if remember && !site.is_empty() {
                    let mut hosts = lock(&self.hosts);
                    if hosts.len() >= MAX_ENTRIES {
                        hosts.shift_remove_index(0);
                    }
                    hosts.insert(site, number.to_owned());
                }
                return format!("{protocol}:asn:{number}");
            }
            if asn.is_empty()
                && let Some(n) = lock(&self.hosts).get(&site)
            {
                return format!("{protocol}:asn:{n}");
            }
        }
        format!("{protocol}:site:{site}")
    }
}
// Sample the existing byte counters. No per-packet locks or timer per flow.
struct Rates {
    record: std::sync::Weak<ConnRecord>,
    at: SystemTime,
    counters: [u64; 2],
    peak: [f64; 2],
}
impl Rates {
    fn sample(&mut self, record: &ConnRecord, now: SystemTime) {
        let dt = now
            .duration_since(self.at)
            .unwrap_or_default()
            .as_secs_f64();
        if dt < 0.1 {
            return;
        }
        for (i, n) in [&record.upload, &record.download].iter().enumerate() {
            let total = n.load(Ordering::Relaxed);
            self.peak[i] =
                self.peak[i].max(total.saturating_sub(self.counters[i]) as f64 / dt / 1024.);
            self.counters[i] = total;
        }
        self.at = now;
    }
}

enum Event {
    Opened(std::sync::Weak<ConnRecord>),
    Closed(Arc<ConnRecord>),
    Failed {
        group: Arc<str>,
        node: Arc<str>,
        site: String,
        elapsed: Duration,
    },
}

pub(crate) struct Learning {
    policies: HashMap<Arc<str>, Policy>,
    geo: OnceLock<Geo>,
    sender: mpsc::Sender<Event>,
    receiver: Mutex<Option<mpsc::Receiver<Event>>>,
    limit: u64,
    auto: bool,
    interval: Duration,
    url: String,
}
impl Learning {
    pub fn new(profile: &Profile) -> Option<Arc<Self>> {
        let policies: HashMap<Arc<str>, Policy> = profile
            .groups
            .iter()
            .filter(|g| {
                g.kind == GroupKind::Smart && (g.use_lightgbm || g.collect_data || g.prefer_asn)
            })
            .map(|g| {
                (
                    Arc::from(g.name.as_str()),
                    Policy {
                        model: g.use_lightgbm,
                        prefer_asn: g.prefer_asn,
                        sample_rate: if g.collect_data { g.sample_ppm } else { 0 },
                        weights: Mutex::default(),
                        hosts: Mutex::default(),
                    },
                )
            })
            .collect();
        if policies.is_empty() {
            return None;
        }
        let (sender, receiver) = mpsc::channel(1024);
        let url = profile.general.lgbm_url.trim();
        Some(Arc::new(Self {
            policies,
            geo: OnceLock::new(),
            sender,
            receiver: Mutex::new(Some(receiver)),
            limit: profile.smart_collector_bytes,
            auto: profile.general.lgbm_auto_update,
            interval: Duration::from_secs(
                u64::from(profile.general.lgbm_update_interval.max(1)) * 3600,
            ),
            url: if url.is_empty() {
                URL.into()
            } else {
                url.into()
            },
        }))
    }
    pub fn set_geo(&self, geo: Geo) {
        let _ = self.geo.set(geo);
    }
    fn lookup(&self, ip: Option<IpAddr>) -> (String, String) {
        ip.zip(self.geo.get())
            .map(|(ip, g)| g(ip))
            .unwrap_or_default()
    }
    pub fn opened(&self, r: &Arc<ConnRecord>) {
        let _ = self.sender.try_send(Event::Opened(Arc::downgrade(r)));
    }
    pub fn closed(&self, r: &Arc<ConnRecord>) {
        if r.chains
            .iter()
            .skip(1)
            .any(|name| self.policies.contains_key(name))
        {
            let _ = self.sender.try_send(Event::Closed(r.clone()));
        }
    }
    pub fn failed(&self, group: &Arc<str>, node: &Arc<str>, site: Option<&str>, elapsed: Duration) {
        if self.policies.contains_key(group) {
            let _ = self.sender.try_send(Event::Failed {
                group: group.clone(),
                node: node.clone(),
                site: site.unwrap_or_default().into(),
                elapsed,
            });
        }
    }
    pub fn adjust(
        &self,
        name: &str,
        flow: &FlowMeta,
        host: Option<&str>,
        view: &mut super::CandidateView<'_>,
    ) {
        let Some(policy) = self.policies.get(name) else {
            return;
        };
        if !(policy.model || policy.prefer_asn) {
            return;
        }
        let asn = if policy.prefer_asn {
            self.lookup(flow.dst.ip()).0
        } else {
            String::new()
        };
        let key = policy.target(
            destination_key(&flow.dst, host),
            &asn,
            flow.network == Network::Udp,
            false,
        );
        let weights = lock(&policy.weights);
        let Some(scores) = weights.get(&key) else {
            return;
        };
        view.reweight(scores);
    }
    pub fn start(self: &Arc<Self>, shared: &Shared, stop: CancellationToken) {
        let Some(rx) = lock(&self.receiver).take() else {
            return;
        };
        let this = self.clone();
        let home = shared.home.clone();
        let model = Arc::new(arc_swap::ArcSwapOption::empty());
        if self.policies.values().any(|p| p.model) {
            let task = self.clone();
            let home = home.clone();
            let fetcher = shared.fetcher.clone();
            let stop = stop.clone();
            let slot = model.clone();
            shared
                .tasks
                .spawn(task.watch_model(home, fetcher, slot, stop));
        }
        let worker = Worker {
            learning: this,
            home,
            history: IndexMap::new(),
            rates: HashMap::new(),
            csv: None,
            bytes: 0,
            model,
        };
        shared.tasks.spawn(worker.run(rx, stop));
    }

    async fn watch_model(
        self: Arc<Self>,
        home: Arc<HomeDir>,
        fetcher: Arc<dyn concord_download::Fetcher>,
        slot: Arc<arc_swap::ArcSwapOption<Model>>,
        stop: CancellationToken,
    ) {
        let mut modified = None;
        let mut last_attempt = None;
        while !stop.is_cancelled() {
            let file = home.clone();
            if let Ok(Some((time, loaded))) = tokio::task::spawn_blocking(move || {
                let time = file
                    .open_read(MODEL)
                    .ok()?
                    .metadata()
                    .ok()?
                    .modified()
                    .ok()?;
                if Some(time) == modified {
                    return None;
                }
                let data = file.read_bounded(MODEL, LIMIT).ok()?;
                Some((time, Model::parse(&data)))
            })
            .await
            {
                if let Some(loaded) = loaded {
                    modified = Some(time);
                    slot.store(Some(Arc::new(loaded)));
                } else {
                    tracing::warn!("Invalid Smart model, keeping previous weights");
                }
            }
            let due = modified
                .is_none_or(|t| self.auto && t.elapsed().unwrap_or_default() >= self.interval);
            if due
                && last_attempt
                    .is_none_or(|t: std::time::Instant| t.elapsed() >= Duration::from_secs(300))
            {
                last_attempt = Some(std::time::Instant::now());
                let mut data = Vec::new();
                let request = FetchRequest {
                    url: self.url.clone(),
                    headers: vec![],
                    via_proxy: None,
                    limit: LIMIT,
                    timeout: Duration::from_secs(60),
                };
                let response = tokio::select! {
                    _ = stop.cancelled() => return,
                    result = fetcher.get_into(request, &mut data) => result,
                };
                if response.is_ok_and(|r| r.is_success()) {
                    let file = home.clone();
                    let halt = stop.clone();
                    if let Ok(Some((loaded, time))) = tokio::task::spawn_blocking(move || {
                        let loaded = Model::parse(&data)?;
                        if halt.is_cancelled() {
                            return None;
                        }
                        file.write_private(MODEL, &data).ok()?;
                        let time = file
                            .open_read(MODEL)
                            .ok()?
                            .metadata()
                            .ok()?
                            .modified()
                            .ok()?;
                        Some((loaded, time))
                    })
                    .await
                    {
                        slot.store(Some(Arc::new(loaded)));
                        modified = Some(time);
                    } else {
                        tracing::warn!("Smart model failed validation or could not be saved");
                    }
                } else {
                    tracing::warn!("Smart model download failed, using available scores");
                }
            }
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
        }
    }
}

struct Worker {
    learning: Arc<Learning>,
    home: Arc<HomeDir>,
    rates: HashMap<u64, Rates>,
    history: IndexMap<(Arc<str>, String, Arc<str>), History>,
    csv: Option<std::fs::File>,
    bytes: u64,
    model: Arc<arc_swap::ArcSwapOption<Model>>,
}
impl Worker {
    async fn run(mut self, mut rx: mpsc::Receiver<Event>, stop: CancellationToken) {
        let mut batch = Vec::new();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tick.tick(), if !self.rates.is_empty() => {
                    let now=SystemTime::now();
                    self.rates.retain(|_,rates|{
                        let Some(record)=rates.record.upgrade() else{return false;};
                        rates.sample(&record,now);
                        true
                    });
                    continue;
                }
                n = rx.recv_many(&mut batch,64) => if n == 0 {break},
            }
            let Ok(next) = tokio::task::spawn_blocking(move || {
                for ev in batch.drain(..) {
                    self.handle(ev);
                }
                (self, batch)
            })
            .await
            else {
                break;
            };
            (self, batch) = next;
        }
    }
    fn handle(&mut self, event: Event) {
        match event {
            Event::Opened(record) => {
                if self.rates.len() < MAX_ENTRIES
                    && let Some(r) = record.upgrade()
                {
                    self.rates.insert(
                        r.seq,
                        Rates {
                            record,
                            at: r.start,
                            counters: [0; 2],
                            peak: [0.; 2],
                        },
                    );
                }
            }
            Event::Failed {
                group,
                node,
                site,
                elapsed,
            } => {
                let s = Sample {
                    host: site.clone(),
                    failed: true,
                    connect_ms: elapsed.as_secs_f64() * 1000.,
                    ..Sample::default()
                };
                self.observe(group, node, site, &s);
            }
            Event::Closed(r) => {
                let peak = self
                    .rates
                    .remove(&r.seq)
                    .map(|mut rates| {
                        rates.sample(
                            &r,
                            r.end().map(|end| end.at).unwrap_or_else(SystemTime::now),
                        );
                        rates.peak
                    })
                    .unwrap_or_default();
                if r.end().is_some_and(|e| e.reason == EndReason::Core) {
                    return;
                }
                let meta = &r.meta;
                let (asn, country) = self.learning.lookup(meta.dst_ip);
                let remote = meta.remote_destination.parse().ok().or_else(|| {
                    meta.remote_destination
                        .parse::<std::net::SocketAddr>()
                        .ok()
                        .map(|v| v.ip())
                });
                let (exit_asn, exit_country) = self.learning.lookup(remote);
                let time = |step| {
                    r.timing
                        .get(step)
                        .unwrap_or_default()
                        .saturating_sub(r.timing.get(ConnStep::DialStart).unwrap_or_default())
                };
                let down = r.download.load(Ordering::Relaxed);
                let up = r.upload.load(Ordering::Relaxed);
                if up == 0 && down == 0 {
                    return;
                }
                let host = if meta.sniff_host.is_empty() {
                    meta.host.as_str()
                } else {
                    meta.sniff_host.as_str()
                };
                let ip = meta.dst_ip.map(|v| v.to_string()).unwrap_or_default();
                let addr = Address::new(if host.is_empty() { &ip } else { host }, meta.dst_port);
                let site = destination_key(&addr, None);
                let s = Sample {
                    peak,
                    host: host.to_owned(),
                    ip,
                    port: meta.dst_port,
                    udp: meta.network == Network::Udp,
                    asn: if meta.dst_asn.is_empty() {
                        asn
                    } else {
                        meta.dst_asn.clone()
                    },
                    country: meta
                        .dst_geoip
                        .as_ref()
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or(country),
                    exit_country,
                    exit_asn,
                    connect_ms: f64::from(time(ConnStep::Connected)) / 1000.,
                    latency_ms: f64::from(time(ConnStep::DialEnd)) / 1000.,
                    failed: down == 0
                        && r.end().is_some_and(|e| {
                            matches!(
                                e.reason,
                                EndReason::Timeout
                                    | EndReason::Error
                                    | EndReason::Reset
                                    | EndReason::Failed
                            )
                        }),
                    minutes: r
                        .end()
                        .map(|e| e.at)
                        .unwrap_or_else(SystemTime::now)
                        .duration_since(r.start)
                        .unwrap_or_default()
                        .as_secs_f64()
                        / 60.,
                    upload: up as f64 / 1048576.,
                    download: down as f64 / 1048576.,
                };
                for pair in r.chains.windows(2) {
                    if let [node, group] = pair {
                        self.observe(group.clone(), node.clone(), site.clone(), &s);
                    }
                }
            }
        }
    }
    fn observe(&mut self, group: Arc<str>, node: Arc<str>, site: String, s: &Sample) {
        let Some(policy) = self.learning.policies.get(&group) else {
            return;
        };
        let key = policy.target(site, &s.asn, s.udp, !s.failed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let id = (group.clone(), key.clone(), node.clone());
        let mut stats = self.history.shift_remove(&id).unwrap_or_default();
        let features = stats.observe(s, now.as_secs());
        let predicted = if policy.model && stats.success + stats.failure >= 2 {
            self.model.load().as_ref().and_then(|m| m.predict(features))
        } else {
            None
        };
        let traditional = (stats.success + 1) as f64 / (stats.success + stats.failure + 1) as f64;
        let score = predicted.unwrap_or(traditional);
        if predicted.is_some() || policy.prefer_asn {
            let weight = stats.weight.map_or(score, |prev| 0.7 * prev + 0.3 * score);
            stats.weight = Some(weight);
            lock(&policy.weights)
                .entry(key)
                .or_default()
                .insert(node.clone(), weight);
        }
        self.history.insert(id, stats);
        if self.history.len() > MAX_ENTRIES
            && let Some(((g, k, n), _)) = self.history.shift_remove_index(0)
            && let Some(p) = self.learning.policies.get(&g)
        {
            let mut map = lock(&p.weights);
            if let Some(scores) = map.get_mut(&k) {
                scores.remove(&n);
                if scores.is_empty() {
                    map.shift_remove(&k);
                }
            }
        }
        if policy.sample_rate > 0 && rand::random_range(0..1_000_000u32) < policy.sample_rate {
            let row = sample_row(
                &features,
                &group,
                &node,
                s,
                score,
                predicted.is_some(),
                now.as_secs(),
            );
            if let Err(e) = self.write(&row) {
                tracing::warn!(error=%e,"Smart sample write failed");
            }
        }
    }
    fn write(&mut self, row: &str) -> io::Result<()> {
        if self.csv.is_none() || !self.home.is_regular_file(CSV)? {
            let header = format!(
                "{},group_name,node_name,asn_raw,host_raw,ip_raw,port_raw,geoip_raw,weight,weight_source,timestamp\n",
                FEATURES.replace(' ', ",")
            );
            let old = match self.home.open_read(CSV) {
                Ok(f) => Some(f),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            let size = if let Some(f) = &old {
                f.metadata()?.len()
            } else {
                0
            };
            self.bytes = if size == 0 { header.len() as u64 } else { size };
            if self.bytes + row.len() as u64 > self.learning.limit {
                return Ok(());
            }
            let mut handle = None;
            self.home.write_private_with(CSV, |file| {
                if let Some(mut f) = old
                    && size > 0
                {
                    io::copy(&mut f, file)?;
                } else {
                    file.write_all(header.as_bytes())?;
                }
                handle = Some(file.try_clone()?);
                Ok(())
            })?;
            self.csv = handle;
        }
        if self.bytes.saturating_add(row.len() as u64) > self.learning.limit {
            return Ok(());
        }
        if let Some(file) = &mut self.csv {
            file.write_all(row.as_bytes())?;
            self.bytes += row.len() as u64;
        }
        Ok(())
    }
}
fn sample_row(
    features: &Features,
    group: &str,
    node: &str,
    s: &Sample,
    score: f64,
    model: bool,
    now: u64,
) -> String {
    use std::fmt::Write as _;
    let mut line = String::new();
    for x in features {
        let _ = write!(line, "{x:.6},");
    }
    for field in [
        group,
        node,
        &s.asn,
        &s.host,
        &s.ip,
        &s.port.to_string(),
        &s.country,
    ] {
        let _ = write!(line, "\"{}\",", field.replace('"', "\"\""));
    }
    let source = if model { "LightGBM" } else { "Traditional" };
    let timestamp = time::OffsetDateTime::from_unix_timestamp(now as i64)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default();
    let _ = writeln!(line, "{score:.6},{source},{timestamp}");
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smart::tests::{base, cands, names, state};
    use crate::tests::Rig;
    use concord_config::{LoadOptions, load_str};

    fn create(options: &str) -> Option<Arc<Learning>> {
        let cfg = load_str(
            &format!("proxy-groups: [{{name: my, type: smart, proxies: [DIRECT], {options}}}]"),
            &LoadOptions::default(),
        )
        .unwrap();
        Learning::new(&cfg)
    }

    #[test]
    fn disabled_groups_have_no_worker() {
        assert!(create("uselightgbm: false, collectdata: false").is_none());
    }

    #[test]
    fn scores_are_target_specific_and_do_not_bypass_pins() {
        let learning =
            create("uselightgbm: true, collectdata: true, sample-rate: 1, prefer-asn: true")
                .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let model=Model::parse(b"tree\nversion=v4\nnum_class=1\nobjective=regression\nfeature_names=success\ntree_sizes=1\nTree=0\nnum_leaves=2\nsplit_feature=0\nthreshold=1\ndecision_type=2\nleft_child=-1\nright_child=-2\nleaf_value=1 3\nend of trees\n").unwrap();
        let mut worker = Worker {
            learning: learning.clone(),
            home: Arc::new(HomeDir::new(dir.path())),
            history: IndexMap::new(),
            rates: HashMap::new(),
            csv: None,
            bytes: 0,
            model: Arc::new(arc_swap::ArcSwapOption::from(Some(Arc::new(model)))),
        };
        let sample = Sample {
            asn: "AS64512 Demo".into(),
            host: "example.org".into(),
            port: 443,
            download: 1.,
            minutes: 1.,
            ..Default::default()
        };
        for _ in 0..2 {
            worker.observe("my".into(), "b".into(), "example.org".into(), &sample);
        }
        let candidates = cands(&names(&["a", "b"]), &[40, 60]);
        let mut view = candidates.view();
        learning.adjust("my", &Rig::flow("example.com"), None, &mut view);
        assert_eq!(view.base_score(1), Some(60.));
        learning.adjust("my", &Rig::flow("example.org"), None, &mut view);
        let state = state();
        assert_eq!(state.pick(base(), None, &view, None, false).0, 1);
        assert_eq!(state.pick(base(), None, &view, Some("a"), false).0, 0);
        let policy = &learning.policies["my"];
        assert_eq!(
            policy.target("site".into(), "AS13335 Cloudflare", false, true),
            "tcp:site:site"
        );
        assert_eq!(
            policy.target("example.org".into(), "", true, false),
            "udp:asn:64512"
        );
        let csv = std::fs::read_to_string(dir.path().join(CSV)).unwrap();
        assert_eq!(csv.lines().count(), 3);
        assert!(csv.lines().all(|r| r.split(',').count() == 42));
        assert!(csv.contains(",LightGBM,"));
        assert!(csv.contains(",Traditional,"));
        worker.bytes = learning.limit;
        worker.write("too big").unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join(CSV)).unwrap(), csv);
    }
}
