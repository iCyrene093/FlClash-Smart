// SPDX-License-Identifier: GPL-3.0-or-later
//! Run via tests/parity/run.py. Expected values only come from the Go process.

use super::store::PinKey;
use super::{
    collector, exits,
    features::{History, Sample},
    metrics::Window,
    model::Model,
    ranking::{self, Entry},
    target, weight,
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::PathBuf, time::Instant};
fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}
fn int(v: &Value) -> u64 {
    v.as_u64().unwrap()
}
fn float(v: &Value) -> f64 {
    v.as_f64().unwrap()
}
fn boolean(v: &Value) -> bool {
    v.as_bool().unwrap()
}
#[derive(Default)]
struct Errors {
    line: usize,
    values: BTreeMap<&'static str, (usize, f64, f64)>,
}
impl Errors {
    fn check(&mut self, kind: &'static str, x: f64, y: f64) {
        let abs = (x - y).abs();
        let rel = if y == 0. { abs } else { abs / y.abs() };
        let data = self.values.entry(kind).or_default();
        data.0 += 1;
        data.1 = data.1.max(abs);
        data.2 = data.2.max(rel);
        assert!(
            x.is_finite() && y.is_finite() && abs <= 1e-6 && rel <= 1e-6,
            "line {} {kind}: Rust {x} Go {y}",
            self.line
        );
    }
}
#[test]
#[ignore = "requires Go-generated cases and Model.bin"]
fn against_mihomo() {
    let dir = PathBuf::from(std::env::var_os("PARITY_DIR").unwrap());
    let bytes = fs::read(std::env::var_os("PARITY_MODEL").unwrap()).unwrap();
    let t = Instant::now();
    let m = std::sync::Arc::new(Model::parse(&bytes).unwrap());
    use super::learning::tests::Routed;
    let mut routed = [Routed::new(None), Routed::new(Some(m.clone()))];
    let mut links = target::Links::default();
    let mut throttle = super::response::Throttle::default();
    let mut bucket = super::response::Bucket::default();
    let mut tracker = exits::Tracker::default();
    let mut answer = ranking::Failure::default();
    let mut scopes = super::store::Records::default();
    let mut pins = super::store::Records::default();
    let mut traditional = String::new();
    let mut changes = 0;
    eprintln!("Model parse {:?}", t.elapsed());
    let mut err = Errors::default();
    let mut counts = BTreeMap::new();
    let mut rate = Window::default();
    let mut histories = [History::default(), History::default()];
    let mut fails = [ranking::Failure::default(); 2];
    let mut csv = collector::header();
    let mut inputs = Vec::new();
    use rand::{RngExt, SeedableRng};
    let mut random = rand::rngs::StdRng::seed_from_u64(1348);
    let mut retries = vec![(Vec::new(), Vec::new()); crate::SmartRetries::TUNNEL_CALLS];
    for (line, src) in fs::read_to_string(dir.join("cases"))
        .unwrap()
        .lines()
        .enumerate()
    {
        let v: Value = serde_json::from_str(src).unwrap();
        err.line = line + 1;
        let kind = text(&v[0]);
        *counts.entry(kind.clone()).or_insert(0usize) += 1;
        match kind.as_str() {
            "model" => {
                let i = &v[2];
                let now = int(&v[1]);
                let p = float(&v[3]);
                let h = History {
                    success: int(&i["Success"]),
                    failure: int(&i["Failure"]),
                    last: int(&i["LastUsed"]),
                    connect_ms: int(&i["ConnectTime"]),
                    latency_ms: int(&i["Latency"]),
                    minutes: float(&i["HistoryConnectionDuration"]),
                    upload: float(&i["HistoryUploadTotal"]),
                    download: float(&i["HistoryDownloadTotal"]),
                    up_max: float(&i["HistoryMaxUploadRate"]),
                    down_max: float(&i["HistoryMaxDownloadRate"]),
                    ema: float(&i["EmaLossRate"]),
                    loss_total: float(&i["CumulLossRate"]),
                    ..Default::default()
                };
                let s = Sample {
                    peak: [float(&i["MaxuploadRate"]), float(&i["MaxdownloadRate"])],
                    host: text(&i["Host"]),
                    ip: text(&i["DestIP"]),
                    asn: text(&i["DestIPASN"]),
                    port: int(&i["DestPort"]) as u16,
                    country: text(&i["DestGeoIP"][0]),
                    udp: boolean(&i["IsUDP"]),
                    failed: boolean(&i["ConnectionFailed"]),
                    upload: float(&i["UploadTotal"]),
                    download: float(&i["DownloadTotal"]),
                    minutes: float(&i["ConnectionDuration"]),
                    loss: float(&i["LossRate"]),
                    exit_country: text(&i["ExitRegion"]),
                    exit_asn: text(&i["ExitASN"]),
                    ..Default::default()
                };
                assert_eq!(weight::scene(&s, h.latency_ms as f64) as u64, int(&v[4]));
                let f = h.features(&s, now);
                let scaled = m.normalize(f);
                for k in 0..32 {
                    if matches!(k,0|1|15|16|19..=22|25..=31) {
                        assert_eq!(f[k], float(&v[5][k]), "line {} slot {k}: {i}", line + 1);
                    }
                    err.check("raw", f[k], float(&v[5][k]));
                    err.check("scaled", scaled[k], float(&v[6][k]));
                }
                inputs.push(f);
                err.check("model", m.raw_predict(f), float(&v[7]));
                err.check(
                    "traditional",
                    weight::traditional(&h, &s, now, p),
                    float(&v[8]),
                );
                let (score, used) = ranking::score(&h, &s, now, p, Some(&m), Some(&f));
                assert_eq!(used, boolean(&v[10]));
                err.check("priority", score, float(&v[9]));
                err.check("ema", ranking::ema(float(&v[11]), score), float(&v[12]));
            }
            "claim" => {
                links.success(&text(&v[1]), &text(&v[2]));
                assert_eq!(serde_json::to_value(links.owners()).unwrap(), v[3]);
            }
            "missing" => {
                let mut f = [0.; 32];
                f[int(&v[1]) as usize] = f64::NAN;
                err.check("missing", m.raw_predict(f), float(&v[2]));
            }
            "host" => assert_eq!(
                target::wildcard(&text(&v[1]), ""),
                text(&v[2]),
                "line {}",
                line + 1
            ),
            "target" => {
                let name = text(&v[1]);
                let need = target::needs(&name, int(&v[2]) as usize, int(&v[3]) as usize);
                assert_eq!(need, boolean(&v[5]));
                assert_eq!(
                    target::key(true, &text(&v[4]), &name, "*.example.org", false, need),
                    text(&v[6])
                );
            }
            "exit" => {
                let (region, ip) = exits::parse(text(&v[1]).as_bytes());
                assert_eq!(region, text(&v[2]));
                assert_eq!(ip.map(|a| a.to_string()).unwrap_or_default(), text(&v[3]));
            }
            "rank" => {
                let now = int(&v[1]);
                let nodes: Vec<_> = v[3]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| {
                        let p = &r[0];
                        Entry {
                            name: text(&p[0]).into(),
                            delay: int(&p[1]) as u16,
                            live: boolean(&p[2]),
                            udp: boolean(&p[3]),
                            weight: float(&r[1]),
                            last: int(&r[2]),
                            factor: float(&r[3]),
                            // The reference holds the weighted score to the same bar.
                            floor: super::weight::ALLOWED,
                            excluded: false,
                            deferred: false,
                            blocked: false,
                        }
                    })
                    .collect();
                let ranking = ranking::historical(&nodes, now);
                assert_eq!(ranking.len(), v[4].as_array().map_or(0, Vec::len));
                for (j, (idx, w)) in ranking.iter().enumerate() {
                    assert_eq!(&*nodes[*idx].name, text(&v[4][j]));
                    err.check("historical", *w, float(&v[5][j]));
                }
                let order = ranking::order(&nodes, now, boolean(&v[2]), int(&v[7]) as u16, None);
                let actual: Vec<_> = order.iter().map(|i| nodes[*i].name.as_ref()).collect();
                assert_eq!(serde_json::json!(actual), v[6], "line {}", line + 1);
            }
            "event" => {
                let (now, enabled, udp) = (int(&v[1]), boolean(&v[2]), boolean(&v[3]));
                let h = &mut histories[usize::from(enabled)];
                let window = v[12]
                    .as_object()
                    .map(|o| (int(&o["SegsOut"]), int(&o["RetransSegs"])));
                let s = Sample {
                    host: "*.test.org".into(),
                    raw_host: "test.org".into(),
                    ip: "1.2.3.4".into(),
                    port: 80,
                    udp,
                    failed: boolean(&v[4]),
                    connect_ms: int(&v[5]),
                    latency_ms: int(&v[6]),
                    upload: float(&v[7]) / 1048576.,
                    download: float(&v[8]) / 1048576.,
                    peak: [float(&v[9]) / 1024., float(&v[10]) / 1024.],
                    minutes: float(&v[11]) / 60000.,
                    window,
                    loss: window.map_or(0., |(sent, lost)| lost as f64 / sent as f64),
                    ..Default::default()
                };
                h.observe(&s);
                let f = h.features(&s, now);
                let (score, _) = ranking::score(h, &s, now, 1., enabled.then_some(&m), Some(&f));
                let idx = usize::from(udp);
                h.weights[idx] = ranking::ema(h.weights[idx], score);
                h.last = now;
                let r = &v[13];
                for (value, k) in [
                    (h.success, "success"),
                    (h.failure, "failure"),
                    (h.last, "last_used"),
                    (h.connect_ms, "connect_time"),
                    (h.latency_ms, "latency"),
                    (h.sent, "cumul_sent"),
                    (h.retrans, "cumul_retrans"),
                ] {
                    assert_eq!(value, r[k].as_u64().unwrap_or(0));
                }
                for (value, k) in [
                    (h.upload, "upload_total"),
                    (h.download, "download_total"),
                    (h.minutes, "connection_duration"),
                    (h.up_max, "max_upload_rate"),
                    (h.down_max, "max_download_rate"),
                    (h.ema, "loss_rate"),
                ] {
                    err.check("history", value, r[k].as_f64().unwrap_or_default());
                }
                for (k, w) in ["tcp", "udp"].iter().zip(h.weights) {
                    err.check("stored", w, r["weights"][*k].as_f64().unwrap_or_default());
                }
            }
            "route" => {
                let enabled = boolean(&v[1]);
                let host = text(&v[2]);
                let route = &mut routed[usize::from(enabled)];
                route.freeze(int(&v[5]));
                for (node, x) in ["a", "b"].into_iter().zip(v[3].as_array().unwrap()) {
                    let sample = Sample {
                        host: target::wildcard(&host, ""),
                        raw_host: host.clone(),
                        port: 443,
                        connect_ms: int(&x[0]),
                        latency_ms: int(&x[1]),
                        upload: float(&x[2]) / 1048576.,
                        download: float(&x[3]) / 1048576.,
                        peak: [float(&x[4]) / 1024., float(&x[5]) / 1024.],
                        minutes: float(&x[6]) / 60000.,
                        ..Default::default()
                    };
                    route.observe(node, sample.clone(), false);
                    route.observe(node, sample, false);
                }
                let chosen = route.leaf(&host);
                assert_eq!(chosen, text(&v[4]), "routing {v}");
                if enabled {
                    changes += usize::from(chosen != traditional);
                } else {
                    traditional = chosen;
                }
            }
            "batch" => {
                let r = crate::SmartRetries::tcp_batch(
                    int(&v[1]) as usize,
                    int(&v[2]) as usize,
                    boolean(&v[3]),
                );
                assert_eq!(
                    (r.start, r.end),
                    (int(&v[4]) as usize, int(&v[5]) as usize),
                    "{v}"
                );
            }
            "tcp" | "udp" => {
                use crate::SmartRetries;
                let total = int(&v[1]) as usize;
                let nodes: Vec<_> = (0..total)
                    .map(|i| Entry {
                        name: format!("fail{i}").into(),
                        weight: 0.,
                        last: 0,
                        factor: 1.,
                        floor: super::weight::ALLOWED,
                        delay: (1 + i * 50) as u16,
                        live: true,
                        udp: true,
                        blocked: false,
                        deferred: false,
                        excluded: false,
                    })
                    .collect();
                if v[0] == "udp" {
                    let count = SmartRetries::udp_attempts(total);
                    let order = ranking::order(&nodes, 0, true, 0, None);
                    let names: Vec<_> = order
                        .iter()
                        .cycle()
                        .take(count)
                        .map(|&i| nodes[i].name.as_ref())
                        .collect();
                    assert_eq!(serde_json::json!(names), v[2], "{v}");
                } else {
                    let mut pins = super::store::Records::default();
                    if boolean(&v[2]) {
                        pins.pin(
                            PinKey::test("site", false),
                            &nodes.last().unwrap().name,
                            100,
                        );
                    }
                    let (pin, _) = pins.lookup(&PinKey::test("site", false), 101);
                    let order = ranking::order(&nodes, 101, false, 0, pin.as_deref());
                    let mut batches = Vec::new();
                    for round in 0..SmartRetries::MAX_ATTEMPTS {
                        let group = SmartRetries::tcp_batch(order.len(), round, pin.is_some());
                        if group.is_empty() {
                            break;
                        }
                        let mut names: Vec<_> =
                            group.map(|i| nodes[order[i]].name.as_ref()).collect();
                        names.sort_unstable();
                        batches.push(names);
                    }
                    assert_eq!(serde_json::json!(batches), v[3], "{v}");
                    pins.winners.remove(&PinKey::test("site", false));
                    assert_eq!(
                        pins.lookup(&PinKey::test("site", false), 102)
                            .0
                            .map_or(0, |p| p.len()),
                        int(&v[4]) as usize
                    );
                }
            }
            "timeout" => assert_eq!(ranking::timeout_ms(int(&v[1])), int(&v[2])),
            "mad" => {
                let d: Vec<_> = v[1].as_array().unwrap().iter().map(float).collect();
                let (a, u, t, g) = ranking::mad(&d);
                assert_eq!(
                    (a, u, u64::from(g)),
                    (boolean(&v[2]), boolean(&v[3]), int(&v[5])),
                    "{v}"
                );
                err.check("mad", t, float(&v[4]));
            }
            "response" => {
                let h = concord_download::FetchHead {
                    status: int(&v[2]) as u16,
                    headers: vec![(text(&v[3][0]), text(&v[3][1]))],
                };
                let a = super::response::classify_at(
                    &h,
                    text(&v[4]).as_bytes(),
                    std::time::Duration::from_nanos(int(&v[1])),
                );
                assert_eq!(
                    (
                        a.action as u64,
                        a.reason,
                        a.ttl.as_nanos() as u64,
                        a.control,
                        a.regional()
                    ),
                    (
                        int(&v[5]),
                        v[6].as_str().unwrap(),
                        int(&v[7]),
                        boolean(&v[8]),
                        boolean(&v[9])
                    ),
                    "{v}"
                );
            }
            "eligible" => {
                let s = Sample {
                    raw_host: text(&v[1]),
                    inner: boolean(&v[2]),
                    udp: boolean(&v[3]),
                    port: int(&v[4]) as u16,
                    download: float(&v[5]),
                    ..Default::default()
                };
                assert_eq!(s.eligible(), boolean(&v[6]), "{v}");
            }
            "throttle" => {
                let at = int(&v[1]);
                let node = text(&v[2]).into();
                assert_eq!(throttle.allow("target", &node, at), boolean(&v[3]), "{v}");
                if boolean(&v[4]) {
                    throttle.finish(
                        "target",
                        &node,
                        super::response::classify(
                            &concord_download::FetchHead {
                                status: 403,
                                headers: vec![],
                            },
                            b"",
                            at,
                        ),
                        at,
                    );
                }
            }
            "bucket" => assert_eq!(bucket.take(int(&v[1])), boolean(&v[2]), "{v}"),
            "identity" => assert_eq!(exits::identity(text(&v[1]).parse().unwrap()), text(&v[2])),
            "suspect" => {
                let k = text(&v[2]);
                let id = text(&v[3]);
                let at = int(&v[4]);
                let result = match v[1].as_str().unwrap() {
                    "fail" => tracker.note(&k, &id, false, at),
                    "ok" => tracker.note(&k, &id, true, at),
                    "defer" => tracker.defer(&k, &id, at),
                    "claim" => tracker.claim(&k, &id, at),
                    "clear" => {
                        tracker.clear(&k);
                        false
                    }
                    op => panic!("unknown {op}"),
                };
                assert_eq!(result, boolean(&v[5]), "{v}");
                assert_eq!(tracker.suspected("sg", at), boolean(&v[6]), "{v}");
            }
            "answer" => {
                let at = int(&v[1]);
                if boolean(&v[2]) {
                    answer.record(2, at, false, 3, 60);
                }
                assert_eq!(if answer.until > at { 2 } else { 0 }, int(&v[3]), "{v}");
            }
            "backoff" => {
                let at = int(&v[1]);
                let host = text(&v[2]);
                let node = text(&v[3]).into();
                let (status, body) = match v[4].as_str().unwrap() {
                    "answered" => (204, ""),
                    "forbidden" => (403, ""),
                    "challenge" => (403, ""),
                    "origin error" => (500, ""),
                    "region unavailable" => (403, "unsupported country"),
                    other => panic!("unknown {other}"),
                };
                let headers = if v[4] == "challenge" {
                    vec![("Cf-Mitigated".into(), "challenge".into())]
                } else {
                    vec![]
                };
                let verdict = super::response::classify(
                    &concord_download::FetchHead { status, headers },
                    body.as_bytes(),
                    at,
                );
                assert_eq!(throttle.held(&host, at), boolean(&v[5]), "before {v}");
                assert_eq!(
                    throttle.backoff(&host, &node, verdict, at),
                    boolean(&v[6]),
                    "drop {v}"
                );
                assert_eq!(throttle.held(&host, at), boolean(&v[7]), "after {v}");
            }
            "cache" => {
                let at = int(&v[1]);
                let udp = boolean(&v[2]);
                if boolean(&v[3]) {
                    pins.pin(PinKey::test("cache", udp), &"a".into(), at);
                }
                let (names, expired) = pins.lookup(&PinKey::test("cache", udp), at);
                assert_eq!(names.is_some() && !expired, boolean(&v[4]));
                assert_eq!(serde_json::to_value(names).unwrap(), v[5]);
                assert_eq!(expired, boolean(&v[6]));
            }
            "restore" => {
                let at = int(&v[1]);
                let profile = crate::tests::profile(super::learning::tests::CONFIG);
                let tmp = tempfile::tempdir().unwrap();
                let home = concord_platform::HomeDir::new(tmp.path());
                let state = super::store::State::open(&profile, &home, at);
                let h = &histories[usize::from(boolean(&v[2]))];
                concord_common::sync::lock(&state.groups["s"])
                    .targets
                    .entry("*.test.org".into())
                    .or_default()
                    .insert("a".into(), h.clone());
                state.save(&home).unwrap();
                drop(state);
                let restored = super::store::State::open(&profile, &home, at);
                let data = concord_common::sync::lock(&restored.groups["s"]);
                let snapshot = &data.targets["*.test.org"]["a"];
                assert_eq!(
                    serde_json::to_value(snapshot).unwrap(),
                    serde_json::to_value(h).unwrap()
                );
                let r = &v[3];
                for (value, k) in [
                    (snapshot.success, "success"),
                    (snapshot.failure, "failure"),
                    (snapshot.last, "last_used"),
                    (snapshot.connect_ms, "connect_time"),
                    (snapshot.latency_ms, "latency"),
                    (snapshot.sent, "cumul_sent"),
                    (snapshot.retrans, "cumul_retrans"),
                ] {
                    assert_eq!(value, int(&r[k]));
                }
                for (k, w) in ["tcp", "udp"].iter().zip(snapshot.weights) {
                    err.check("restored", w, float(&r["weights"][*k]));
                }
            }
            "retryStop" => {
                use concord_common::CoreError;
                let missing: std::io::Error = CoreError::IpNotFound("missing".into()).into();
                let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
                for (expected, err, success_at) in [
                    (&v[1], &missing, 0),
                    (&v[2], &refused, 1),
                    (&v[3], &refused, 2),
                ] {
                    let mut times = Vec::new();
                    for i in 0..crate::SmartRetries::TUNNEL_CALLS {
                        if i + 1 == success_at || !crate::Outbounds::smart_retryable(err) {
                            times.push(0);
                            break;
                        }
                        times.push(
                            crate::SmartRetries::tunnel_wait(i, random.random()).as_nanos() as u64,
                        );
                    }
                    assert_eq!(serde_json::json!(times), *expected);
                }
            }
            "retry" => {
                let waits = v[1].as_array().unwrap();
                assert_eq!(waits.len(), retries.len());
                for (i, (expected, (a, b))) in waits.iter().zip(&mut retries).enumerate() {
                    let ns = int(expected);
                    let actual =
                        crate::SmartRetries::tunnel_wait(i, random.random()).as_nanos() as u64;
                    assert!(
                        (crate::SmartRetries::tunnel_wait(i, 0.).as_nanos()
                            ..=crate::SmartRetries::tunnel_wait(i, 1.).as_nanos())
                            .contains(&u128::from(ns))
                    );
                    if i == 0 {
                        assert_eq!(ns, actual);
                    }
                    a.push(ns);
                    b.push(actual);
                }
            }
            "scope" => {
                let (now, udp, code) = (int(&v[1]), boolean(&v[2]), int(&v[3]) as u8);
                let site = format!("site{code}.org");
                let rule = format!("rule{code}");
                let node: std::sync::Arc<str> = "node".into();
                let confirmed = scopes.mark_failure(super::store::FailureEvent {
                    site: &site,
                    target: &rule,
                    node: &node,
                    code,
                    udp,
                    now,
                    max: 3,
                    limit: 2,
                });
                assert_eq!(confirmed, boolean(&v[4]), "{v}");
                for (key, expected) in [(&site, &v[5]), (&rule, &v[6])] {
                    let actual = scopes
                        .hosts
                        .get(&super::store::Records::scope(key, udp))
                        .and_then(|m| m.get(&node))
                        .filter(|f| f.until > now)
                        .map_or(0, |f| f.code);
                    assert_eq!(u64::from(actual), int(expected), "{key} {v}");
                }
            }
            "fail" => {
                let (now, udp) = (int(&v[1]), boolean(&v[2]));
                let state = &mut fails[usize::from(udp)];
                assert_eq!(state.note(3, now, udp, 3), boolean(&v[3]));
                assert_eq!(state.until > now, boolean(&v[4]));
            }
            "rate" => assert_eq!(rate.push(int(&v[1]), int(&v[2])), int(&v[3])),
            "csv" => {
                let h = History {
                    success: 2,
                    ..Default::default()
                };
                let s = Sample {
                    host: "*.test.net".into(),
                    raw_host: "test.net".into(),
                    port: 443,
                    upload: float(&v[2]),
                    ..Default::default()
                };
                let t = int(&v[1]);
                let w = weight::traditional(&h, &s, t, 1.);
                csv.push_str(&collector::row(
                    &h.features(&s, t),
                    "g",
                    "a,\"b",
                    &s,
                    w,
                    false,
                    t,
                ));
            }
            "reload" => {
                assert!(Model::parse(&fs::read(dir.join("go.csv")).unwrap()).is_none());
                let f = History {
                    success: 2,
                    ..Default::default()
                }
                .features(&Sample::default(), 0);
                err.check("retained", m.predict(f).unwrap(), float(&v[1]));
                assert!(boolean(&v[2]));
            }
            _ => panic!("unexpected fixture {kind}"),
        }
    }
    assert_eq!(csv, fs::read_to_string(dir.join("go.csv")).unwrap());
    // Go's global randv2 source is not seedable through slowdown. Compare
    // empirical CDFs including ties at the one-second cap. For two sets of
    // 2048 draws the two-sample KS bound at 0.09 is below 2e-7 per round.
    assert_eq!(counts["retry"], 2048);
    assert_eq!(counts["retryStop"], 1);
    let mut worst = 0f64;
    for (a, b) in &mut retries {
        a.sort_unstable();
        b.sort_unstable();
        for x in a.iter().chain(b.iter()) {
            let ca = a.partition_point(|y| y <= x);
            let cb = b.partition_point(|y| y <= x);
            worst = worst.max(ca.abs_diff(cb) as f64 / a.len() as f64);
        }
    }
    eprintln!("Maximum retry KS {worst}");
    assert!(worst <= 0.09);
    assert_eq!(inputs.len(), 10000);
    assert_eq!(counts["route"], 128);
    assert_eq!(counts["udp"], 8);
    assert_eq!(counts["tcp"], 20);
    assert_eq!(counts["scope"], 43);
    eprintln!("Winner changed with model in {changes} / 64 pairs");
    eprintln!(
        "cases {counts:?}, (values, maximum absolute, maximum relative) {:?}",
        err.values
    );
    let start = Instant::now();
    for f in &inputs {
        std::hint::black_box(m.predict(std::hint::black_box(*f)));
    }
    eprintln!("10000 predictions {:?}", start.elapsed());
}
