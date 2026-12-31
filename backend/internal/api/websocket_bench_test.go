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

// marshalTorrentBodiesBaseline is the pre-optimization behavior: marshal every torrent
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

// BenchmarkMarshalTorrentBodies 模拟线上真实路径：每轮 Fresh 拉取得到的都是新对象
// （内容不变时指针也不同）。两组内容相同的对象交替作为「本轮列表」，
// 这样内容比较基线能与上一轮正确匹配，而指针每轮都不同。
func BenchmarkMarshalTorrentBodies(b *testing.B) {
	for _, n := range []int{10000, 50000} {
		b.Run(fmt.Sprintf("unchanged/%d", n), func(b *testing.B) {
			batchA := benchmarkTorrentModels(n)
			batchB := benchmarkTorrentModels(n)
			_, prevModels, err := marshalTorrentBodies(batchA, nil)
			if err != nil {
				b.Fatal(err)
			}
			b.Run("baseline-marshal-all", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					if _, _, err := marshalTorrentBodiesBaseline(batchA); err != nil {
						b.Fatal(err)
					}
				}
			})
			b.Run("optimized-compare-and-skip", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				localPrev := prevModels
				for i := 0; i < b.N; i++ {
					batch := batchA
					if i%2 == 1 {
						batch = batchB
					}
					var err error
					_, localPrev, err = marshalTorrentBodies(batch, localPrev)
					if err != nil {
						b.Fatal(err)
					}
				}
			})
		})
		b.Run(fmt.Sprintf("one-percent-changed/%d", n), func(b *testing.B) {
			base := benchmarkTorrentModels(n)
			batchA := benchmarkTorrentModels(n)
			batchB := benchmarkTorrentModels(n)
			_, prevModels, err := marshalTorrentBodies(base, nil)
			if err != nil {
				b.Fatal(err)
			}
			// 两个批次各自先把 1% 的种子改成不同内容：与上一轮基线交替比较时，
			// 每轮恰好 1% 的种子发生变化（且每轮列表都是新对象）。
			for j := 0; j < n/100; j++ {
				batchA[j].Name = "changed-A"
				batchB[j].Name = "changed-B"
			}
			b.Run("baseline-marshal-all", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					if _, _, err := marshalTorrentBodiesBaseline(batchA); err != nil {
						b.Fatal(err)
					}
				}
			})
			b.Run("optimized-compare-and-skip", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				localPrev := prevModels
				for i := 0; i < b.N; i++ {
					batch := batchA
					if i%2 == 1 {
						batch = batchB
					}
					var err error
					_, localPrev, err = marshalTorrentBodies(batch, localPrev)
					if err != nil {
						b.Fatal(err)
					}
				}
			})
		})
	}
}
