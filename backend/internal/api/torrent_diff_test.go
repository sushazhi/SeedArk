package api

import (
	"reflect"
	"testing"

	"github.com/sushazhi/seedark/backend/internal/models"
)

// models.Torrent 的每个导出字段都必须参与 sameTorrent 比较：
// 漏掉任何一个字段都会让该字段的变化不再推送给前端（增量 diff 误判为「未变化」）。
// 这里用反射逐个字段构造差异，模型新增字段而 sameTorrent 未同步时会直接失败。
func TestSameTorrentCoversAllFields(t *testing.T) {
	typ := reflect.TypeOf(models.Torrent{})
	for i := 0; i < typ.NumField(); i++ {
		field := typ.Field(i)
		if field.PkgPath != "" { // 未导出字段不参与 JSON，也不参与比较
			continue
		}
		a := &models.Torrent{}
		b := &models.Torrent{}
		va := reflect.ValueOf(a).Elem().Field(i)
		if !va.CanSet() {
			t.Fatalf("字段 %s 无法设置，测试需要更新", field.Name)
		}
		if !setDistinctValue(va) {
			t.Fatalf("字段 %s(%s) 无法构造差异值，测试需要更新", field.Name, field.Type)
		}
		if sameTorrent(a, b) {
			t.Errorf("字段 %s 未参与 sameTorrent 比较（修改该字段会被误判为未变化）", field.Name)
		}
	}
}

// setDistinctValue 给字段填入与零值不同的值；碰到未覆盖的类型返回 false。
func setDistinctValue(v reflect.Value) bool {
	switch v.Kind() {
	case reflect.String:
		v.SetString("x")
		return true
	case reflect.Bool:
		v.SetBool(true)
		return true
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		v.SetInt(1)
		return true
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		v.SetUint(1)
		return true
	case reflect.Float32, reflect.Float64:
		v.SetFloat(1)
		return true
	case reflect.Pointer:
		v.Set(reflect.New(v.Type().Elem()))
		return true
	case reflect.Slice:
		slice := reflect.MakeSlice(v.Type(), 1, 1)
		v.Set(slice)
		return true
	case reflect.Map:
		mp := reflect.MakeMapWithSize(v.Type(), 1)
		v.Set(mp)
		return true
	default:
		return false
	}
}

func TestSameTorrentHandlesPointersAndNils(t *testing.T) {
	var nilTorrent *models.Torrent
	if !sameTorrent(nilTorrent, nilTorrent) {
		t.Fatal("两个 nil 应视为相同")
	}
	if sameTorrent(nilTorrent, &models.Torrent{}) || sameTorrent(&models.Torrent{}, nilTorrent) {
		t.Fatal("nil 与非 nil 应视为不同")
	}

	idx1, idx2 := 1, 2
	a := &models.Torrent{ID: 1, ServerIndex: &idx1, Labels: []string{"a"}}
	b := &models.Torrent{ID: 1, ServerIndex: &idx1, Labels: []string{"a"}}
	if !sameTorrent(a, b) {
		t.Fatal("内容相同的种子应判定一致")
	}
	c := &models.Torrent{ID: 1, ServerIndex: &idx2, Labels: []string{"a"}}
	if sameTorrent(a, c) {
		t.Fatal("ServerIndex 指向的值不同应判定不一致")
	}
	d := &models.Torrent{ID: 1, Labels: []string{"a"}}
	if sameTorrent(a, d) {
		t.Fatal("ServerIndex 一侧为 nil 应判定不一致")
	}
	e := &models.Torrent{ID: 1, ServerIndex: &idx1, Labels: []string{"a", "b"}}
	if sameTorrent(a, e) {
		t.Fatal("标签列表不同应判定不一致")
	}
	// Labels 为 nil 与空切片在 JSON 里是 null 与 []，不能当作相同
	nilLabels := &models.Torrent{ID: 1}
	emptyLabels := &models.Torrent{ID: 1, Labels: []string{}}
	if sameTorrent(nilLabels, emptyLabels) {
		t.Fatal("Labels 为 nil 与空切片应判定不一致")
	}
}
