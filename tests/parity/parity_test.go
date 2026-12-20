// The only fakes here are transport endpoints. All scores, learning, transforms,
// timeouts and routing decisions below come from the pinned Go packages.
package outboundgroup

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/metacubex/bbolt"
	"github.com/metacubex/http"
	"github.com/metacubex/mihomo/component/smart"
	l "github.com/metacubex/mihomo/component/smart/lightgbm"
	"github.com/metacubex/mihomo/component/smart/tcpstats"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
	"math"
	"math/rand"
	"net/netip"
	"os"
	"path/filepath"
	"sort"
	"testing"
	"testing/synctest"
	"time"
)

type parityNode struct {
	C.Proxy
	N          string
	Delay      uint16
	Alive, UDP bool
}

func (p parityNode) Name() string                      { return p.N }
func (p parityNode) Type() C.AdapterType               { return C.Direct }
func (p parityNode) LastDelayForTestUrl(string) uint16 { return p.Delay }
func (p parityNode) AliveForTestUrl(string) bool       { return p.Alive }
func (p parityNode) SupportUDP() bool                  { return p.UDP }
func (p parityNode) MarshalJSON() ([]byte, error) {
	return json.Marshal([]any{p.N, p.Delay, p.Alive, p.UDP})
}

type failedPacket struct {
	parityNode
	attempts *[]string
}

func (p failedPacket) ListenPacketContext(ctx context.Context, md *C.Metadata) (C.PacketConn, error) {
	*p.attempts = append(*p.attempts, p.N)
	return nil, fmt.Errorf("refused")
}
func (p failedPacket) Type() C.AdapterType { return C.Reject }

type tcpStart struct {
	at   int64
	name string
}
type failedTCP struct {
	parityNode
	attempts chan<- tcpStart
}

func (p failedTCP) Type() C.AdapterType { return C.Reject }
func (p failedTCP) DialContext(ctx context.Context, md *C.Metadata) (C.Conn, error) {
	p.attempts <- tcpStart{time.Now().UnixMilli(), p.N}
	// Virtual time advances only after every member of the batch has started.
	time.Sleep(time.Millisecond)
	return nil, fmt.Errorf("refused")
}

func TestConcordParity(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		check := func(err error) {
			if err != nil {
				t.Fatal(err)
			}
		}
		dir := os.Getenv("PARITY_DIR")
		out, err := os.Create(filepath.Join(dir, "cases"))
		check(err)
		defer out.Close()
		encoder := json.NewEncoder(out)
		emit := func(row ...any) { check(encoder.Encode(row)) }
		db, err := bbolt.Open(filepath.Join(dir, "test.db"), 0600, nil)
		check(err)
		defer db.Close()
		store := smart.NewStore(db)
		model := &l.WeightModel{}
		check(model.ParityLoad(os.Getenv("PARITY_MODEL")))
		rng := rand.New(rand.NewSource(1348))
		hosts := []string{"", "qq.cn", "live.video.org", "A.example.com", "dns.google", "api.service.io", "game.test", "rtc.test", "*.foo.com", "[::1]", "a.b.c.uk", "node-5.site.org", "123abcdef.site.org", "com", "not an.example", "x..", "a.b.c.com.cn", "中文.测试", "1.1.1.1"}
		ips := []string{"", "10.0.1.2", "2001:db8::1", "fc00::1", "fe80::2", "::1", "127.0.0.1", "100.64.0.1", "192.0.2.3", "2606:4700::1", "1.2.3.4", "not-ip"}
		asns := []string{"", "AS123 Demo", "13335 Cloudflare", "AS64512", "AS4294967295", "google", "asasd", "AS999", "10000", "12345678901", "AS15169 Google LLC"}
		countries := []string{"", "CN", "sg", "US", "TW", "ZZ", "HK", "EU", "GB"}
		sample := func(a []string) string { return a[rng.Intn(len(a))] }
		edge := []float64{0, 0.000001, 0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1, 5, 10, 15, 20, 60, 100, 150, 500, 1000, 2000, 3000, 5000, 20000, 100000}
		num := func() float64 {
			if rng.Intn(3) == 0 {
				return edge[rng.Intn(len(edge))]
			}
			return math.Pow(10, rng.Float64()*11-5)
		}
		now := time.Now().Unix()
		for n := 0; n < 10000; n++ {
			udp := n%2 == 1
			i := smart.ModelInput{Success: rng.Int63n(1500), Failure: rng.Int63n(50), ConnectTime: int64(num()), Latency: int64(num()),
				UploadTotal: num(), HistoryUploadTotal: num(), DownloadTotal: num(), HistoryDownloadTotal: num(), MaxuploadRate: num(), MaxdownloadRate: num(),
				HistoryMaxUploadRate: num(), HistoryMaxDownloadRate: num(), ConnectionDuration: num(), HistoryConnectionDuration: num(),
				LastUsed: now - rng.Int63n(800*3600), IsUDP: udp, IsTCP: !udp, ConnectionFailed: n%9 == 0,
				LossRate: rng.Float64(), CumulLossRate: rng.Float64() / 50, EmaLossRate: rng.Float64() / 20,
				DestIPASN: sample(asns), Host: sample(hosts), DestIP: sample(ips), DestPort: uint16(rng.Intn(65536)), DestGeoIP: []string{sample(countries)}, ExitRegion: sample(countries), ExitASN: sample(asns)}
			priority := 0.1 + 2*rng.Float64()
			if n < 2 {
				i = smart.ModelInput{Success: int64(n), IsTCP: true}
			}
			if n%4 == 2 {
				i.LossRate = 0
				i.CumulLossRate = 0
				i.LastUsed = 0
				i.DestPort = []uint16{0, 22, 53, 443, 80, 8080, 27015, 993}[rng.Intn(8)]
			}
			if n%5 == 4 {
				i.Host = ""
			}
			if n >= 2 && n < 25 {
				i.LastUsed = now - []int64{24, 72, 168, 720, 721}[n%5]*3600
				i.Success = 2
				i.Failure = 0
				i.UploadTotal = edge[n%len(edge)]
			}
			raw, scaled, pred := model.ParityFeatures(&i)
			traditional, _ := smart.CalculateWeight(&i, priority)
			final, used := model.PredictWeight(&i, priority)
			old := num()
			emit("model", now, i, priority, smart.ParityScene(&i), raw, scaled, pred, traditional, final, used, old, updateEMA(old, final))
		}
		for _, host := range hosts {
			emit("host", host, smart.GetEffectiveTarget(host, ""))
		}
		for _, key := range []string{"", "GeoIP [cn]", "Domain [test]", "RuleSet [as13335]", "RuleSet [gfw]", "GeoSite [category-ads]", "RuleSet [abc]", "GeoIP [cloudflare]"} {
			for _, count := range []int{0, 9999, 10000} {
				for _, distinct := range []int{0, 5, 6} {
					for _, asn := range []string{"", "13335", "64512"} {
						need := smart.NeedsASNKey(key, count, distinct)
						emit("target", key, count, distinct, asn, need, smart.SmartTargetKey(true, asn, key, "*.example.org", "", need))
					}
				}
			}
		}
		for _, body := range []string{"loc=SG\nip=2001:db8::1", "not a trace", `{"country_code":"DE","ip":"1.1.1.1"}`, `{"country":"JP"}`} {
			r, a := smart.ParseExitAnswer([]byte(body))
			emit("exit", body, r, a)
		}
		for slot := 0; slot < 32; slot++ {
			x := make([]float64, 32)
			x[slot] = math.NaN()
			emit("missing", slot, model.ParityPredict(x))
		}
		evidence := map[string]map[string]int{}
		for _, rule := range []string{"RuleSet [music]", "GeoSite [video]", "RuleSet [maps]"} {
			evidence[rule] = map[string]int{}
			for _, asn := range []string{"64510", "64510", "64510", "64510", "64511", "64512"} {
				evidence[rule][asn]++
				emit("claim", rule, asn, smart.ClaimedASNRules(evidence))
			}
		}

		s := &Smart{GroupBase: NewGroupBase(GroupBaseOption{Name: "g", Type: C.Smart, MaxFailedTimes: 3}), configName: "config", store: store, ctx: context.Background(), sampleRate: 1}
		s.hostFailLimit.Store(5)
		s.exitWatch = smart.NewExitWatcher(smart.ExitWatcherOptions{Name: "g", Config: "config", Store: store, WantASN: func() bool { return false }})
		s.applyPolicyPriority("n1:1.5;n3:0.7")
		for n := 0; n < 700; n++ {
			if n >= 500 {
				s.tolerance = uint16(5 + n%120)
			}
			all := []C.Proxy{}
			stats := map[string][]byte{}
			udp := n%2 == 0
			meta := &C.Metadata{Host: "demo.org", WildcardTarget: "*.demo.org", SmartTarget: "*.demo.org", NetWork: C.TCP}
			if udp {
				meta.NetWork = C.UDP
			}
			var rows [][]any
			for j := 0; j < 12; j++ {
				name := fmt.Sprintf("n%d", j)
				p := parityNode{nil, name, uint16(rng.Intn(400)), j == 0 || rng.Intn(8) != 0, j == 0 || rng.Intn(4) != 0}
				all = append(all, p)
				w := rng.Float64() * 2
				if j == 0 {
					w = 1.5
				} else if j%3 == 0 {
					w = 0
				}
				if n >= 500 {
					w = 0
				}
				last := now - rng.Int63n(760*3600)
				rows = append(rows, []any{p, w, last, s.getPriorityFactor(name)})
				b, err := json.Marshal(smart.StatsRecord{LastUsed: last, Weights: map[string]float64{smart.WeightTypeTCP: w, smart.WeightTypeUDP: w}})
				check(err)
				stats[name] = b
			}
			names, weights, err := store.ParityRank(meta.SmartTarget, stats, udp)
			if n < 500 {
				check(err)
			} else if err == nil || err.Error() != "no best node with enough weight" || len(names) > 0 {
				t.Fatal("unexpected cold ordering", names, err)
			}
			result, _ := s.filterProxies(meta, meta.WildcardTarget, nil, names, weights, all, 10, udp)
			chosen := []string{}
			for _, p := range result {
				chosen = append(chosen, p.Name())
			}
			emit("rank", now, udp, rows, names, weights, chosen, s.tolerance)
		}
		for _, use := range []bool{false, true} {
			s.useLightGBM = use
			s.weightModel = model
			p := parityNode{nil, fmt.Sprintf("test%v", use), 42, true, true}
			for n := 0; n < 128; n++ {
				m := &C.Metadata{Host: "test.org", SmartTarget: "*.test.org", WildcardTarget: "*.test.org", NetWork: C.TCP, DstPort: 80, DstIP: netip.MustParseAddr("1.2.3.4")}
				if n%3 == 0 {
					m.NetWork = C.UDP
				}
				ct, lt, up, down, ur, dr, dur := rng.Int63n(400), rng.Int63n(500), rng.Int63n(100000), rng.Int63n(200000), rng.Int63n(1000000), rng.Int63n(3000000), rng.Int63n(60000)
				var e error
				if n%7 == 2 {
					e = fmt.Errorf("refused")
					lt = 0
					down = 0
				}
				var window *tcpstats.Stats
				if n%4 == 1 && m.NetWork == C.TCP {
					window = &tcpstats.Stats{SegsOut: 300, RetransSegs: uint64(n % 25)}
				}
				s.membership++
				s.providerProxies = []C.Proxy{p}
				s.recordConnectionStats(m, p, ct, lt, up, down, ur, dr, dur, window, window, e)
				k := smart.FormatDBKey(smart.KeyTypeStats, s.configName, s.Name(), m.SmartTarget, p.Name())
				record := store.GetOrCreateAtomicRecord(k, s.Name(), s.configName, m.SmartTarget, p.Name()).CreateStatsSnapshot(k)
				emit("event", time.Now().Unix(), use, m.NetWork == C.UDP, e != nil, ct, lt, up, down, ur, dr, dur, window, record)
				time.Sleep(time.Second)
			}
		}
		store.FlushQueue(true)
		for _, use := range []bool{false, true} {
			name := fmt.Sprintf("test%v", use)
			emit("restore", time.Now().Unix(), use, store.ParityRestore("*.test.org", name))
		}
		for _, udp := range []bool{false, true} {
			key := smart.PinKey{Group: "g", Config: "config", Host: "cache", Network: C.TCP}
			if udp {
				key.Network = C.UDP
			}
			gen := smart.PinGeneration{Target: "cache", Membership: 1}
			pins := store.Pins()
			if !pins.Publish(pins.Begin(key, gen, 1, time.Now()), 1, time.Now()) {
				t.Fatal("cache publish")
			}
			for _, gap := range []int{0, 300, 299, 1, 1} {
				time.Sleep(time.Duration(gap) * time.Second)
				pin := pins.Peek(key, gen, time.Now())
				var names []string
				if pin.Winner == 1 {
					names = []string{"a"}
				}
				expired := pin.Expired
				emit("cache", time.Now().Unix(), udp, gap == 0, len(names) > 0 && !expired, names, expired)
			}
		}
		// Same pairs of traces with and without LightGBM. Compare the complete
		// record -> target ranking -> first eligible candidate path.
		for n := 0; n < 64; n++ {
			var inputs [][]int64
			for j := 0; j < 2; j++ {
				inputs = append(inputs, []int64{1 + rng.Int63n(450), 1 + rng.Int63n(450), 10000 + rng.Int63n(120000), 100000 + rng.Int63n(6000000), rng.Int63n(2000000), rng.Int63n(5000000), 100 + rng.Int63n(40000)})
			}
			for _, use := range []bool{false, true} {
				s.useLightGBM = use
				s.configName = fmt.Sprintf("route%v", use)
				host := fmt.Sprintf("compete%d.org", n)
				key := "*." + host
				meta := &C.Metadata{Host: host, SmartTarget: key, WildcardTarget: key, NetWork: C.TCP, DstPort: 443}
				all := []C.Proxy{}
				stats := map[string][]byte{}
				for j, x := range inputs {
					p := parityNode{nil, []string{"a", "b"}[j], 65535, true, true}
					all = append(all, p)
					for k := 0; k < 2; k++ {
						s.membership++
						s.providerProxies = []C.Proxy{p}
						s.recordConnectionStats(meta, p, x[0], x[1], x[2], x[3], x[4], x[5], x[6], nil, nil, nil)
					}
					id := smart.FormatDBKey(smart.KeyTypeStats, s.configName, s.Name(), key, p.Name())
					rec := store.GetOrCreateAtomicRecord(id, s.Name(), s.configName, key, p.Name()).CreateStatsSnapshot(id)
					data, err := json.Marshal(rec)
					check(err)
					stats[p.Name()] = data
				}
				names, weights, err := store.ParityRank(key, stats, false)
				check(err)
				selected, _ := s.filterProxies(meta, key, nil, names, weights, all, 10, false)
				emit("route", use, host, inputs, selected[0].Name(), time.Now().Unix())
			}
		}

		for _, udp := range []bool{false, true} {
			key := smart.NetScopedTarget("fail.org", udp)
			m := &C.Metadata{Host: "fail.org"}
			for _, gap := range []int{0, 1, 1, 180, 86401} {
				time.Sleep(time.Duration(gap) * time.Second)
				block := store.UpdateHostStatus("g", "config", key, m, "node", 3, 5, false, true, 3, map[bool]time.Duration{true: 3 * time.Minute}[udp])
				fail, _ := store.GetHostStatus("g", "config", key, 5)
				emit("fail", time.Now().Unix(), udp, block, fail["node"] != 0)
			}
		}
		rate := statistic.ParityWindow()
		for n := 0; n < 512; n++ {
			time.Sleep(time.Duration(rng.Intn(250)) * time.Millisecond)
			b := rng.Int63n(1 << 18)
			emit("rate", time.Now().UnixMilli(), b, rate(b))
		}
		csv := l.ParityCollector(filepath.Join(dir, "go.csv"))
		for n := 0; n < 32; n++ {
			m := &C.Metadata{Host: "test.net", DstPort: 443}
			i := &smart.ModelInput{Success: 2, Host: "*.test.net", GroupName: "g", NodeName: "a,\"b", IsTCP: true, DestPort: 443, UploadTotal: float64(n)}
			w, _ := smart.CalculateWeight(i, 1)
			csv.AddSample(i, m, w, "Traditional")
			emit("csv", time.Now().Unix(), n)
		}
		check(csv.Close())
		if model.ParityLoad(filepath.Join(dir, "go.csv")) == nil {
			t.Fatal("accepted invalid model")
		}
		input := &smart.ModelInput{Success: 2, IsTCP: true}
		w, ok := model.PredictWeight(input, 1)
		emit("reload", w, ok)
		for _, ip := range []string{"10.0.0.1", "192.0.2.5", "2001:db8::1", "::ffff:192.0.2.5"} {
			emit("identity", ip, smart.ExitKey(netip.MustParseAddr(ip)))
		}
		for n := 0; n < 15; n++ {
			for _, pin := range []bool{false, true} {
				for i := 0; i < 5; i++ {
					a, b := smartDialBatchBounds(n, i, pin)
					emit("batch", n, i, pin, a, b)
				}
			}
		}
		for j, v := range []int64{0, 1, 2, 10, 99, 500, 800, 999, 1000, 1001, 5000, 999999} {
			p := parityNode{nil, fmt.Sprintf("timeout%d", j), 12, true, true}
			md := &C.Metadata{SmartTarget: "budget"}
			k := smart.FormatDBKey(smart.KeyTypeStats, s.configName, s.Name(), md.SmartTarget, p.Name())
			store.GetOrCreateAtomicRecord(k, s.Name(), s.configName, md.SmartTarget, p.Name()).SetConnectTime(v)
			emit("timeout", v, s.dialTimeout(md, p, C.DefaultTCPTimeout).Milliseconds())
		}
		for n := 0; n < 1024; n++ {
			delays := []float64{}
			for j := 0; j < n%23; j++ {
				v := float64(rng.Intn(3400) + 1)
				if n%3 == 0 {
					v = 65
				}
				if rng.Intn(5) == 0 {
					v = 65535
				}
				delays = append(delays, v)
			}
			anomaly, unstable, threshold, grade := s.calcMADMetrics(delays)
			emit("mad", delays, anomaly, unstable, threshold, grade)
		}
		for n := 0; n < 512; n++ {
			udp := n%2 == 0
			md := &C.Metadata{Host: "many.org", SmartTarget: "*.many.org", WildcardTarget: "*.many.org", NetWork: C.TCP}
			if udp {
				md.NetWork = C.UDP
			}
			all := []C.Proxy{}
			var rows [][]any
			s.tolerance = uint16(rng.Intn(90))
			for j := 0; j < 20+n%120; j++ {
				p := parityNode{nil, fmt.Sprintf("n%d", j), uint16(1 + rng.Intn(300)), rng.Intn(8) != 0, rng.Intn(4) != 0}
				all = append(all, p)
				rows = append(rows, []any{p, 0, now, s.getPriorityFactor(p.N)})
			}
			result, _ := s.filterProxies(md, md.WildcardTarget, nil, nil, nil, all, 10, udp)
			chosen := []string{}
			for _, p := range result {
				chosen = append(chosen, p.Name())
			}
			emit("rank", now, udp, rows, nil, nil, chosen, s.tolerance)
		}
		for _, status := range []int{100, 199, 200, 204, 300, 302, 307, 400, 401, 403, 404, 405, 421, 429, 451, 500, 501, 502, 503, 504, 599} {
			for _, body := range []string{"", "cf-error-details", "region", "NOT_AVAILABLE_IN_YOUR_COUNTRY", "所在地区不可用", "お住まいの地域", "cf.errors.css"} {
				for _, pair := range [][2]string{{"", ""}, {"Retry-After", "1"}, {"Retry-After", "600"}, {"Retry-After", "0"}, {"Retry-After", "-1"}, {"Retry-After", "junk"}, {"Retry-After", "9999999"}, {"Retry-After", time.Now().Add(901 * time.Second).UTC().Format(http.TimeFormat)}, {"X-Ratelimit-Reset", fmt.Sprint(time.Now().Unix() + 180)}, {"X-Ratelimit-Remaining", "0"}, {"Location", "/unsupported-region"}, {"Location", "/country/blockED"}, {"Location", "/sign-in"}, {"Cf-Mitigated", " challenge "}, {"X-Amzn-Waf-Action", "CAPTCHA"}, {"X-Amzn-Waf-Action", "allow"}, {"Retry-After", "9223372036854775809"}} {
					h := http.Header{}
					if pair[0] != "" {
						h.Set(pair[0], pair[1])
					}
					verdict := smart.ClassifyResponse(status, h, []byte(body), time.Now())
					emit("response", time.Now().UnixNano(), status, pair, body, verdict.Action, verdict.Reason, verdict.TTL.Nanoseconds(), verdict.ControlSuccess, smart.RegionEvidence(verdict.Reason))
				}
			}
		}
		for _, host := range []string{"", "api.example.org"} {
			for _, inner := range []bool{false, true} {
				for _, udp := range []bool{false, true} {
					for _, port := range []uint16{80, 443, 8443} {
						for _, size := range []float64{0, 0.029999, 0.03, 1} {
							md := &C.Metadata{Host: host, DstPort: port}
							if inner {
								md.Type = C.INNER
							}
							emit("eligible", host, inner, udp, port, size, smart.ResponseProbeEligible(md, size, udp))
						}
					}
				}
			}
		}
		var th smart.ProbeThrottle
		stamp := time.Now()
		for n := 0; n < 300; n++ {
			stamp = stamp.Add(time.Duration(rng.Intn(9)) * time.Second)
			node := fmt.Sprint(rng.Intn(10))
			ok := th.AllowNode("target", node, stamp)
			fail := ok && n%3 == 0
			if fail {
				th.NoteFailure("target", node, stamp)
			}
			emit("throttle", stamp.Unix(), node, ok, fail)
		}
		stamp = time.Now()
		for n := 0; n < 150; n++ {
			stamp = stamp.Add(time.Duration(rng.Intn(300)) * time.Millisecond)
			emit("bucket", stamp.UnixMilli(), smart.AllowGlobalProbe(stamp))
		}
		var tracker smart.SuspectTracker
		for _, ev := range []struct {
			op, k, id string
			sec       int
		}{
			{"fail", "sg", "a", 0}, {"fail", "sg", "a", 1}, {"fail", "sg", "b", 2}, {"ok", "hk", "a", 3}, {"ok", "sg", "c", 4}, {"ok", "hk", "d", 5}, {"defer", "sg", "a", 6}, {"claim", "sg", "a", 7}, {"claim", "sg", "b", 8}, {"defer", "sg", "b", 1807}, {"claim", "sg", "b", 1808}, {"claim", "sg", "a", 1817}, {"clear", "sg", "a", 1818}, {"fail", "sg", "z", 1819}, {"ok", "hk", "u", 1820}, {"fail", "sg", "y", 2421}, {"fail", "sg", "x", 2422},
		} {
			at := time.Now().Add(time.Duration(ev.sec) * time.Second)
			raised := false
			switch ev.op {
			case "fail":
				raised = tracker.Note("site", ev.k, ev.id, at)
			case "ok":
				raised = len(tracker.NoteSuccess("site", ev.k, ev.id, at)) > 0
			case "defer":
				raised = tracker.Defer("site", ev.k, ev.id, at, smart.ProbeTimeout)
			case "claim":
				raised = tracker.TryHalfOpen("site", ev.k, ev.id, at, smart.ProbeTimeout)
			case "clear":
				tracker.Clear("site", ev.k)
			}
			emit("suspect", ev.op, ev.k, ev.id, at.Unix(), raised, tracker.Suspected("site", "sg", at))
		}
		for _, gap := range []int{0, 75, 905, 3605, 14405, 65} {
			time.Sleep(time.Duration(gap) * time.Second)
			md := &C.Metadata{Host: "answer.test"}
			store.UpdateHostStatus("g", "config", "answer", md, "node", 3, 2, true, true, 2, 60*time.Second)
			for _, step := range []int{0, 65, 840, 2700, 10800} {
				time.Sleep(time.Duration(step) * time.Second)
				f, _ := store.GetHostStatus("g", "config", "answer", 2)
				emit("answer", time.Now().Unix(), step == 0, f["node"])
				if f["node"] == 0 {
					break
				}
			}
		}
		for _, host := range []string{"one.test", "two.test"} {
			for _, ev := range []struct {
				gap          int
				node, reason string
			}{
				{0, "a", "forbidden"}, {1, "a", "forbidden"}, {0, "b", "challenge"}, {0, "b", "origin error"}, {3601, "c", "forbidden"},
				{1, "b", "forbidden"}, {0, "a", "origin error"}, {1, "b", "forbidden"}, {1799, "b", "region unavailable"}, {1800, "a", "forbidden"},
				{1, "b", "forbidden"}, {0, "c", "forbidden"}, {4, "a", "answered"}, {1, "a", "forbidden"}, {1, "b", "forbidden"},
			} {
				time.Sleep(time.Duration(ev.gap) * time.Second)
				was := smart.HostBackedOff("config", "g", host)
				drop := false
				if ev.reason == "answered" {
					smart.NoteHostAnswer("config", "g", host)
				} else {
					drop = smart.NoteHostRefusal("config", "g", host, ev.node, ev.reason)
				}
				emit("backoff", time.Now().Unix(), host, ev.node, ev.reason, was, drop, smart.HostBackedOff("config", "g", host))
			}
		}
		for _, n := range []int{1, 2, 3, 5, 9, 10, 11, 20} {
			s.membership++
			s.providerProxies = nil
			attempts := []string{}
			for i := 0; i < n; i++ {
				s.providerProxies = append(s.providerProxies, failedPacket{parityNode{nil, fmt.Sprintf("fail%d", i), uint16(1 + i*50), true, true}, &attempts})
			}
			md := &C.Metadata{Host: fmt.Sprintf("udp%d.org", n), DstPort: 443, NetWork: C.UDP}
			_, err := s.ListenPacketContext(context.Background(), md)
			if err == nil {
				t.Fatal("expected failure")
			}
			synctest.Wait()
			emit("udp", n, attempts)
		}

		for _, n := range []int{1, 2, 3, 4, 5, 8, 9, 10, 11, 20} {
			for _, pinned := range []bool{false, true} {
				s.membership++
				s.providerProxies = nil
				attempts := make(chan tcpStart, 128)
				for i := 0; i < n; i++ {
					s.providerProxies = append(s.providerProxies, failedTCP{parityNode{nil, fmt.Sprintf("fail%d", i), uint16(1 + i*50), true, true}, attempts})
				}
				md := &C.Metadata{Host: fmt.Sprintf("tcp%d%v.org", n, pinned), DstPort: 443, NetWork: C.TCP}

				if pinned {
					plan := s.selectProxies(md, false)
					if !store.Pins().Publish(plan.pin, uint32(n), time.Now()) {
						t.Fatal("tcp publish")
					}
				}
				_, err := s.DialContext(context.Background(), md)
				if err == nil {
					t.Fatal("expected TCP refusal")
				}
				synctest.Wait()
				close(attempts)
				var batches [][]string
				var prev int64
				for start := range attempts {
					if prev != start.at {
						batches = append(batches, nil)
						prev = start.at
					}
					last := len(batches) - 1
					batches[last] = append(batches[last], start.name)
				}
				// Goroutine order within a simultaneous batch is unspecified.
				for _, batch := range batches {
					sort.Strings(batch)
				}
				left := s.planProxies(md, false, false).pin.Winner
				emit("tcp", n, pinned, batches, left)
			}
		}

		// Inspect both records using the actual group method. A host-only
		// stall does not build a failure count for its whole rule.
		s.hostFailLimit.Store(2)
		for _, udp := range []bool{false, true} {
			for _, seq := range []struct {
				code int64
				gaps []int
			}{
				{blockCodeError, []int{0, 1, 1, 181, 301, 86401, 1, 1}},
				{blockCodeLowWeight, []int{0, 181, 86401}},
				{blockCodeLoss, []int{0, 301, 300, 901, 1, 3601, 1, 14401, 1}},
				{blockCodeStalled, []int{0, 119, 121}},
			} {
				if udp && seq.code == blockCodeStalled {
					continue
				}
				site := fmt.Sprintf("site%d.org", seq.code)
				target := fmt.Sprintf("rule%d", seq.code)
				m := &C.Metadata{Host: site, WildcardTarget: site, SmartTarget: target, NetWork: C.TCP}
				if udp {
					m.NetWork = C.UDP
				}
				ttl := time.Duration(0)
				if seq.code == blockCodeStalled {
					ttl = stalledProbeTTL
				}
				for _, gap := range seq.gaps {
					time.Sleep(time.Duration(gap) * time.Second)
					hit := s.markNodeFailure(m, "node", seq.code != blockCodeError, true, seq.code, ttl)
					hostState, _ := store.GetHostStatus(s.Name(), s.configName, smart.NetScopedTarget(site, udp), 2)
					ruleState, _ := store.GetHostStatus(s.Name(), s.configName, smart.NetScopedTarget(target, udp), 2)
					emit("scope", time.Now().Unix(), udp, seq.code, hit, hostState["node"], ruleState["node"])
				}
			}
		}

		emit("retryStop", tunnel.ParityRetry(true, 0), tunnel.ParityRetry(false, 1), tunnel.ParityRetry(false, 2))
		for n := 0; n < 2048; n++ {
			emit("retry", tunnel.ParityRetry(false, 0))
		}

	})
}
