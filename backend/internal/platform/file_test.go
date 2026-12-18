package platform

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
)

type swappingFileAccess struct {
	path      string
	calls     int
	onSecond  func() error
}

func (f *swappingFileAccess) Enabled() bool { return true }

func (f *swappingFileAccess) AllowRead(string) (string, error) {
	f.calls++
	if f.calls == 2 && f.onSecond != nil {
		if err := f.onSecond(); err != nil {
			return "", err
		}
	}
	return f.path, nil
}

func (f *swappingFileAccess) AllowReadDir(string) (string, error) {
	return "", errors.New("not a directory")
}

func TestReadFileCappedReadsValidatedFile(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "sample.torrent")
	want := []byte("valid torrent")
	if err := os.WriteFile(path, want, 0o600); err != nil {
		t.Fatal(err)
	}

	got, err := ReadFileCapped(NewFileAccess(true, []string{root}), path, int64(len(want)))
	if err != nil {
		t.Fatalf("ReadFileCapped() error = %v", err)
	}
	if string(got) != string(want) {
		t.Fatalf("ReadFileCapped() = %q, want %q", got, want)
	}
}

func TestReadFileCappedEnforcesLimit(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "large.torrent")
	if err := os.WriteFile(path, []byte("larger than limit"), 0o600); err != nil {
		t.Fatal(err)
	}

	_, err := ReadFileCapped(NewFileAccess(true, []string{root}), path, 4)
	if !errors.Is(err, ErrFileTooLarge) {
		t.Fatalf("ReadFileCapped() error = %v, want ErrFileTooLarge", err)
	}
}

func TestReadFileCappedRejectsPathReplacement(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "selected.torrent")
	replacement := filepath.Join(root, "replacement.torrent")
	if err := os.WriteFile(path, []byte("validated file"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(replacement, []byte("replacement"), 0o600); err != nil {
		t.Fatal(err)
	}

	fa := &swappingFileAccess{
		path: path,
		onSecond: func() error {
			return os.Rename(replacement, path)
		},
	}
	_, err := ReadFileCapped(fa, path, 1024)
	if err == nil {
		t.Fatal("ReadFileCapped() succeeded after the selected path was replaced")
	}
}

func TestAllowReadRejectsSymlinkOutsidePrefix(t *testing.T) {
	root := t.TempDir()
	allowed := filepath.Join(root, "allowed")
	outside := filepath.Join(root, "outside")
	if err := os.Mkdir(allowed, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(outside, 0o700); err != nil {
		t.Fatal(err)
	}
	target := filepath.Join(outside, "secret.torrent")
	if err := os.WriteFile(target, []byte("secret"), 0o600); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(allowed, "escape.torrent")
	if err := os.Symlink(target, link); err != nil {
		t.Skipf("symlinks are unavailable: %v", err)
	}

	if _, err := NewFileAccess(true, []string{allowed}).AllowRead(link); err == nil {
		t.Fatal("AllowRead() accepted a symlink outside the allowed prefix")
	}
}
