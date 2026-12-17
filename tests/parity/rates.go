package statistic

func ParityWindow() func(int64) int64 { return newBucketWindow(10, 100).updateMaxRate }
