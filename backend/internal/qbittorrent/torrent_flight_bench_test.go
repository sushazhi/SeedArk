package qbittorrent

import (
	"context"
	"fmt"
	"sync/atomic"
	"testing"
	"time"

	"github.com/sushazhi/seedark/backend/internal/models"
)

func BenchmarkTorrentListRefresh(b *testing.B) {
	for _, n := range []int{1000, 10000} {
		b.Run(fmt.Sprintf("torrents-%d", n), func(b *testing.B) {
			list := make([]*models.Torrent, n)
			for i := range list {
				list[i] = &models.Torrent{ID: int64(i + 1), Name: "benchmark"}
			}
			ctx := context.Background()
			fetchDelay := time.Millisecond

			b.Run("baseline-uncoalesced", func(b *testing.B) {
				var calls, failures uint64
				fetch := func(context.Context) ([]*models.Torrent, error) {
					atomic.AddUint64(&calls, 1)
					time.Sleep(fetchDelay)
					return list, nil
				}
				b.ReportAllocs()
				b.ResetTimer()
				b.RunParallel(func(pb *testing.PB) {
					for pb.Next() {
						if _, err := fetch(ctx); err != nil {
							atomic.AddUint64(&failures, 1)
						}
					}
				})
				b.StopTimer()
				if atomic.LoadUint64(&failures) != 0 {
					b.Fatal("baseline fetch failed")
				}
				b.ReportMetric(float64(atomic.LoadUint64(&calls))/float64(b.N), "rpc/op")
			})

			b.Run("optimized-shared-flight", func(b *testing.B) {
				client := &Client{}
				var calls, failures uint64
				fetch := func(context.Context) ([]*models.Torrent, error) {
					atomic.AddUint64(&calls, 1)
					time.Sleep(fetchDelay)
					return list, nil
				}
				b.ReportAllocs()
				b.ResetTimer()
				b.RunParallel(func(pb *testing.PB) {
					for pb.Next() {
						if _, err := client.getTorrentsWithFetch(ctx, true, fetch); err != nil {
							atomic.AddUint64(&failures, 1)
						}
					}
				})
				b.StopTimer()
				if atomic.LoadUint64(&failures) != 0 {
					b.Fatal("optimized torrent list refresh failed")
				}
				b.ReportMetric(float64(atomic.LoadUint64(&calls))/float64(b.N), "rpc/op")
			})
		})
	}
}
