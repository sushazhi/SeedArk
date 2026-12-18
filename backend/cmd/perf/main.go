package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/gorilla/websocket"
)

type headerFlags []string
func (h *headerFlags) String() string { return strings.Join(*h, ",") }
func (h *headerFlags) Set(v string) error { *h = append(*h, v); return nil }

type result struct {
	latencies []time.Duration
	connectLatencies []time.Duration
	requests uint64
	errors uint64
	messages uint64
	statusCodes map[int]uint64
	errorReasons map[string]uint64
	connections uint64
	mu sync.Mutex
}
func (r *result) addLatency(d time.Duration) { r.mu.Lock(); r.latencies=append(r.latencies,d); r.mu.Unlock() }
func (r *result) addConnectLatency(d time.Duration) { r.mu.Lock(); r.connectLatencies=append(r.connectLatencies,d); r.mu.Unlock() }
func (r *result) addStatus(code int) {
	r.mu.Lock()
	if r.statusCodes == nil { r.statusCodes = make(map[int]uint64) }
	r.statusCodes[code]++
	r.mu.Unlock()
}
func (r *result) addErrorReason(reason string) {
	r.mu.Lock()
	if r.errorReasons == nil { r.errorReasons = make(map[string]uint64) }
	r.errorReasons[reason]++
	r.mu.Unlock()
}
func percentile(values []time.Duration, p float64) time.Duration {
	if len(values)==0 { return 0 }
	i:=int(float64(len(values)-1)*p+0.5)
	if i<0 { i=0 }; if i>=len(values) { i=len(values)-1 }
	return values[i]
}
func main() {
	mode:=flag.String("mode","http","压测模式：http 或 ws")
	target:=flag.String("url","","目标 URL（必填）")
	concurrency:=flag.Int("concurrency",50,"并发 worker 数")
	duration:=flag.Duration("duration",30*time.Second,"压测持续时间")
	timeout:=flag.Duration("timeout",10*time.Second,"单次请求超时")
	method:=flag.String("method",http.MethodGet,"HTTP 请求方法")
	body:=flag.String("body","","HTTP 请求体")
	var headers headerFlags
	flag.Var(&headers,"header","请求头，格式 Name: value，可重复")
	flag.Parse()
	if *target=="" || *concurrency<1 || *duration<=0 || *timeout<=0 || (*mode!="http" && *mode!="ws") {
		flag.Usage(); os.Exit(2)
	}
	ctx,cancel:=context.WithTimeout(context.Background(),*duration)
	defer cancel()
	out:=&result{statusCodes: make(map[int]uint64)}
	start:=time.Now()
	var wg sync.WaitGroup
	client:=&http.Client{Timeout:*timeout,Transport:&http.Transport{MaxIdleConns:*concurrency*2,MaxIdleConnsPerHost:*concurrency,IdleConnTimeout:90*time.Second}}
	for i:=0;i<*concurrency;i++ {
		wg.Add(1)
		go func(){
			defer wg.Done()
			if *mode=="http" { runHTTP(ctx,client,*target,*method,*body,headers,out) } else { runWS(ctx,*target,headers,*timeout,out) }
		}()
	}
	wg.Wait()
	elapsed:=time.Since(start)
	out.mu.Lock()
	latencies:=append([]time.Duration(nil),out.latencies...)
	connectLatencies:=append([]time.Duration(nil),out.connectLatencies...)
	codes:=make([]int,0,len(out.statusCodes))
	for code:=range out.statusCodes { codes=append(codes,code) }
	sort.Ints(codes)
	statusCounts:=make(map[int]uint64,len(out.statusCodes))
	for code,count:=range out.statusCodes { statusCounts[code]=count }
	errorReasons:=make(map[string]uint64,len(out.errorReasons))
	for reason,count:=range out.errorReasons { errorReasons[reason]=count }
	connections:=out.connections
	out.mu.Unlock()
	sort.Slice(latencies,func(i,j int)bool{return latencies[i]<latencies[j]})
	sort.Slice(connectLatencies,func(i,j int)bool{return connectLatencies[i]<connectLatencies[j]})
	requests,errors:=atomic.LoadUint64(&out.requests),atomic.LoadUint64(&out.errors)
	fmt.Printf("mode=%s duration=%s concurrency=%d\n",*mode,elapsed.Round(time.Millisecond),*concurrency)
	fmt.Printf("operations=%d errors=%d throughput=%.2f ops/s messages=%d connections=%d\n",requests,errors,float64(requests)/elapsed.Seconds(),atomic.LoadUint64(&out.messages),connections)
	if *mode == "http" {
		fmt.Printf("latency p50=%s p90=%s p95=%s p99=%s max=%s samples=%d\\n",percentile(latencies,.50),percentile(latencies,.90),percentile(latencies,.95),percentile(latencies,.99),percentile(latencies,1),len(latencies))
	} else {
		fmt.Printf("connect_latency p50=%s p90=%s p95=%s p99=%s max=%s samples=%d\\n",percentile(connectLatencies,.50),percentile(connectLatencies,.90),percentile(connectLatencies,.95),percentile(connectLatencies,.99),percentile(connectLatencies,1),len(connectLatencies))
		fmt.Printf("message_interval p50=%s p90=%s p95=%s p99=%s max=%s samples=%d\\n",percentile(latencies,.50),percentile(latencies,.90),percentile(latencies,.95),percentile(latencies,.99),percentile(latencies,1),len(latencies))
	}
	if *mode == "http" {
		parts := make([]string, 0, len(codes))
		for _, code := range codes { parts = append(parts, fmt.Sprintf("%d:%d", code, statusCounts[code])) }
		fmt.Printf("http_statuses=%s\n", strings.Join(parts, ","))
	}
	if len(errorReasons) > 0 {
		keys := make([]string, 0, len(errorReasons))
		for reason := range errorReasons { keys = append(keys, reason) }
		sort.Strings(keys)
		parts := make([]string, 0, len(keys))
		for _, reason := range keys { parts = append(parts, fmt.Sprintf("%q:%d", reason, errorReasons[reason])) }
		fmt.Printf("error_reasons=%s\n", strings.Join(parts, ","))
	}
	if errors>0 { os.Exit(1) }
}
func applyHeaders(req *http.Request, headers []string) {
	for _,h:=range headers { if k,v,ok:=strings.Cut(h,":"); ok { req.Header.Set(strings.TrimSpace(k),strings.TrimSpace(v)) } }
}
func runHTTP(ctx context.Context,client *http.Client,target,method,body string,headers []string,out *result) {
	for ctx.Err()==nil {
		start:=time.Now()
		req,err:=http.NewRequestWithContext(ctx,method,target,strings.NewReader(body))
		if err!=nil { atomic.AddUint64(&out.errors,1); out.addErrorReason("request_build: "+err.Error()); return }
		applyHeaders(req,headers)
		resp,err:=client.Do(req)
		if err!=nil { if ctx.Err()==nil { atomic.AddUint64(&out.errors,1); out.addErrorReason("http_request: "+err.Error()) }; continue }
		out.addStatus(resp.StatusCode)
		_,copyErr:=io.Copy(io.Discard,resp.Body); _=resp.Body.Close()
		out.addLatency(time.Since(start)); atomic.AddUint64(&out.requests,1)
		if copyErr!=nil && ctx.Err()==nil && !errors.Is(copyErr, context.Canceled) && !errors.Is(copyErr, context.DeadlineExceeded) {
			atomic.AddUint64(&out.errors,1)
			out.addErrorReason("http_body: "+copyErr.Error())
		}
		if resp.StatusCode<200 || resp.StatusCode>=400 { atomic.AddUint64(&out.errors,1); out.addErrorReason(fmt.Sprintf("http_status: %d",resp.StatusCode)) }
	}
}
func runWS(ctx context.Context,target string,headers []string,timeout time.Duration,out *result) {
	h:=http.Header{}
	for _,v:=range headers { if k,val,ok:=strings.Cut(v,":"); ok { h.Set(strings.TrimSpace(k),strings.TrimSpace(val)) } }
	d:=websocket.Dialer{HandshakeTimeout:timeout}
	connectStart:=time.Now()
	conn,_,err:=d.DialContext(ctx,target,h)
	if err!=nil { atomic.AddUint64(&out.errors,1); out.addErrorReason("websocket_dial: "+err.Error()); return }
	out.addConnectLatency(time.Since(connectStart))
	out.mu.Lock(); out.connections++; out.mu.Unlock()
	defer conn.Close()
	if deadline,ok:=ctx.Deadline(); ok { _=conn.SetReadDeadline(deadline) }
	for {
		start:=time.Now()
		_,_,err:=conn.ReadMessage()
		if err!=nil {
			if ctx.Err()==nil {
				var netErr net.Error
				if !errors.As(err, &netErr) || !netErr.Timeout() {
					atomic.AddUint64(&out.errors,1)
					out.addErrorReason("websocket_read: "+err.Error())
				}
			}
			return
		}
		out.addLatency(time.Since(start)); atomic.AddUint64(&out.messages,1); atomic.AddUint64(&out.requests,1)
	}
}
