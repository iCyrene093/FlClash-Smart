package smart

func ParityScene(i *ModelInput) int {
	return int(identifyConnectionScene(i.IsUDP, i.Latency, i.UploadTotal, i.DownloadTotal, i.MaxuploadRate, i.MaxdownloadRate, i.ConnectionDuration))
}
func (s *Store) ParityRank(target string, stats map[string][]byte, udp bool) ([]string, []float64, error) {
	return s.bestProxyForTargetFrom(map[string]map[string][]byte{target: stats}, "g", "config", target, udp)
}

func (s *Store) ParityRestore(target, node string) *StatsRecord {
	key := FormatDBKey(KeyTypeStats, "config", "g", target, node)
	return s.loadAtomicRecord("g", "config", target, node).CreateStatsSnapshot(key)
}
