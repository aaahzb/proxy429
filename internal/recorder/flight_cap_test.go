package recorder

import (
	"fmt"
	"testing"
	"time"
)

// TestFinishedCapExcludesInFlight pins the retention contract the status page's 「保留完成流 N」 input
// promises: the cap counts finished streams only. In-flight streams live in the separate Flights
// registry and must never consume a slot, otherwise the finished list would shrink every time a new
// request starts (the merged table would then look like "in-flight + finished = N").
func TestFinishedCapExcludesInFlight(t *testing.T) {
	oldFinished, oldCap := Finished, FinishedCap.Load()
	oldM := Flights.M // swap the map only; copying the registry would copy its RWMutex
	defer func() {
		Finished = oldFinished
		FinishedCap.Store(oldCap)
		Flights.M = oldM
	}()

	Finished = nil
	Flights.M = map[uint64]*Flight{}
	FinishedCap.Store(15)

	t.Run("三条在途 + 二十条完成 => 完成仍留 15 行", func(t *testing.T) {
		for i := uint64(1); i <= 3; i++ {
			Flights.Register(&Flight{ID: i, Start: time.Now()})
		}
		// Twenty finished rows, all past the cache-protection window so trimming is plain FIFO.
		stale := time.Now().Add(-time.Hour)
		for i := uint64(10); i < 30; i++ {
			Finished = append(Finished, FinishedFlight{ID: i, Start: stale})
		}
		TrimFinishedLocked()

		if len(Finished) != 15 {
			t.Fatalf("完成列表应保持 15 行（3 条在途不占额度），实际 %d", len(Finished))
		}
		if got := len(Flights.Snapshot()); got != 3 {
			t.Fatalf("在途列表应仍为 3 条，实际 %d", got)
		}
		if first := Finished[0].ID; first != 15 {
			t.Errorf("应淘汰最旧的 5 行（id 10..14），首行 id = %d，期望 15", first)
		}
	})

	t.Run("新流开始不裁剪完成列表", func(t *testing.T) {
		before := len(Finished)
		for i := uint64(100); i < 110; i++ {
			Flights.Register(&Flight{ID: i, Start: time.Now()})
		}
		if after := len(Finished); after != before {
			t.Fatalf("仅登记在途流不应改动完成列表：%d -> %d", before, after)
		}
		if got := len(Flights.Snapshot()); got != 13 {
			t.Fatalf("在途列表应为 13 条，实际 %d", got)
		}
	})

	t.Run("在途流归档后才进入完成额度", func(t *testing.T) {
		Flights.Unregister(1)
		Finished = append(Finished, FinishedFlight{ID: 1, Start: time.Now()})
		TrimFinishedLocked()
		if len(Finished) != 15 {
			t.Fatalf("归档一条并把旧的一行挤出，仍应 15 行，实际 %d", len(Finished))
		}
		if last := Finished[len(Finished)-1].ID; last != 1 {
			t.Errorf("最新归档应在末尾，实际末行 id = %d（序列 %s）", last, idsOf(Finished))
		}
		if got := len(Flights.Snapshot()); got != 12 {
			t.Fatalf("在途列表现有 12 条，实际 %d", got)
		}
	})
}

func idsOf(rows []FinishedFlight) string {
	out := ""
	for i, f := range rows {
		if i > 0 {
			out += ","
		}
		out += fmt.Sprint(f.ID)
	}
	return out
}
