# Security Policy

BURO AI é um aplicativo local-first com potencial para acessar arquivos, navegador, terminal, microfone e integrações remotas. Segurança é parte da arquitetura, não uma camada opcional.

## Estado atual

O projeto está em fase de foundation/bootstrap. Ainda não existe uma release de produção suportada.

## Princípios

- menor privilégio por padrão;
- nenhuma execução de shell diretamente pelo frontend;
- ações sensíveis mediadas pelo backend e pelo Permissions Engine;
- segredos fora de logs, commits e banco de dados em texto puro;
- conexões cloud e remotas explicitamente identificadas;
- modelos e downloads carregam informação de origem e confiança;
- ações destrutivas ou privilegiadas exigem confirmação explícita.

## Classes de permissão planejadas

- `filesystem.read`
- `filesystem.write`
- `filesystem.delete`
- `shell.execute`
- `browser.navigate`
- `browser.download`
- `software.install`
- `network.internet`
- `network.local`
- `microphone`
- `camera`

Políticas de interface previstas:

- Allow once
- Allow this conversation
- Always allow
- Deny

Permissões perigosas não devem ser promovidas silenciosamente para autorização permanente.

## Dados locais

Conversas e assets devem permanecer locais por padrão. Qualquer envio para serviços cloud deverá ser explícito na interface.

## Segredos

Tokens, chaves e credenciais devem usar keychain/credential manager do sistema operacional. Nunca commitar `.env`, tokens ou dumps contendo credenciais.

## Dependências e downloads

- preferir HTTPS;
- verificar checksum/assinatura quando disponível;
- validar espaço em disco antes de downloads grandes;
- distinguir fontes curated de community;
- não executar automaticamente conteúdo baixado de origem não confiável.

## Reporte de vulnerabilidades

Enquanto o repositório permanecer privado, reporte vulnerabilidades diretamente ao proprietário do repositório. Não abra issue pública contendo detalhes exploráveis antes de existir um processo formal de disclosure.
