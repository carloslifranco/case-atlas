"""Análise das execuções de carga: junta o CSV do loadgen com os traces do Tempo.

Uso:
    python analysis/analyze.py results/base-c1.csv [results/base-c5.csv ...]

Para cada tarefa do CSV, busca o trace no Tempo pelo trace_id, soma a duração dos spans
por etapa e gera tabelas em Markdown (na tela e em results/analysis.md).

Os traces baixados ficam salvos em results/traces/<trace_id>.json. Assim a análise pode ser
refeita, e cada número conferido, mesmo depois que o Tempo apagar os dados.

Usa só a biblioteca padrão do Python.
"""

import argparse
import csv
import json
import os
import statistics
import sys
import urllib.request

# Etapas da tarefa. Cada uma é a soma da duração de certos spans do trace.
STAGES = [
    ("llm_ms", "Modelo (chamadas ao LLM)"),
    ("wait_ms", "Espera por limite de uso (429)"),
    ("authz_ms", "Autorização (checagens no OpenFGA)"),
    ("db_ms", "Banco (consulta no Postgres)"),
    ("search_other_ms", "Resto da busca (rede, JSON)"),
    ("agent_other_ms", "Resto do agente"),
]


def main():
    # O console do Windows usa cp1252 por padrão e não imprime caracteres como "−".
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser()
    parser.add_argument("csvs", nargs="+", help="arquivos results/<run>.csv do loadgen")
    parser.add_argument("--tempo", default="http://localhost:3200", help="endereço da API do Tempo")
    parser.add_argument("--out", default="results/analysis.md")
    args = parser.parse_args()

    cache_dir = os.path.join(os.path.dirname(args.out) or ".", "traces")
    os.makedirs(cache_dir, exist_ok=True)

    runs = {}  # nome da execução -> lista de tarefas (dicionários)
    for path in args.csvs:
        with open(path, encoding="utf-8") as f:
            for row in csv.DictReader(f):
                task = dict(row)
                if row["trace_id"]:
                    spans = list(spans_of(load_trace(row["trace_id"], args.tempo, cache_dir)))
                    task.update(breakdown(spans))
                runs.setdefault(row["run"], []).append(task)

    lines = report(runs)
    text = "\n".join(lines) + "\n"
    print(text)
    with open(args.out, "w", encoding="utf-8") as f:
        f.write(text)
    print(f"(salvo em {args.out}; traces em {cache_dir}/)")


def load_trace(trace_id, tempo, cache_dir):
    """O trace salvo em disco, se existir; senão, busca no Tempo e salva."""
    path = os.path.join(cache_dir, f"{trace_id}.json")
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    data = fetch_trace(trace_id, tempo)
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f)
    return data


def fetch_trace(trace_id, tempo):
    """O trace inteiro, como o Tempo devolve (JSON do OTLP)."""
    req = urllib.request.Request(f"{tempo}/api/traces/{trace_id}", headers={"Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.load(resp)


def spans_of(trace):
    """Achata o JSON do Tempo (OTLP) numa lista de spans: nome, serviço, duração e atributos."""
    for batch in trace.get("batches", []):
        service = attributes(batch.get("resource", {}).get("attributes", [])).get("service.name")
        for scope in batch.get("scopeSpans", []):
            for s in scope.get("spans", []):
                attrs = attributes(s.get("attributes", []))
                wall_ms = (int(s["endTimeUnixNano"]) - int(s["startTimeUnixNano"])) / 1e6
                yield {
                    "name": s["name"],
                    "service": service,
                    # Duração pelo relógio monotônico (atributo elapsed_ms) quando existe; o início e
                    # o fim do span vêm do relógio do sistema, que pode pular.
                    "ms": attrs.get("elapsed_ms", wall_ms),
                    "wall_ms": wall_ms,
                    "mono": "elapsed_ms" in attrs,
                    "attrs": attrs,
                }


def attributes(attrs):
    out = {}
    for a in attrs:
        value = a.get("value", {})
        if "intValue" in value:  # no JSON do OTLP, inteiros vêm como texto
            out[a["key"]] = int(value["intValue"])
        elif "stringValue" in value:
            # Traces das primeiras execuções gravaram contadores como texto ("22").
            text = value["stringValue"]
            out[a["key"]] = int(text) if text.isdigit() else text
        else:
            for kind in ("doubleValue", "boolValue"):
                if kind in value:
                    out[a["key"]] = value[kind]
                    break
    return out


def breakdown(spans):
    """Quanto tempo a tarefa passou em cada etapa, e os contadores que explicam esse tempo."""
    def named(name):
        return [s for s in spans if s["name"] == name or s["name"].startswith(name + " ")]

    def total(name):
        return sum(s["ms"] for s in named(name))

    def attr_sum(name, key):
        return sum(s["attrs"].get(key, 0) or 0 for s in named(name))

    root = named("agent.task")
    if not root:
        return {"incomplete": True}
    chats = named("chat")
    t = {
        "total_ms": root[0]["ms"],
        "mono": root[0]["mono"],
        # Spans em que o relógio do sistema divergiu do monotônico em mais de 100 ms.
        "clock_jumps": [s for s in spans if s["mono"] and abs(s["wall_ms"] - s["ms"]) > 100],
        "wait_ms": total("llm.retry_wait"),
        "tool_ms": total("execute_tool"),
        "authz_ms": total("authz.filter"),
        "db_ms": total("SELECT records"),
        "llm_calls_t": len(chats),
        "tool_calls_t": len(named("execute_tool")),
        # authz.checks existe nos dois modos; spans authz.check, só no sequential.
        "checks": attr_sum("authz.filter", "authz.checks"),
        # Traces de antes da chave AUTHZ_MODE não têm o atributo: eram todos sequenciais.
        "mode": next((s["attrs"].get("authz.mode", "sequential") for s in named("authz.filter")), "-"),
        "denied": attr_sum("authz.filter", "authz.denied"),
        "input_tokens_t": attr_sum("chat", "gen_ai.usage.input_tokens"),
        "output_tokens_t": attr_sum("chat", "gen_ai.usage.output_tokens"),
        "reasoning_tokens": attr_sum("chat", "gen_ai.usage.reasoning_tokens"),
        "max_input_tokens": max((s["attrs"].get("gen_ai.usage.input_tokens", 0) for s in chats), default=0),
        "cost_t": attr_sum("chat", "llm.cost_usd"),
        "spans": len(spans),
        # Cada pedido ao OpenFGA: uma checagem (sequential) ou um lote de até 50 (batch).
        "fga_ms": [s["ms"] for s in named("authz.check") + named("authz.batch_check")],
        # Por chamada ao modelo: duração e tokens, para ver o que explica o tempo do modelo.
        "calls": [
            {
                "turn": s["attrs"].get("agent.turn", 0),
                "ms": s["ms"],
                "in": s["attrs"].get("gen_ai.usage.input_tokens", 0),
                "out": s["attrs"].get("gen_ai.usage.output_tokens", 0),
                "reasoning": s["attrs"].get("gen_ai.usage.reasoning_tokens", 0),
            }
            for s in chats
            if "gen_ai.usage.input_tokens" in s["attrs"]
        ],
    }
    # O span de cada chamada ao modelo inclui as esperas por 429; o tempo do modelo é o resto.
    t["llm_ms"] = total("chat") - t["wait_ms"]
    t["search_other_ms"] = t["tool_ms"] - t["authz_ms"] - t["db_ms"]
    t["agent_other_ms"] = t["total_ms"] - t["llm_ms"] - t["wait_ms"] - t["tool_ms"]
    return t


def percentile(values, p):
    """Posto mais próximo: o menor valor que cobre a fração p (igual ao loadgen)."""
    if not values:
        return 0
    s = sorted(values)
    rank = min(max(int(-(-p * len(s) // 1)), 1), len(s))
    return s[rank - 1]


def report(runs):
    out = ["# Análise das execuções de carga", ""]
    out += [
        "Fontes: `results/<run>.csv` (gerado pelo loadgen: tempo no cliente, categoria, resultado) e os",
        "spans de cada trace no Tempo, salvos em `results/traces/<trace_id>.json`. Cada etapa é a soma",
        "da duração dos spans dela (ex.: Autorização = soma dos spans `authz.filter` da tarefa).",
        "Duração de cada span: atributo `elapsed_ms` (relógio monotônico) quando existe; senão, fim − início do span.",
        "Percentis pelo posto mais próximo. Com poucas tarefas por execução, p90 é quase o máximo.",
        "",
    ]
    complete = {name: [t for t in tasks if "total_ms" in t] for name, tasks in runs.items()}

    # 1. Resumo por execução
    out += ["## 1. Resumo por execução", ""]
    out += ["| Execução | Concorrência | Autorização | Tarefas | OK | Falhas | Cliente p50 (s) | Cliente p90 (s) | Cliente máx (s) | Chamadas ao modelo | Buscas | Checagens | Tokens entrada | Tokens saída (raciocínio) | Custo estimado (US$) |"]
    out += ["|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for name, tasks in runs.items():
        done = complete[name]
        client = [int(t["client_ms"]) for t in tasks]
        ok = sum(1 for t in tasks if t["outcome"] == "ok")
        modes = ",".join(sorted({t["mode"] for t in done} - {"-"}))
        out.append(
            f"| {name} | {tasks[0]['concurrency']} | {modes} | {len(tasks)} | {ok} | {len(tasks) - ok} "
            f"| {percentile(client, .5) / 1000:.1f} | {percentile(client, .9) / 1000:.1f} | {max(client) / 1000:.1f} "
            f"| {sum(t['llm_calls_t'] for t in done)} | {sum(t['tool_calls_t'] for t in done)} | {sum(t['checks'] for t in done)} "
            f"| {sum(t['input_tokens_t'] for t in done)} | {sum(t['output_tokens_t'] for t in done)} ({sum(t['reasoning_tokens'] for t in done)}) "
            f"| {sum(t['cost_t'] for t in done):.6f} |"
        )
    out.append("")

    # 2. Tempo por etapa
    out += ["## 2. Tempo por etapa e por nível de carga", ""]
    out += ["Média por tarefa, percentis e participação no tempo total (soma da etapa ÷ soma das durações das tarefas).", ""]
    for name, done in complete.items():
        if not done:
            continue
        grand = sum(t["total_ms"] for t in done)
        out += [f"**{name}** (concorrência {done[0]['concurrency']}, {len(done)} tarefas com trace)", ""]
        out += ["| Etapa | Média (s) | p50 (s) | p90 (s) | Máx (s) | % do tempo |", "|---|---|---|---|---|---|"]
        for key, label in STAGES + [("total_ms", "**Tarefa inteira**")]:
            vals = [t[key] for t in done]
            share = 100 * sum(vals) / grand if grand else 0
            out.append(
                f"| {label} | {statistics.mean(vals) / 1000:.2f} | {percentile(vals, .5) / 1000:.2f} "
                f"| {percentile(vals, .9) / 1000:.2f} | {max(vals) / 1000:.2f} | {share:.0f}% |"
            )
        out.append("")

    # 3. Por tarefa, da mais lenta para a mais rápida
    out += ["## 3. Cada tarefa (da mais lenta para a mais rápida)", ""]
    out += ["| Execução | Tarefa | Categoria | Resultado | Total (s) | Modelo (s) | Autorização (s) | Banco (s) | Espera 429 (s) | Chamadas | Buscas | Checagens (% negadas) | Tokens entrada (maior chamada) | Tokens saída (raciocínio) | trace_id |"]
    out += ["|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
    every = [t for done in complete.values() for t in done]
    for t in sorted(every, key=lambda t: -t["total_ms"]):
        denied = f"{100 * t['denied'] / t['checks']:.0f}%" if t["checks"] else "-"
        result = t["outcome"] + (f" ({t['error_type']})" if t["error_type"] else "")
        out.append(
            f"| {t['run']} | {t['question_id']} | {t['category']} | {result} | {t['total_ms'] / 1000:.1f} "
            f"| {t['llm_ms'] / 1000:.1f} | {t['authz_ms'] / 1000:.1f} | {t['db_ms'] / 1000:.2f} | {t['wait_ms'] / 1000:.1f} "
            f"| {t['llm_calls_t']} | {t['tool_calls_t']} | {t['checks']} ({denied}) "
            f"| {t['input_tokens_t']} ({t['max_input_tokens']}) | {t['output_tokens_t']} ({t['reasoning_tokens']}) | `{t['trace_id']}` |"
        )
    out.append("")

    # 4. O que explica cada etapa
    out += ["## 4. O que explica o tempo de cada etapa", ""]
    out += ["| Execução | Chamadas ao modelo | Duração p50 (s) | p90 (s) | Correlação duração × tokens de saída | × tokens de entrada | Checagens | Autorização ÷ checagens (ms) | Pedidos ao OpenFGA | Pedido p50 (ms) | p95 (ms) | máx (ms) | Correlação autorização × nº de checagens |"]
    out += ["|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for name, done in complete.items():
        calls = [c for t in done for c in t["calls"]]
        call_ms = [c["ms"] for c in calls]
        requests = [ms for t in done for ms in t["fga_ms"]]
        searches = [t for t in done if t["checks"]]
        n_checks = sum(t["checks"] for t in searches)
        per_check = sum(t["authz_ms"] for t in searches) / n_checks if n_checks else 0
        out.append(
            f"| {name} | {len(calls)} | {percentile(call_ms, .5) / 1000:.2f} | {percentile(call_ms, .9) / 1000:.2f} "
            f"| {corr(call_ms, [c['out'] for c in calls])} | {corr(call_ms, [c['in'] for c in calls])} "
            f"| {n_checks} | {per_check:.2f} | {len(requests)} | {percentile(requests, .5):.2f} "
            f"| {percentile(requests, .95):.2f} | {max(requests, default=0):.1f} "
            f"| {corr([t['authz_ms'] for t in searches], [t['checks'] for t in searches])} |"
        )
    out.append("")
    out += [
        "Autorização ÷ checagens: tempo total da etapa dividido pelo número de registros checados; vale para",
        "os dois modos. Um pedido ao OpenFGA é uma checagem (sequential) ou um lote de até 50 (batch).",
        "",
    ]

    # 4b. As chamadas ao modelo mais lentas. Tokens por segundo separa "demorou porque gerou
    # muito" (velocidade normal, muitos tokens) de "demorou porque o provedor estava lento".
    out += ["### Chamadas ao modelo mais lentas", ""]
    out += ["| Execução | Tarefa | Chamada | Duração (s) | Tokens entrada | Tokens saída (raciocínio) | Tokens de saída por segundo |", "|---|---|---|---|---|---|---|"]
    calls = [(t, c) for t in every for c in t["calls"]]
    for t, c in sorted(calls, key=lambda x: -x[1]["ms"])[:8]:
        out.append(
            f"| {t['run']} | {t['question_id']} | {c['turn']}ª | {c['ms'] / 1000:.1f} | {c['in']} | {c['out']} ({c['reasoning']}) "
            f"| {c['out'] / (c['ms'] / 1000):.0f} |"
        )
    all_rates = [c["out"] / (c["ms"] / 1000) for _, c in calls if c["ms"] > 0]
    out += ["", f"Velocidade mediana de todas as chamadas: {percentile(all_rates, .5):.0f} tokens de saída por segundo.", ""]

    # 5. Qualidade da medição: o span raiz (relógio do sistema) bate com o tempo do agente (relógio monotônico)?
    out += ["## 5. Conferência da medição", ""]
    out += [
        "O início e o fim de cada span vêm do relógio do sistema, que pode pular. Desde que os spans passaram",
        "a gravar `elapsed_ms` (duração pelo relógio monotônico), a análise usa esse valor. Execuções",
        "anteriores usam a duração do span e são conferidas pelo tempo monotônico do agente (`server_ms` no CSV).",
        "",
    ]
    mono = [t for t in every if t["mono"]]
    wall = [t for t in every if not t["mono"]]
    if mono:
        jumps = [s for t in mono for s in t["clock_jumps"]]
        worst = max((abs(s["wall_ms"] - s["ms"]) for s in jumps), default=0)
        out.append(
            f"- Com `elapsed_ms` ({len(mono)} tarefas): {len(jumps)} spans em que o relógio do sistema divergiu "
            f"mais de 100 ms (maior divergência: {worst:.0f} ms). Esses saltos não afetam os números acima."
        )
    if wall:
        suspicious = [t for t in wall if abs(t["total_ms"] - float(t["server_ms"] or 0)) > 100]
        out.append(
            f"- Sem `elapsed_ms` ({len(wall)} tarefas): {len(suspicious)} com diferença acima de 100 ms entre o span "
            "raiz e o tempo monotônico. Nelas, alguma etapa está inflada por um salto do relógio:"
        )
        for t in suspicious:
            out.append(
                f"  - {t['run']}/{t['question_id']}: span {t['total_ms']:.0f} ms × monotônico {t['server_ms']} ms "
                f"(+{t['total_ms'] - float(t['server_ms']):.0f} ms) `{t['trace_id']}`"
            )
    return out


def corr(xs, ys):
    """Correlação de Pearson, formatada; '-' se não der para calcular."""
    if len(xs) < 3 or len(set(xs)) < 2 or len(set(ys)) < 2:
        return "-"
    return f"{statistics.correlation(xs, ys):.2f}"


if __name__ == "__main__":
    main()
