package recorder

import (
	"testing"
	"time"
)

// TestLineageArchiveKeepsBeyondFinishedCap verifies the archive record appended at archival: usage and the
// lineage parent land in LineageArchive even when FinishedCap immediately trims the row out of Finished, so the
// console's /__lineage endpoint can still sum a long series after its rows leave the kept list.
func TestLineageArchiveKeepsBeyondFinishedCap(t *testing.T) {
	oldFinished, oldArchive, oldCap := Finished, LineageArchive, FinishedCap.Load()
	defer func() {
		Finished = oldFinished
		LineageArchive = oldArchive
		FinishedCap.Store(oldCap)
	}()
	Finished = nil
	LineageArchive = nil
	FinishedCap.Store(1) // keep only one finished row

	for i := uint64(1); i <= 3; i++ {
		f := &Flight{ID: i, Start: time.Now(), OrigModel: "client-model", TargetModel: "up-model", LastFlight: i - 1}
		f.InTokens = 10 + int64(i)
		f.CacheRead = 20 + int64(i)
		f.CacheCreation = 3
		f.OutTokens = 4
		AddFinished(f)
	}
	if len(Finished) != 1 {
		t.Fatalf("Finished 应只保留 1 行，实际 %d", len(Finished))
	}
	if len(LineageArchive) != 3 {
		t.Fatalf("LineageArchive 应保留全部 3 条归档记录，实际 %d", len(LineageArchive))
	}
	a := LineageArchive[2]
	if a.ID != 3 || a.LastFlight != 2 || a.RealModel != "up-model" || a.CacheRead != 23 || a.CacheCreation != 3 || a.InTokens != 13 || a.OutTokens != 4 {
		t.Errorf("归档记录字段不对: %+v", a)
	}
}

// TestAppendLineageArchiveLockedCaps pins the bounded ring: past LineageArchiveCap the oldest entries are dropped
// (newest kept), regardless of how many streams a long series has produced.
func TestAppendLineageArchiveLockedCaps(t *testing.T) {
	oldArchive := LineageArchive
	defer func() { LineageArchive = oldArchive }()

	LineageArchive = make([]ArchivedLineage, LineageArchiveCap)
	for i := range LineageArchive {
		LineageArchive[i].ID = uint64(i + 1)
	}
	appendLineageArchiveLocked(ArchivedLineage{ID: uint64(LineageArchiveCap + 1)})
	if len(LineageArchive) != LineageArchiveCap {
		t.Fatalf("归档条数应封顶在 %d，实际 %d", LineageArchiveCap, len(LineageArchive))
	}
	if LineageArchive[0].ID != 2 {
		t.Errorf("最旧一条应被挤掉（首条应为 #2），实际 #%d", LineageArchive[0].ID)
	}
	if LineageArchive[len(LineageArchive)-1].ID != uint64(LineageArchiveCap+1) {
		t.Errorf("最新一条应为 #%d，实际 #%d", LineageArchiveCap+1, LineageArchive[len(LineageArchive)-1].ID)
	}
}
