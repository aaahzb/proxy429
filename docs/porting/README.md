# Porting notes and historical records

Files in this directory record how Proxy429 was ported from Go (last Go commit `5393383`, tag
`v2026.12.22.1`, also on branch `go-final`) to the Rust workspace now on `main`.

These are historical records, not current user documentation:

- Paths inside them (such as `ARCHITECTURE.md`, `docs/contracts/` (now `docs/porting/contracts/`), `docs/PORTING_GUIDE.md`,
  `decisions.tsv`, or `.baseline/`) are relative to the temporary port repository before merge.
  Paths that no longer exist on `main` (`internal/`, `.baseline/`, Go generator scripts) live in
  git history and on branch `go-final`.
- `decisions.tsv`: append-only decision log of the Rust port run.
- `merge-audit.tsv`: append-only decision log of the merge into `main` (CI, scripts, docs, packaging).
- `ARCHITECTURE.md`: crate dependency DAG and layering rules from the port design.
- `FRAMING.md`, `ARENA_SYNTHESIS.md`, `PORTING_GUIDE.md`, `TEST_PLAN.md`, `TEST_FANOUT_RECIPE.md`:
  framing, design comparison, worker contracts, and test plan used during the port.

Current documentation lives in the repository root `README.md` and in `docs/`
