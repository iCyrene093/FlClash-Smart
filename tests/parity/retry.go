// Test-only access to the real outer retry wrapper, run in testing/synctest.
package tunnel

import (
	"context"
	"errors"
	"time"

	"github.com/metacubex/mihomo/component/resolver"
)

func ParityRetry(stop bool, succeedAt int) []int64 {
	var waits []int64
	var start time.Time
	refused := errors.New("connection refused")
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	calls := 0
	_, _ = retry(ctx, func(ctx context.Context) (int, error) {
		if calls > 0 {
			waits = append(waits, time.Since(start).Nanoseconds())
		}
		start = time.Now()
		calls++
		if calls == succeedAt {
			return calls, nil
		}
		if stop {
			return 0, resolver.ErrIPNotFound
		}
		return 0, refused
	}, nil)
	return append(waits, time.Since(start).Nanoseconds())
}
