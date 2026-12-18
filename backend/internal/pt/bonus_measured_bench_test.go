package pt

import (
	"fmt"
	"reflect"
	"testing"
)

func benchmarkHistory(siteCount, perSite int) ([]SiteSnapshot, map[string]SiteSnapshot) {
	history := make([]SiteSnapshot, 0, siteCount*perSite)
	latest := make(map[string]SiteSnapshot, siteCount)
	const base int64 = 1_800_000_000
	for s := 0; s < siteCount; s++ {
		name := fmt.Sprintf("site-%03d.example", s)
		for i := 0; i < perSite; i++ {
			at := base - int64(perSite-i)*3600
			history = append(history, SiteSnapshot{Site: name, At: at, SourceAt: at, Bonus: float64(1000+i*10)})
		}
		latest[name] = SiteSnapshot{Site: name, Domain: name, At: base}
	}
	return history, latest
}

// measuredBonusBySiteBaseline preserves the pre-optimization algorithm: scan the
// complete history once for every site. It is intentionally test-only.
func measuredBonusBySiteBaseline(history []SiteSnapshot, latest map[string]SiteSnapshot) map[string]measuredBonus {
	out := make(map[string]measuredBonus, len(latest))
	for site := range latest {
		out[site] = measuredBonusOfSite(history, site)
	}
	return out
}

func BenchmarkMeasuredBonusBySite(b *testing.B) {
	for _, size := range []struct {
		name          string
		sites, perSite int
	}{{"10k", 50, 200}, {"50k", 100, 500}} {
		b.Run(size.name, func(b *testing.B) {
			history, latest := benchmarkHistory(size.sites, size.perSite)
			baseline := measuredBonusBySiteBaseline(history, latest)
			optimized := measuredBonusBySiteFromHistory(history, latest, nil)
			if !reflect.DeepEqual(baseline, optimized) {
				b.Fatal("baseline and optimized results differ")
			}
			b.Run("baseline-scan-all-history", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					_ = measuredBonusBySiteBaseline(history, latest)
				}
			})
			b.Run("optimized-group-history-once", func(b *testing.B) {
				b.ReportAllocs()
				b.ResetTimer()
				for i := 0; i < b.N; i++ {
					_ = measuredBonusBySiteFromHistory(history, latest, nil)
				}
			})
		})
	}
}
