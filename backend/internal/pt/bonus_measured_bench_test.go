package pt

import (
	"fmt"
	"testing"
)

func benchmarkHistory(siteCount, perSite int) ([]SiteSnapshot,map[string]SiteSnapshot) {
	history:=make([]SiteSnapshot,0,siteCount*perSite)
	latest:=make(map[string]SiteSnapshot,siteCount)
	const base int64=1_800_000_000
	for s:=0;s<siteCount;s++ {
		name:=fmt.Sprintf("site-%03d.example",s)
		for i:=0;i<perSite;i++ {
			at:=base-int64(perSite-i)*3600
			history=append(history,SiteSnapshot{Site:name,At:at,SourceAt:at,Bonus:float64(1000+i*10)})
		}
		latest[name]=SiteSnapshot{Site:name,Domain:name,At:base}
	}
	return history,latest
}
func BenchmarkMeasuredBonusBySite(b *testing.B) {
	for _,size:=range []struct{name string;sites,perSite int}{{"10k",50,200},{"50k",100,500}} {
		b.Run(size.name,func(b *testing.B){
			history,latest:=benchmarkHistory(size.sites,size.perSite)
			b.ReportAllocs(); b.ResetTimer()
			for i:=0;i<b.N;i++ { _=measuredBonusBySiteFromHistory(history,latest,nil) }
		})
	}
}
