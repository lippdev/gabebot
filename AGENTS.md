# Fluxo de trabalho

Use o Fastsh para executar comandos de terminal no diretório da tarefa. No Windows, invoque `%LOCALAPPDATA%\fastsh\fastsh.exe run`.

Use Gitflow clássico. A base estável fica em `main` e a integração em `develop`. Abra `feature/*` e `release/*` a partir de `develop` e `hotfix/*` a partir de `main`. Conclua releases e hotfixes nas duas branches. Faça commits pequenos por mudança funcional, com mensagens que descrevam o resultado e verificações pertinentes.

Revise os arquivos preparados antes de cada publicação no remoto público.

Distribua apenas executáveis compilados do código do projeto. Utilize as APIs e ferramentas nativas do Windows para operações do sistema. A aplicação deve funcionar sem baixar ou iniciar utilitários executáveis de terceiros.
