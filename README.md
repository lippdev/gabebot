# GabeBot

O GabeBot é uma barra de diagnóstico para Windows desenvolvida com **Rust + Rune**. Clique na barra no topo do monitor, escolha uma consulta ou digite um pedido como “Quanto de RAM tenho livre?”. O resultado aparece na própria barra.

| Consulta | Resultado |
| --- | --- |
| Memória | RAM disponível e total em GiB |
| Hardware | Processador, placa de vídeo, memória e espaço livre em disco |
| BIOS | Placa-mãe, versão e data do firmware, quando informadas pelo Windows |
| Energia | Nome do plano de energia ativo |
| Desempenho | Utilização de CPU e GPU |
| Ping | Latência até 1.1.1.1, quando o destino responde |

## Executar no Windows

Instale o Rust com o toolchain MSVC x64, os Build Tools do Visual Studio com C++ e o Windows SDK. Na pasta do projeto, execute:

```powershell
cargo run --release --locked
```

Para reabrir a versão compilada, execute `target\release\gabebot.exe`. Use **Recolher** para fechar o painel e **Sair** para encerrar o aplicativo.

## Testes

```powershell
cargo test --release --locked
```

## Licença

GNU Affero General Public License, versão 3. Consulte a [licença](LICENSE).
