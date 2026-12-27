package fnos

import (
	"os"
	"path/filepath"
	"testing"
)

func TestProbeDirWritable(t *testing.T) {
	dir := t.TempDir()
	got := probeDirWritable(dir)
	if !got.Exists || !got.Writable || got.Reason != "" {
		t.Fatalf("expected writable dir, got %+v", got)
	}

	missing := filepath.Join(dir, "missing")
	got = probeDirWritable(missing)
	if got.Exists || got.Writable || got.Reason != "enoent" {
		t.Fatalf("expected missing dir, got %+v", got)
	}

	file := filepath.Join(dir, "file")
	if err := os.WriteFile(file, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	got = probeDirWritable(file)
	if !got.Exists || got.Writable || got.Reason != "notdir" {
		t.Fatalf("expected notdir, got %+v", got)
	}
}