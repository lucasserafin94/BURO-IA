# Política de segurança

## Reportar uma vulnerabilidade

Não abra issue pública. Envie os detalhes de forma privada ao proprietário do repositório
(GitHub → *Security* → *Report a vulnerability*, quando habilitado, ou contato direto).
Inclua a versão, o sistema operacional, os passos para reproduzir e o impacto.

## Versões suportadas

| Versão | Suporte |
|---|---|
| 0.3.x | Correções na branch `main`, entregues pela atualização automática |

## Garantias de design

- Local-first: conversas, modelos e configurações ficam no computador do usuário.
- Sem telemetria. Qualquer telemetria futura será opt-in explícito.
- O frontend não tem acesso a shell nem a filesystem. Toda ação passa pelo backend Rust.
- Segredos nunca são gravados em texto puro no banco de dados.
- Ações agentic destrutivas sempre exigem confirmação (PermissionsEngine).

O modelo de ameaças completo está em [docs/security.md](docs/security.md).
