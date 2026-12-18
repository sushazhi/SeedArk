package main

import (
	"testing"
	"time"
)
func TestPercentile(t *testing.T) {
	values:=[]time.Duration{time.Millisecond,2*time.Millisecond,3*time.Millisecond,4*time.Millisecond,5*time.Millisecond}
	if got:=percentile(values,.95); got!=5*time.Millisecond { t.Fatalf("p95=%s",got) }
	if got:=percentile(nil,.5); got!=0 { t.Fatalf("empty percentile=%s",got) }
}
