"""Resume os relatórios de test-room.ps1. Uso: python scripts/summarize-room.py NOME [--timeline]"""
import glob, json, os, statistics as st, sys

sys.stdout.reconfigure(encoding="utf8")
folder = os.path.join(os.path.dirname(__file__), "..", "reports", "tmp", sys.argv[1])
rows = lambda path: [json.loads(line) for line in open(path, encoding="utf8")]

for path in sorted(glob.glob(os.path.join(folder, "v*.jsonl"))):
    data = rows(path)
    if "--timeline" in sys.argv:
        print(os.path.basename(path), " ".join(f"{r['presented_fps']:.0f}" for r in data))
    steady = [r for r in data[3:] if r["presented_fps"]]
    if steady:
        print(f"{os.path.basename(path)}: {len(steady)} s | FPS {st.mean(r['presented_fps'] for r in steady):.1f}"
              f" mín {min(r['presented_fps'] for r in steady):.0f}"
              f" | tela a tela p50 {st.median(r['end_to_end_ms']['p50'] for r in steady):.1f}"
              f" pior p95 {max(r['end_to_end_ms']['p95'] for r in steady):.1f} ms"
              f" | {st.mean(r['transport']['received_mbps'] for r in steady):.1f} Mbps"
              f" | erros {sum(r['decode_errors'] for r in data)}")
host = [r["report"] for r in rows(os.path.join(folder, "host.jsonl"))][3:]
if host:
    print(f"host: encode p50 {st.median(r['encode_ms']['p50'] for r in host):.1f} ms"
          f" | CPU {st.mean(r['usage']['cpu_percent'] for r in host):.1f}%"
          f" máx {max(r['usage']['cpu_percent'] for r in host):.1f}%"
          f" | memória {max(r['usage']['working_set_mb'] for r in host):.0f} MB")
