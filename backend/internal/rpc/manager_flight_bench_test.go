package rpc

import (
	"context"
	"fmt"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)
func BenchmarkAggregateRefresh(b *testing.B) {
	for _,n:=range []int{1000,10000} {
		b.Run(fmt.Sprintf("torrents-%d",n),func(b *testing.B){
			list:=make([]*models.Torrent,n)
			for i:=range list { list[i]=&models.Torrent{ID:int64(i+1),Name:"benchmark"} }
			manager:=&Manager{targetVersion:1}
			fetch:=func(context.Context)([]*models.Torrent,uint64,error){ return list,1,nil }
			ctx:=context.Background(); b.ReportAllocs(); b.ResetTimer()
			for i:=0;i<b.N;i++ { if _,_,err:=manager.aggregateTorrentsWithFetch(ctx,1,fetch); err!=nil { b.Fatal(err) } }
		})
	}
}
