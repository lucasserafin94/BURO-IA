# Contributing to BURO AI

BURO AI está em desenvolvimento inicial. Mudanças devem preservar simplicidade de produto e separação arquitetural.

## Regras

1. Não acople regras de domínio diretamente a um runtime específico.
2. Não apresente funcionalidades não implementadas como prontas na UI ou documentação.
3. Não adicione dependências pesadas sem necessidade demonstrável.
4. Mantenha TypeScript em modo strict e erros Rust tipados quando aplicável.
5. Não commite credenciais, modelos, arquivos gerados ou caches.
6. Novas capacidades agentic devem definir permissões e riscos antes da implementação.
7. Atualize `docs/STATUS.md` quando o estado real do projeto mudar.

## Fluxo recomendado

- trabalhar em branch dedicada;
- mudanças pequenas e revisáveis;
- testes antes de implementação para comportamento novo quando possível;
- executar format, lint, tests e build antes de declarar conclusão;
- documentar limitações reais.

## Commits

Preferir Conventional Commits:

- `feat:` nova capacidade
- `fix:` correção
- `docs:` documentação
- `chore:` infraestrutura/scaffold
- `test:` testes
- `ci:` automação
- `refactor:` mudança interna sem alterar comportamento

## Pull requests

Uma PR deve explicar:

- problema resolvido;
- abordagem;
- riscos;
- testes executados;
- limitações conhecidas.

Não misture múltiplas features independentes na mesma PR sem necessidade.

## Licença

Não adicione arquivo `LICENSE` nem altere termos de licenciamento sem decisão explícita do proprietário do projeto.
