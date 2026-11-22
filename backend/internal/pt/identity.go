package pt

import (
	"strconv"
	"strings"

	"github.com/sushazhi/seedark/backend/internal/models"
)

// torrentSampleKey 采样使用的实例身份。
//
// 同一 infohash 可能同时存在于多台下载器中；只用 hash 当 key 会让后来采集到的
// 实例覆盖前一个，上传/下载计数和站点归属都会串账。ServerIndex 是聚合层为每个
// 下载器分配的稳定序号，因此用 "s<idx>:<hash>" 区分实例。单下载器（ServerIndex
// 为 nil）仍沿用裸 hash，兼容已有 samples.json。
func torrentSampleKey(t *models.Torrent) string {
	if t == nil {
		return ""
	}
	h := strings.ToLower(strings.TrimSpace(t.HashString))
	if h == "" {
		return ""
	}
	if t.ServerIndex == nil {
		return h
	}
	return "s" + strconv.Itoa(*t.ServerIndex) + ":" + h
}

// sampleBaseHash 从实例键还原展示/规则使用的 infohash。
func sampleBaseHash(key string) string {
	if strings.HasPrefix(key, "s") {
		if i := strings.IndexByte(key, ':'); i > 1 {
			return key[i+1:]
		}
	}
	return key
}

// keyedHashes 给采样 map 补一份按裸 hash 聚合的视图，供仍以 hash 为参数的
// 规则与接口使用。多实例同 hash 时数值相加、可信度取“任一实例可信”。
func mergeTodayByHash(in map[string]int64) map[string]int64 {
	if len(in) == 0 {
		return map[string]int64{}
	}
	out := make(map[string]int64, len(in))
	for key, v := range in {
		out[sampleBaseHash(key)] += v
	}
	return out
}

func mergeBoolByHash(in map[string]bool) map[string]bool {
	if len(in) == 0 {
		return map[string]bool{}
	}
	out := make(map[string]bool, len(in))
	for key, v := range in {
		if !v {
			continue
		}
		out[sampleBaseHash(key)] = true
	}
	return out
}
