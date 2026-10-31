# BURO Relay

Roteia frames cifrados ponta a ponta entre o BURO no computador e os celulares pareados.
O computador e o celular abrem conexões **de saída** até o relay; o computador não abre
nenhuma porta. O relay vê ids, tamanhos e horários, nunca o conteúdo, e não guarda nada.

- `GET /v1/ws` — WebSocket. Primeiro frame: `challenge`; o par responde `auth` com a
  assinatura Ed25519 do desafio. O id (`h_…`/`d_…`) é derivado da chave, então não dá para
  se passar por outro computador.
- `GET /health` — `ok hosts=N devices=M`.

```bash
cargo run --release -p buro-relay            # escuta em 127.0.0.1:8787
BURO_RELAY_ADDR=0.0.0.0:8787 cargo run --release -p buro-relay   # rede local (testes)
```

Passo a passo completo (casa, Fly.io, VPS, app, notificações): `docs/remote/DEPLOY.md`.

Para usar fora de casa (4G/5G, trabalho), hospede o relay num servidor público com TLS
(VPS + Caddy, Fly.io, Railway…) e use `wss://seu-dominio` no BURO. O `Dockerfile` desta
pasta gera a imagem. Mesmo sem TLS o conteúdo continua cifrado (Noise), mas use TLS.
