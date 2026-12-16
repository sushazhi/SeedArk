package speedpolicy

import (
	"context"
	"errors"
	"testing"
)

func TestAcquireTickHonorsContextCancellation(t *testing.T) {
	s := &Service{tickSem: make(chan struct{}, 1)}
	s.tickSem <- struct{}{}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if err := s.acquireTick(ctx); !errors.Is(err, context.Canceled) {
		t.Fatalf("acquireTick() error = %v, want context.Canceled", err)
	}
}
