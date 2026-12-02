# IronCalc 0.9.1 no RUSTCEL

A cópia vem do pacote ironcalc 0.9.1 do crates.io. As licenças MIT e Apache 2.0 estão nesta pasta.

No arquivo src/export/mod.rs, **write_xlsx_parts** entrega cada parte XML gerada a um callback. O RUSTCEL insere os metadados do seu modelo e grava as partes no mesmo ZIP. **save_xlsx_to_writer** mantém a assinatura e usa o gravador padrão.

No importador, **load_with_sheet_metadata** recebe um ZIP já aberto e retorna o modelo junto com o XML fora de **sheetData**. O leitor captura esses eventos enquanto percorre a aba e o RUSTCEL usa o resultado para interpretar os metadados. As APIs de importação anteriores continuam disponíveis.

Na leitura das células, as referências A1 simples são verificadas e convertidas na mesma passagem pelos caracteres. Para abas grandes com estrutura adequada, o importador descompacta o XML em buffers reutilizáveis de 32 MiB, separa os blocos em limites de linha e encaminha a leitura aos trabalhadores paralelos. A junção mantém a ordem das linhas e resolve fórmulas compartilhadas entre blocos. Quando a aba exige estado compartilhado durante a leitura, o importador reabre sua entrada no ZIP e usa o leitor sequencial com buffer de 64 KiB.

O gravador de abas escreve cada linha e célula diretamente no XML da aba. Isso evita as listas e cópias intermediárias do conteúdo de sheetData.

O importador e o gravador preservam o nome da aba em nomes definidos cuja referência termina em #REF!, como no Excel.

A leitura e a gravação da formatação condicional preservam estilos de fonte explicitamente desativados e regras sem estilo diferencial.

O importador conserva a identidade e a posição dos ícones de conjuntos padrão. O gravador usa esses dados para manter o conjunto e a ordem invertida no XLSX.
