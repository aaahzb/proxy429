import hashlib, pathlib, subprocess, sys
root = pathlib.Path(r"D:\SVN_Cursor\Proxy429-Rust")
gdir = root / "golden"
def snap():
    return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(gdir.glob("*.jsonl"))}
s1 = snap()
proc = subprocess.run([sys.executable, str(root / "tools" / "golden" / "run_golden.py")], capture_output=True, text=True)
if proc.returncode != 0:
    print(proc.stdout[-3000:], proc.stderr[-3000:])
    sys.exit(1)
s2 = snap()
diff = [k for k in s1 if s1[k] != s2.get(k)]
print("Determinism check: compared", len(s1), "files; mismatched:", diff)
assert not diff, f"Non-deterministic golden files: {diff}"
