# Telemetria de um agente de IA (case Atlas)

> Em construção. Este README é atualizado a cada fase.

## Como rodar

Pré-requisito: Docker (com Docker Compose). Não é preciso ter Rust instalado: tudo compila dentro do Docker.

```bash
docker compose up -d --build
```

O primeiro build leva uns 3 minutos. Depois disso:

| Serviço | O que é | Endereço |
|---|---|---|
| `postgres` | Banco do CRM (`crm`) e do OpenFGA (`openfga`) | `localhost:5432` (usuário/senha `crm`) |
| `openfga` | Serviço de autorização | `http://localhost:8080` |
| `lgtm` | Grafana com Tempo (traces), Prometheus (métricas) e Loki (logs) | `http://localhost:3000` |
| `seed` | Gera os dados e as permissões, depois sai | — |

## Dados (sintéticos e determinísticos)

- 5 times, um por região: `sul`, `sudeste`, `nordeste`, `centro-oeste` e `norte`.
- 50 usuários, `u01` a `u50`, com 10 por time (`u01`–`u10` no `sul`, `u11`–`u20` no `sudeste` e assim por diante).
- 5.000 registros de CRM: negócios (50%), contas (25%) e contatos (25%). 10% dos registros são públicos.
- Regra de acesso (`openfga/model.fga`): o usuário vê os registros do próprio time e os públicos, cerca de 27,5% do total.

O seed usa uma semente fixa e gera sempre os mesmos dados. Assim, as medições de antes e depois rodam nas mesmas condições.
