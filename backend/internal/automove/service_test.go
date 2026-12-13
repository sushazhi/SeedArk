package automove

import (
	"context"
	"errors"
	"testing"
	"time"
)

func TestAcquireTickReturnsWhenContextCancelledWhileWaiting(t *testing.T) {
	service := &Service{tickSem: make(chan struct{}, 1)}
	// Simulate another Tick holding the slot.
	service.tickSem <- struct{}{}

	ctx, cancel := context.WithCancel(context.Background())
	result := make(chan error, 1)
	go func() {
		result <- service.acquireTick(ctx)
	}()

	cancel()
	select {
	case err := <-result:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("acquireTick() error = %v, want context.Canceled", err)
		}
	case <-time.After(time.Second):
		t.Fatal("acquireTick() did not return after context cancellation")
	}

	// The cancelled waiter must not consume or release the holder's slot.
	if got := len(service.tickSem); got != 1 {
		t.Fatalf("semaphore occupancy = %d, want 1", got)
	}
}

func TestAcquireTickReleasesSlot(t *testing.T) {
	service := &Service{tickSem: make(chan struct{}, 1)}
	if err := service.acquireTick(context.Background()); err != nil {
		t.Fatalf("acquireTick() error = %v", err)
	}
	service.releaseTick()
	if got := len(service.tickSem); got != 0 {
		t.Fatalf("semaphore occupancy after release = %d, want 0", got)
	}
}
