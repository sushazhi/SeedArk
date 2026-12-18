package api

import (
	"testing"
	"time"
)

func TestCreateJobExpiryDoesNotRemoveRunningJob(t *testing.T) {
	now := time.Now()
	job := &createJob{status: "running", CreatedAt: now.Add(-2 * time.Hour)}
	if job.expired(now) {
		t.Fatal("expired() removed a still-running job")
	}

	job.finish("result", []byte("torrent"), "")
	if !job.expired(now) {
		t.Fatal("expired() did not expire a completed job past the TTL")
	}
}
