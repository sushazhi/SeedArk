package qbittorrent

import (
	"context"
	"fmt"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)
func BenchmarkTorrentListRefresh(b *testing.B) {
	for _,n:=range []int{1000,10000} {
		b.Run(fmt.Sprintf("torrents-%d",n),func(b *testing.B){
			client:=&Client{}
			list:=make([]*models.Torrent,n)
			for i:=range list { list[i]=&models.Torrent{ID:int64(i+1),Name:"benchmark"} }
			fetch:=func(context.Context)([]*models.Torrent,error){ return list,nil }
			ctx:=context.Background(); b.ReportAllocs(); b.ResetTimer()
			for i:=0;i<b.N;i++ { if _,err:=client.getTorrentsWithFetch(ctx,true,fetch); err!=nil { b.Fatal(err) } }
		})
	}
}
