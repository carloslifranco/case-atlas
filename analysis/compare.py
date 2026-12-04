"""Compara execuções do search-load (antes e depois de uma mudança na busca).

Uso:
    python analysis/compare.py results/authz-seq-c1.csv results/authz-batch-c1.csv \
        results/authz-seq-c5.csv results/authz-batch-c5.csv --out results/improvement.md

Para cada busca do CSV, busca o trace no Tempo e tira dele o tempo de cada etapa no servidor,
o modo de autorização e quantos pedidos foram ao OpenFGA. Os traces de busca são grandes
(até 1.000 spans de checagem cada), então só esse resumo fica salvo, em
results/traces/<run>.summary.json, e não o trace inteiro.

Confere também:
- que as respostas são as mesmas em todas as execuções (coluna result_hash do CSV);
- que o modo de cada execução, lido do trace, é o que o nome dela diz;
- que os traces chegaram completos (nenhum span de checagem perdido no caminho).

Usa só a biblioteca padrão do Python.
"""

import argparse
import csv
import json
import math
import os
import sys
import urllib.request

from analyze import fetch_trace, spans_of


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser()
    parser.add_argument("csvs", nargs="+", help="arquivos results/<run>.csv do search-load")
    parser.add_argument("--tempo", default="http://localhost:3200", help="endereço da API do Tempo")
    parser.add_argument("--out", default="results/improvement.md")
    args = parser.parse_args()

    cache_dir = os.path.join(os.path.dirname(args.out) or ".", "traces")
    os.makedirs(cache_dir, exist_ok=True)

    runs = {}  # nome da execução -> lista de buscas
    for path in args.csvs:
        rows = list(csv.DictReader(open(path, encoding="utf-8")))
        run = rows[0]["run"]
        summaries = load_summaries(run, rows, args.tempo, cache_dir)
        for row in rows:
            row["client_ms"] = float(row["client_ms"])
            row["server"] = summaries.get(row["trace_id"])
        runs[run] = rows

    text = "\n".join(report(runs)) + "\n"
    print(text)
    with open(args.out, "w", encoding="utf-8") as f:
        f.write(text)
    print(f"(salvo em {args.out})")


def load_summaries(run, rows, tempo, cache_dir):
    """Resumo do trace de cada busca: salvo em disco; o que faltar, busca no Tempo."""
    path = os.path.join(cache_dir, f"{run}.summary.json")
    cached = {}
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            cached = json.load(f)
    missing = [r["trace_id"] for r in rows if r["trace_id"] and r["trace_id"] not in cached]
    for i, trace_id in enumerate(missing, 1):
        print(f"\r{run}: baixando trace {i}/{len(missing)}", end="", file=sys.stderr)
        try:
            cached[trace_id] = summarize(list(spans_of(fetch_trace(trace_id, tempo))))
        except urllib.error.HTTPError as e:
            cached[trace_id] = {"error": f"HTTP {e.code}"}
    if missing:
        print(file=sys.stderr)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(cached, f)
    return cached


def summarize(spans):
    """O que interessa de um trace de busca."""
    def named(name):
        return [s for s in spans if s["name"] == name]

    server = named("POST /search")
    authz = named("authz.filter")
    if not server or not authz:
        return {"error": "trace incompleto"}
    checks = named("authz.check")
    batches = named("authz.batch_check")
    return {
        "mode": authz[0]["attrs"].get("authz.mode", "?"),
        "server_ms": server[0]["ms"],
        "authz_ms": authz[0]["ms"],
        "db_ms": sum(s["ms"] for s in named("SELECT records")),
        "checks": authz[0]["attrs"].get("authz.checks", 0),
        "check_spans": len(checks),
        "batch_spans": len(batches),
        # Duração de cada pedido ao OpenFGA (uma checagem, ou um lote de até 50).
        "request_ms": [s["ms"] for s in checks + batches],
        "spans": len(spans),
    }


def report(runs):
    out = [
        "# Melhoria medida: checagens de permissão em lote (AUTHZ_MODE)",
        "",
        "Fonte: `results/<run>.csv` (gerado pelo search-load: tempo no cliente e um resumo da resposta) e",
        "o trace de cada busca no Tempo (tempo de cada etapa no servidor, modo, pedidos ao OpenFGA).",
        "Mesmas 14 buscas (`load/searches.json`, as que o modelo pediu no base-c1), na mesma ordem,",
        "10 passadas por execução, depois de 1 passada de aquecimento que não é gravada. Só muda",
        "`AUTHZ_MODE` da search-api. Ordem das execuções: sequential c1, batch c1, batch c5,",
        "sequential c5 (A-B-B-A: uma deriva lenta da máquina afetaria os dois modos por igual).",
        "Percentis pelo posto mais próximo. Durações pelo relógio monotônico (`elapsed_ms`).",
        "",
    ]
    out += summary_table(runs)
    out += before_after(runs)
    out += per_search(runs)
    out += checks_section(runs)
    return out


def summary_table(runs):
    out = [
        "## 1. Resumo por execução",
        "",
        "| Execução | Modo (no trace) | Concorrência | Buscas | Erros | Cliente p50 (ms) | p90 | p99 | máx | Vazão (buscas/s) "
        "| Autorização no servidor p50 (ms) | p90 | Pedidos ao OpenFGA por busca | Pedido ao OpenFGA p50 (ms) | p95 | Spans por busca |",
        "|" + "---|" * 16,
    ]
    for run, rows in runs.items():
        client = sorted(r["client_ms"] for r in rows)
        servers = [r["server"] for r in rows if r["server"] and "error" not in r["server"]]
        authz = sorted(s["authz_ms"] for s in servers)
        requests = sorted(ms for s in servers for ms in s["request_ms"])
        modes = ",".join(sorted({s["mode"] for s in servers}))
        n_requests = sum(s["check_spans"] + s["batch_spans"] for s in servers)
        out.append(
            f"| {run} | {modes} | {rows[0]['concurrency']} | {len(rows)} | {sum(r['outcome'] != 'ok' for r in rows)} "
            f"| {pct(client, .5):.0f} | {pct(client, .9):.0f} | {pct(client, .99):.0f} | {client[-1]:.0f} "
            f"| {throughput(rows):.1f} | {pct(authz, .5):.0f} | {pct(authz, .9):.0f} "
            f"| {n_requests / len(servers):.1f} | {pct(requests, .5):.2f} | {pct(requests, .95):.2f} "
            f"| {sum(s['spans'] for s in servers) / len(servers):.0f} |"
        )
    out += [
        "",
        "Vazão: buscas ÷ (fim da última − início da primeira), pelo relógio do sistema, que na VM do",
        "Docker anda cerca de 2% devagar; a comparação entre execuções não é afetada.",
        "",
    ]
    return out


def before_after(runs):
    """Para cada concorrência, sequential × batch."""
    by_conc = {}
    for run, rows in runs.items():
        mode = "batch" if "batch" in run else "sequential"
        by_conc.setdefault(rows[0]["concurrency"], {})[mode] = rows
    out = [
        "## 2. Antes × depois, por nível de carga",
        "",
        "| Concorrência | Medida | Antes (sequential) | Depois (batch) | Mudança |",
        "|---|---|---|---|---|",
    ]
    for conc, modes in sorted(by_conc.items(), key=lambda kv: int(kv[0])):
        if set(modes) != {"sequential", "batch"}:
            continue
        seq = sorted(r["client_ms"] for r in modes["sequential"])
        bat = sorted(r["client_ms"] for r in modes["batch"])
        for label, p in (("Cliente p50 (ms)", .5), ("Cliente p90 (ms)", .9), ("Cliente p99 (ms)", .99)):
            a, b = pct(seq, p), pct(bat, p)
            out.append(f"| {conc} | {label} | {a:.0f} | {b:.0f} | {a / b:.1f}× mais rápido |")
        ta, tb = throughput(modes["sequential"]), throughput(modes["batch"])
        out.append(f"| {conc} | Vazão (buscas/s) | {ta:.1f} | {tb:.1f} | {tb / ta:.1f}× |")
    out.append("")
    return out


def per_search(runs):
    """p50 de cada busca em cada execução: o ganho cresce com o número de checagens?"""
    names = list(runs)
    ids = list(dict.fromkeys(r["search_id"] for rows in runs.values() for r in rows))
    checks = {}
    for rows in runs.values():
        for r in rows:
            if r["server"] and "error" not in r["server"]:
                checks[r["search_id"]] = r["server"]["checks"]
    out = [
        "## 3. Cada busca (p50 do tempo no cliente, ms)",
        "",
        "| Busca | Checagens | " + " | ".join(names) + " |",
        "|---|---|" + "---|" * len(names),
    ]
    for sid in sorted(ids, key=lambda s: checks.get(s, 0)):
        cells = []
        for name in names:
            times = sorted(r["client_ms"] for r in runs[name] if r["search_id"] == sid)
            cells.append(f"{pct(times, .5):.0f}")
        out.append(f"| {sid} | {checks.get(sid, '?')} | " + " | ".join(cells) + " |")
    out.append("")
    return out


def checks_section(runs):
    out = ["## 4. Conferências", ""]

    # Mesmas respostas: para cada busca, todos os result_hash de todas as execuções.
    hashes = {}
    for rows in runs.values():
        for r in rows:
            hashes.setdefault(r["search_id"], set()).add(r["result_hash"])
    differ = sorted(sid for sid, hs in hashes.items() if len(hs) > 1)
    total = sum(len(rows) for rows in runs.values())
    if differ:
        out.append(f"- **Respostas diferentes** entre execuções nas buscas: {', '.join(differ)}.")
    else:
        out.append(
            f"- Mesmas respostas: as {len(hashes)} buscas devolveram exatamente o mesmo resultado (total_visible e ids,"
            f" na ordem) nas {total} execuções, nos dois modos. A melhoria mudou o tempo, não a resposta."
        )

    # Modo de cada execução, lido do trace.
    for run, rows in runs.items():
        expected = "batch" if "batch" in run else "sequential"
        modes = {r["server"]["mode"] for r in rows if r["server"] and "error" not in r["server"]}
        if modes != {expected}:
            out.append(f"- **{run}**: o nome diz {expected}, mas os traces mostram {sorted(modes)}.")
    out.append("- Modo de cada execução conferido no trace (atributo `authz.mode` do span `authz.filter`).")

    # Traces completos: um span por checagem (sequential) ou um por lote de 50 (batch).
    incomplete, missing = 0, 0
    for rows in runs.values():
        for r in rows:
            s = r["server"]
            if not s or "error" in s:
                missing += 1
                continue
            expected = s["checks"] if s["mode"] == "sequential" else math.ceil(s["checks"] / 50)
            if s["check_spans"] + s["batch_spans"] != expected:
                incomplete += 1
    out.append(
        f"- Traces: {total - missing} de {total} encontrados no Tempo; {incomplete} com spans de checagem faltando."
    )
    out.append("")
    return out


def throughput(rows):
    start = min(int(r["started_unix_ms"]) for r in rows)
    end = max(int(r["started_unix_ms"]) + r["client_ms"] for r in rows)
    return len(rows) / ((end - start) / 1000)


def pct(sorted_values, p):
    """Percentil pelo posto mais próximo (mesmo método do loadgen e do analyze.py)."""
    if not sorted_values:
        return float("nan")
    rank = min(max(math.ceil(p * len(sorted_values)), 1), len(sorted_values))
    return sorted_values[rank - 1]


if __name__ == "__main__":
    main()
