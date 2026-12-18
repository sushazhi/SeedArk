package api

import (
	"encoding/json"
	"fmt"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)

func benchmarkTorrentModels(n int) []*models.Torrent {
	out := make([]*models.Torrent, n)
	for i := range out {
		out[i] = &models.Torrent{ID: int64(i + 1), Name: fmt.Sprintf("benchmark torrent %06d", i), TotalSize: int64(i+1) * 1024 * 1024}
	}
	return out
}

// marshalTorrentBodiesBaseline is the pre-cache behavior: marshal every torrent
// on every broadcast. It is kept in the benchmark only.
func marshalTorrentBodiesBaseline(torrents []*models.Torrent) ([][]byte, map[int64][]byte, error) {
	bodies := make([][]byte, len(torrents))
	byID := make(map[int64][]byte, len(torrents))
	for i, torrent := range torrents {
		body, err := json.Marshal(torrent)
		if err != nil {
			return nil, nil, err
		}
		bodies[i] = body
		byID[torrent.ID] = body
	}
	return bodies, byID, nil
}

func BenchmarkMarshalTorrentBodies(b *testing.B) {
	for _, n := range []int{10000, 50000} {
		b.Run(fmt.Sprintf("unchanged/%d", n), func(b *testing.B) {
			torrents := benchmarkTorrentModels(n)
			_, byID, prev, err := marshalTorrentBodies(torrents, nil, nil)
			if err != nil {
				b.Fatal(err)
			}
			baselineBodies, baselineIDs, err := marshalTorrentBodiesBaseline(torrents)
			if err != nil {
				b.Fatal(err)
			}
			if len(baselineBodies) != len(torrents) || len(baselineIDs) != len(byID) {
				b.Fatal("baseline and optimized result sizes differ")
			}
			b.Run("baseline-marshal-all", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					if _, _, err := marshalTorrentBodiesBaseline(torrents); err != nil {
						b.Fatal(err)
					}
				}
			})
			b.Run("optimized-reuse-unchanged", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					_, byID, prev, err = marshalTorrentBodies(torrents, byID, prev)
					if err != nil {
						b.Fatal(err)
					}
				}
			})
		})
		b.Run(fmt.Sprintf("one-percent-changed/%d", n), func(b *testing.B) {
			torrents := benchmarkTorrentModels(n)
			_, byID, prev, err := marshalTorrentBodies(torrents, nil, nil)
			if err != nil {
				b.Fatal(err)
			}
			b.Run("baseline-marshal-all", func(b *testing.B) {
				current := append([]*models.Torrent(nil), torrents...)
				names := make([][2]string, n/100)
				for j := range names {
					names[j] = [2]string{current[j].Name, current[j].Name + " updated"}
				}
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					for j := 0; j < n/100; j++ {
						old := current[j]
						current[j] = &models.Torrent{ID: old.ID, Name: names[j][i%2], TotalSize: old.TotalSize}
					}
					if _, _, err := marshalTorrentBodiesBaseline(current); err != nil {
						b.Fatal(err)
					}
				}
			})
			b.Run("optimized-reuse-unchanged", func(b *testing.B) {
				current := append([]*models.Torrent(nil), torrents...)
				names := make([][2]string, n/100)
				for j := range names {
					names[j] = [2]string{current[j].Name, current[j].Name + " updated"}
				}
				localByID, localPrev := byID, prev
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					next := append([]*models.Torrent(nil), current...)
					for j := 0; j < n/100; j++ {
						old := next[j]
						next[j] = &models.Torrent{ID: old.ID, Name: names[j][i%2], TotalSize: old.TotalSize}
					}
					_, localByID, localPrev, err = marshalTorrentBodies(next, localByID, localPrev)
					if err != nil {
						b.Fatal(err)
					}
					current = next
				}
			})
		})
	}
}
