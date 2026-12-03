# RUSTCEL

RUSTCEL é um editor de planilhas XLSX para Windows, escrito em Rust. O projeto prioriza abrir planilhas grandes, filtrar os registros e excluir linhas visíveis em lote.

## Instalação

Baixe o executável gratuito em [Releases](https://github.com/DaviWatzeck/rustcel/releases). Abra um XLSX pelo menu **Arquivo → Abrir XLSX**. A barra de progresso mostra o andamento da leitura.

Para excluir registros, aplique o filtro no cabeçalho e use **Excluir linhas visíveis**. As linhas ocultas pelo filtro são preservadas. Use **Salvar como** para gravar em outra pasta de trabalho.

O aplicativo sinaliza recursos de XLSX que limitam a gravação e pode abrir esses arquivos em modo de visualização.

## Prévia de impressão

Abra **Arquivo → Visualizar impressão** ou pressione **Ctrl+P** para conferir as páginas da aba ativa. Use **Anterior**, **Próxima** ou informe o número da página. A prévia considera a área de impressão, o tamanho e a orientação do papel, a escala, as margens, os títulos repetidos, as quebras e os cabeçalhos e rodapés. As linhas ocultadas por filtros e as colunas ocultas são omitidas.

Com o tamanho de papel definido como padrão da impressora, o RUSTCEL usa A4 na prévia. A paginação é estimada e pode variar com fontes, tamanhos personalizados e o driver da impressora.

Clique em **Exportar PDF** na prévia para salvar todas as páginas da aba ativa ou um intervalo. O PDF usa a paginação mostrada no RUSTCEL e preserva o texto selecionável e a numeração original das páginas escolhidas.

Na prévia, escolha **Aba ativa**, **Seleção** ou **Pasta de trabalho inteira**. A seleção usa os intervalos escolhidos na grade. A pasta inteira segue a ordem das abas visíveis, mantém o papel e a orientação de cada uma e continua a numeração, salvo quando uma aba define um número inicial próprio. Use **Ignorar área de impressão** para abranger toda a área usada.

No Windows, clique em **Imprimir…** na prévia para escolher a impressora, as páginas e as cópias no diálogo do sistema. O RUSTCEL monta as páginas em segundo plano e informa quando o trabalho é enviado à fila da impressora.

## Quebras de página

Em **Layout da Página → Quebras**, escolha **Inserir quebra de página**, **Remover quebra de página** ou **Redefinir todas as quebras**. Selecione a linha abaixo ou a coluna à direita do ponto de corte para atuar em um só eixo. Ao selecionar uma célula no interior da grade, o comando atua nos dois eixos.

As quebras aparecem como linhas tracejadas e são conservadas no XLSX. Ao redefinir, o RUSTCEL remove as quebras manuais e mantém as automáticas já gravadas no arquivo. **Ctrl+Z** desfaz a alteração.

## Visualização da Quebra de Página

Em **Exibir → Quebra de Página** ou pelo atalho na barra de status, confira a área que será impressa e a numeração das páginas na grade. Os cortes automáticos aparecem tracejados e os manuais aparecem em linha contínua. Use **Normal** para voltar à planilha sem a visualização.

Arraste uma linha interna para ajustar um corte. Mover um corte automático cria uma quebra manual na nova posição. Arraste um corte manual para além dos cabeçalhos para removê-lo. Ao usar **Ajustar a páginas**, mude o dimensionamento para percentual para editar os cortes. **Ctrl+Z** desfaz o ajuste. O XLSX grava o modo de exibição por aba e as quebras manuais.

## Títulos de impressão

Abra **Layout da Página → Imprimir Títulos** para repetir linhas no topo ou colunas à esquerda de cada página. Digite um intervalo como `$1:$3` ou `$A:$B`. Para escolher na grade, use **Selecionar linhas** ou **Selecionar colunas** e confirme a seleção. Deixe o campo vazio para desativar a repetição naquele eixo.

Cada aba guarda seus próprios títulos no XLSX. A área de impressão e as quebras existentes são preservadas, e **Ctrl+Z** desfaz a alteração.

## Configurar página

Em **Layout da Página → Configurar Página**, escolha orientação e tamanho do papel na aba **Página**. Edite as medidas em centímetros e a centralização em **Margens**. A aba **Planilha** reúne as opções para imprimir linhas de grade, letras das colunas e números das linhas.

As escolhas são gravadas por aba no XLSX e podem ser desfeitas com **Ctrl+Z**. A configuração de impressão é independente da exibição das linhas de grade e dos cabeçalhos na tela.

Em **Dimensionamento**, escolha **Percentual** para imprimir de 10% a 400% do tamanho original ou **Ajustar a páginas** para limitar a largura e a altura. Por exemplo, informe `1` na largura e deixe a altura em branco para imprimir todas as colunas juntas e usar quantas páginas forem necessárias na vertical. Quando o ajuste por páginas está ativo, as quebras manuais ficam guardadas para a escala percentual.

Informe **Número da primeira página** para iniciar a numeração em outro número. Deixe o campo em branco para numeração automática. Na aba **Planilha**, escolha a ordem das páginas e, se desejar, ative a impressão em preto e branco ou em rascunho. O campo **Erros de célula** controla como os erros serão impressos, preservando os valores e fórmulas na planilha.

## Cabeçalho e rodapé de impressão

Abra **Inserir → Cabeçalho e Rodapé** ou a aba **Cabeçalho e rodapé** em **Configurar Página**. Edite as áreas esquerda, central e direita e use **Inserir campo** para acrescentar número da página, total de páginas, data ou informações do arquivo. Digite `&&` para imprimir um sinal de `&`.

Use **Primeira página diferente** ou **Pares e ímpares diferentes** para editar essas variantes. O RUSTCEL grava a configuração por aba no XLSX e **Ctrl+Z** desfaz a edição.

## Importar texto ou CSV

Em **Dados → De Texto/CSV…**, escolha um arquivo CSV, TSV ou TXT delimitado. A prévia sugere a codificação e o separador. Você pode alterar os dois, indicar se a primeira linha contém cabeçalhos e informar se números e datas no arquivo seguem o padrão brasileiro ou americano.

Defina o tipo padrão para a importação ou ajuste uma coluna na prévia. **Automático** reconhece números e datas e preserva identificadores com zeros à esquerda ou mais de 15 dígitos. **Texto** preserva o conteúdo do campo. Valores que não correspondem ao tipo escolhido ficam como texto e são contados na barra de status.

**Carregar em nova aba** cria uma tabela com filtros. Textos iniciados por `=` entram como valores literais. **Ctrl+Z** desfaz a importação inteira, e **Salvar** grava a tabela e os dados no XLSX.

## Exportar texto ou CSV

Abra **Arquivo → Exportar texto/CSV…**. Escolha a aba ativa, a seleção ou a tabela ou filtro atual. Use **Somente linhas e colunas visíveis** para levar ao arquivo apenas o que aparece na grade. Se o cursor está dentro de um filtro ativo, essa opção já vem marcada.

Escolha o separador, a codificação e o destino. A exportação grava os resultados das fórmulas, com a formatação dos valores por padrão. **Números sem formatação** usa ponto decimal e números de série para datas. O CSV ou TXT é gravado como um arquivo separado.

## Texto para Colunas

Selecione os dados de uma coluna e abra **Dados → Texto para Colunas**. Selecione **Delimitado** para separar por vírgula, tabulação ou outro caractere. Use **Largura fixa** quando a separação estiver sempre na mesma posição. Avance para conferir a prévia.

Na última etapa, selecione cada campo pela prévia ou pelo número. **Texto** preserva códigos como `001`, **Geral** reconhece números e outros valores, e **Data** interpreta a ordem escolhida de dia, mês e ano. Datas inválidas ficam como texto. **Pular** omite o campo e aproxima os campos seguintes.

Informe a primeira célula do destino e clique em **Concluir**. O RUSTCEL pede confirmação antes de substituir dados no destino. Use **Ctrl+Z** para desfazer a conversão inteira.

## Colar valores

Copie células no RUSTCEL, selecione o destino e use **Página Inicial → Colar → Colar valores**. O destino mantém sua formatação e recebe os resultados calculados. Com **Ctrl+Alt+V**, escolha **Valores** ou pressione **V**, depois confirme com **Enter**. Use **Ctrl+Z** para desfazer.

## Colar fórmulas

Use **Página Inicial → Colar → Colar fórmulas** ou pressione **Ctrl+Alt+V**, **F** e **Enter**. O RUSTCEL ajusta as referências relativas das fórmulas escalares, mantém as absolutas e preserva o formato e as listas de validação do destino. As células copiadas que contêm dados fixos mantêm seus valores. Para copiar resultados matriciais, use **Colar valores**.

## Colar com formatos de número

Abra **Página Inicial → Colar** ou **Ctrl+Alt+V** para escolher **Fórmulas e formatos de número** (**L**) ou **Valores e formatos de número** (**U**). Os dois comandos trazem o formato numérico da origem, como data, moeda ou porcentagem, e preservam fontes, preenchimentos, bordas e listas de validação do destino. O primeiro mantém as fórmulas escalares, e o segundo cola os resultados calculados, inclusive de fórmulas matriciais.

## Ignorar em branco

Marque **Ignorar em branco** no diálogo **Colar especial** para preservar as posições do destino correspondentes a células vazias da origem. A opção combina com a colagem de conteúdo, formatos e validação. Zero e fórmulas que exibem texto vazio continuam sendo colados. Toda a colagem pode ser desfeita com **Ctrl+Z**.

## Transpor

Copie uma faixa no RUSTCEL e use **Página Inicial → Colar → Transpor**, ou marque **Transpor** em **Colar especial**. A faixa de destino começa na célula selecionada e troca a ordem dos eixos da origem. O comando pode combinar transposição com **Ignorar em branco**, formatos e validações. As fórmulas escalares seguem as regras normais de referências relativas e absolutas na nova posição. No modo **Tudo**, os resultados matriciais são colados como valores com o estilo da origem.

## Operações em Colar especial

Copie um número ou uma faixa, selecione o destino e abra **Ctrl+Alt+V**. Escolha **Somar**, **Subtrair**, **Multiplicar** ou **Dividir**. Um único operando copiado é aplicado à seleção inteira. Um bloco também se repete quando suas dimensões cabem um número inteiro de vezes na seleção. Copiar 2 e escolher **Subtrair** sobre 10 produz 8.

Em **Valores**, os resultados viram valores fixos e mantêm os formatos do destino. Os modos de fórmulas combinam expressões escalares e ajustam as referências relativas da origem. **Ignorar em branco** e **Transpor** podem ser usadas com as operações. Uma divisão por zero gera um erro de célula. Use **Ctrl+Z** para desfazer a alteração inteira.

## Colar formatos

Use **Página Inicial → Colar → Colar formatos** ou pressione **Ctrl+Alt+V**, **T** e **Enter** após copiar células no RUSTCEL. O comando aplica fontes, preenchimentos, bordas, alinhamentos e formatos numéricos dentro da mesma pasta de trabalho. Valores, fórmulas, regras de validação e regras de formatação condicional do destino são preservados.

## Tudo, exceto bordas

Em **Colar especial**, escolha **Tudo, exceto bordas** ou use **Ctrl+Alt+V → X → Enter**. O modo aplica os valores, as fórmulas escalares, as listas de validação e a formatação da origem, mantendo as bordas do destino. A opção combina com **Transpor**, **Ignorar em branco** e as operações de colagem.

### Ir para especial

Abra **Página Inicial → Localizar → Ir para especial…** ou **Ctrl+G → Especial…**. Use **Região atual** para selecionar o bloco de dados ao redor da célula ativa, **Matriz atual** para selecionar a faixa de uma fórmula matricial, ou **Última célula** para ir ao canto inferior direito da área usada, incluindo células formatadas.

Em **Fórmulas** e **Constantes**, marque **Números**, **Texto**, **Valores lógicos** ou **Erros**. Selecione uma faixa para limitar a busca. Com uma única célula ativa, a busca abrange a planilha. **Delete** e a formatação atuam nas células encontradas. A cópia de áreas separadas funciona quando todas as linhas da seleção têm as mesmas colunas.

Use **Em branco** para selecionar células sem conteúdo, inclusive as que já têm formatação. O comando procura no intervalo selecionado ou na área usada da planilha quando há uma única célula ativa. Fórmulas que exibem texto vazio, valores zero e regiões mescladas com conteúdo ficam fora da seleção.

Para preencher um intervalo ou várias áreas, selecione as células, digite um valor ou uma fórmula na célula ativa e pressione **Ctrl+Enter**. Referências relativas se ajustam a cada destino e referências absolutas são preservadas. **Ctrl+Z** desfaz o preenchimento inteiro. Use **Somente células visíveis** antes de digitar para limitar a edição às células exibidas.

**Diferenças de linha** usa a coluna da célula ativa como referência em cada linha. **Diferenças de coluna** usa a linha da célula ativa como referência em cada coluna. Os comandos comparam o conteúdo das células e o padrão de referências relativas das fórmulas.

Selecione uma faixa e use **Somente células visíveis** ou `Alt+;` para retirar da seleção as linhas e colunas ocultas, inclusive pelas regras de um filtro. **Ctrl+C** copia a faixa visível. Em um filtro ativo, **Excluir linhas visíveis → Na seleção** exclui somente os registros correspondentes e permite desfazer.

## Colar validação

Copie as células e use **Página Inicial → Colar → Colar validação** ou **Ctrl+Alt+V → N → Enter**. Ao copiar uma única célula, a regra de lista suspensa se aplica a toda a seleção de destino. Ao copiar um bloco, as regras seguem as posições das células copiadas. As células de origem sem regra removem a validação na posição correspondente. Os dados, as fórmulas e a formatação do destino são preservados. Use **Ctrl+Z** para desfazer.

## Colar vínculo

Copie as células e use **Página Inicial → Colar → Colar vínculo** ou selecione **Colar vínculo** no diálogo **Colar especial**. O destino recebe fórmulas com referências absolutas à origem e acompanha alterações nos valores. Os vínculos podem apontar para outras abas da mesma pasta de trabalho. O destino mantém a formatação e as listas de validação. Use **Ctrl+Z** para desfazer.

## Colar larguras de coluna

Copie células que abrangem as colunas de origem, selecione o destino e use **Página Inicial → Colar → Colar larguras de coluna** ou **Ctrl+Alt+V → W → Enter**. Uma seleção de destino com largura múltipla do bloco copiado repete a sequência. O comando preserva valores, fórmulas e estilos das células. As larguras são gravadas no XLSX e podem ser desfeitas com **Ctrl+Z**.

## Remover duplicatas

Em **Dados → Remover Duplicatas**, escolha as colunas que identificam cada registro e indique se a primeira linha contém cabeçalhos. O RUSTCEL compara os valores exibidos, mantém a primeira ocorrência e compacta os registros dentro do intervalo ou da tabela. Ao concluir, o diálogo mostra quantos registros foram removidos e quantos permaneceram. **Ctrl+Z** desfaz toda a operação.

## Validação de dados

Selecione as células e abra **Dados → Validação de Dados**. Em **Permitir**, escolha **Lista**, **Número inteiro**, **Decimal**, **Data**, **Hora** ou **Comprimento do texto**. Para restringir os valores, escolha uma condição e informe um limite fixo ou um intervalo. Você pode digitar datas como `2026-12-03` e horários como `08:30`.

Escolha como tratar entradas inválidas. **Bloquear valor** mantém a célula anterior. **Mostrar aviso** e **Mostrar informação** permitem confirmar a entrada. A regra é salva no XLSX. Use **Limpar validação** para removê-la e **Ctrl+Z** para desfazer.

Em **Personalizado**, informe uma fórmula que retorne verdadeiro para entradas válidas. Escreva a fórmula para a primeira célula da seleção. Por exemplo, em A2:A10, `=CONT.SE($A$2:$A$10;A2)=1` exige valores únicos. Os limites das regras também aceitam fórmulas, como `=$D$1`.

Em **Mensagem de entrada**, escreva uma orientação para aparecer ao selecionar a célula. Em **Alerta de erro**, personalize o título e a mensagem apresentados quando alguém digita um valor inválido. As duas mensagens ficam gravadas no XLSX.
Use **Qualquer valor** para mostrar a orientação sem restringir a digitação.

Na seta ao lado de **Validação de Dados**, escolha **Circular Dados Inválidos** para conferir os valores já preenchidos na aba, inclusive os colados e os resultados de fórmulas. Corrigir uma entrada remove o círculo correspondente. **Limpar Círculos de Validação** oculta todos os círculos da aba.

## Preencher uma série

Insira o valor inicial, selecione o intervalo e abra **Página Inicial → Preencher → Série…**. Escolha linhas ou colunas, o tipo de série e o incremento. Para datas, escolha dias, dias úteis, meses ou anos. Para estender uma única célula, informe o limite. **Tendência** projeta valores a partir de dois ou mais dados numéricos. **Autopreencher** continua padrões como `NF-007` e `NF-008`, datas e nomes do calendário, ou repete a sequência inicial com referências relativas ajustadas. **Ctrl+Z** desfaz a operação.

## Orientação do texto

Selecione as células e abra **Página Inicial → Alinhamento → Orientação do texto** para inclinar ou girar o texto, empilhar os caracteres na vertical ou voltar à horizontal. Em **Formatar alinhamento…**, informe um ângulo de −90° a 90°. Ajuste a altura da linha para dar espaço a títulos longos.

**Ctrl+Z** desfaz a alteração. A orientação acompanha o formato da célula no XLSX, na prévia de impressão e no PDF.

## AutoAjuste da altura da linha

Selecione as linhas ou as células e abra **Página Inicial → Formatar → AutoAjuste da Altura da Linha**. O comando também está no menu do cabeçalho da linha e pode ser acionado com um duplo clique no limite inferior do cabeçalho.

O RUSTCEL calcula a altura de cada linha visível usando a fonte, a largura da coluna, as quebras e a orientação do texto. Linhas e colunas ocultas ficam fora da medição. Em áreas mescladas, use **Altura da linha…** para ajustar o título manualmente. O XLSX guarda as alturas e **Ctrl+Z** desfaz o ajuste em lote.

## Formatação condicional

Em **Página Inicial → Formatação Condicional → Valores Duplicados…**, escolha realçar valores duplicados ou exclusivos e selecione a cor. Em **Nova Regra por Fórmula…**, digite uma fórmula começando com `=`. Use referências relativas quando a comparação deve acompanhar cada linha ou coluna. Por exemplo, `=$A2>100` realça a linha correspondente quando o valor da coluna A passa de 100.

Em **Gerenciar regras…**, edite o intervalo, o critério e a prioridade das regras. Use **Ctrl+Z** para desfazer mudanças. As regras são salvas no XLSX.

## Estrutura de tópicos

Selecione um intervalo e, na guia **Dados**, abra o menu **Estrutura de Tópicos** ou **Agrupar**, conforme a largura da janela. Escolha **Agrupar linhas** ou **Agrupar colunas**. Os botões **−** e **+** junto aos cabeçalhos recolhem e expandem os grupos. Em **Níveis de linhas** ou **Níveis de colunas**, escolha quanto detalhe mostrar ou limpe a estrutura daquele eixo. O RUSTCEL grava os níveis e os botões de resumo no XLSX e permite desfazer alterações com **Ctrl+Z**.

Para classificar linhas agrupadas, selecione os grupos completos com suas linhas de resumo e inclua todas as colunas usadas nessas linhas. A ordem é definida pelo valor, pela cor ou pelo ícone do resumo. Os detalhes, os grupos aninhados e as linhas recolhidas acompanham o grupo. Uma linha de resumo que esteja oculta por filtro ou ocultação manual mantém seu grupo no lugar.

Ao salvar pelo RUSTCEL, linhas e colunas ocultadas manualmente continuam ocultas quando o grupo é expandido após reabrir o XLSX. O arquivo também preserva o estado de grupos aninhados que usam a mesma linha ou coluna de resumo. Esses detalhes adicionais podem ser descartados por outros programas que regravem a pasta de trabalho.

## Inserir subtotais

Selecione uma lista com cabeçalhos e abra **Dados → Estrutura de Tópicos → Subtotal**. Escolha a coluna que muda a cada grupo, a função e as colunas que recebem os cálculos. Você pode indicar uma segunda categoria e colocar os resumos acima ou abaixo dos detalhes.

Marque **Quebra de página entre grupos** para iniciar uma nova página em cada grupo principal. Os subgrupos continuam na mesma seção do grupo principal. O XLSX guarda as quebras de forma nativa, e o RUSTCEL identifica as que adicionou para atualizar ou remover somente essas quebras ao refazer os subtotais.

Para remover os subtotais, selecione uma célula dentro da lista e abra **Dados → Estrutura de Tópicos → Subtotal → Remover todos**. O comando conserva as linhas de detalhe e pode ser desfeito com **Ctrl+Z**. Funciona também após salvar e reabrir o XLSX.

Para mudar os cálculos ou reorganizar os grupos, abra **Subtotal** na lista existente, ajuste as opções e escolha **Substituir subtotais**. **Ctrl+Z** restaura os resumos anteriores em uma única etapa.

Ao trocar a função com os mesmos grupos, colunas de cálculo e posição do resumo, o RUSTCEL atualiza as fórmulas nas próprias células. As referências a essas células e o estado recolhido dos grupos são preservados.

Se um resumo mudar de posição, as referências diretas acompanham o novo endereço quando a coluna calculada e as linhas de detalhe do grupo correspondem. A substituição também atualiza referências diretas ao total geral nas colunas mantidas. Referências a subtotais eliminados exibem `#REF!`.

O RUSTCEL insere fórmulas `SUBTOTAL`, um total geral e grupos recolhíveis. O total geral usa os registros de detalhe. O comando opera em listas fora de tabelas e sem grupos de linhas existentes na seleção. **Ctrl+Z** desfaz toda a inserção.

## Classificar da esquerda para a direita

Para ordenar colunas, selecione um intervalo sem tabela nem AutoFiltro e abra **Dados → Classificar**. Em **Orientação**, escolha **Da esquerda para a direita** e selecione a linha que define a ordem. Colunas ocultas fora dos grupos ficam no lugar. Para mover grupos de colunas, inclua seus resumos e todas as linhas usadas nessas colunas.

## Classificar por cor ou ícone

Em **Dados → Classificar**, escolha uma coluna e classifique por valor, cor da célula, cor da fonte ou ícone. Para cor e ícone, escolha o destaque e indique se os registros devem ficar no topo ou no final. Use **Adicionar nível** para combinar critérios, inclusive cores diferentes da mesma coluna. Os níveis mais altos têm prioridade.

A classificação mantém as linhas ocultas nas posições originais. Os critérios são salvos no XLSX, e **Ctrl+Z** restaura a ordem anterior.

## Filtro Avançado

Selecione uma célula na lista e abra **Dados → Filtrar → Filtro Avançado…**. Informe um intervalo de critérios na mesma aba, com os cabeçalhos da lista na primeira linha. As condições da mesma linha são combinadas, e cada linha adicional é uma alternativa. Repita um cabeçalho para definir dois limites do mesmo valor.

Use **Somente registros exclusivos** para remover repetições do resultado. Uma fórmula sob um cabeçalho diferente pode testar cada registro. **Copiar para outro local** extrai valores com seus formatos numéricos. Informe uma célula para copiar a lista completa ou uma linha de cabeçalhos para escolher quais colunas copiar.

**Limpar filtro** volta a mostrar os registros, **Reaplicar filtro** lê novamente os critérios e **Ctrl+Z** desfaz a filtragem ou a cópia.

## Consolidar

Selecione a primeira célula do resultado e abra **Dados → Consolidar**. Escolha a função de resumo e adicione os intervalos de origem. Por padrão, o RUSTCEL combina as células pela posição. Marque **Linha superior**, **Coluna esquerda** ou as duas para combinar pelos rótulos e incluir categorias que só aparecem em algumas origens.

**Criar vínculos com os dados de origem** produz fórmulas que acompanham os valores dos intervalos em outras abas da mesma pasta de trabalho. Se houver dados no destino, a consolidação pede confirmação. **Ctrl+Z** desfaz a alteração.

## Atingir Meta

Abra **Dados → Hipóteses → Atingir Meta…**. Indique a fórmula em **Definir célula**, o resultado desejado em **Até o valor** e a célula de entrada em **Alterando a célula**. A entrada pode estar vazia ou conter um número fixo. É possível digitar metas como `125,50` e `1,5%`.

**Buscar valor** mostra uma prévia da solução ou da melhor aproximação encontrada. A planilha recebe o número sugerido quando você clica em **Aplicar valor**. Use **Ctrl+Z** para restaurar a entrada anterior.

## Gerenciador de Cenários

Abra **Dados → Hipóteses → Gerenciador de Cenários…**. Use **Adicionar…** para nomear um cenário, escolher até 32 células de entrada e salvar o que cada célula deve receber. **Mostrar** aplica os valores e recalcula a pasta. **Mesclar…** copia cenários de outra aba da pasta atual. Os cenários são gravados no XLSX e as alterações podem ser desfeitas.

Use **Resumo…** para comparar os cenários lado a lado em uma nova aba. Informe as células de resultado se quiser incluir fórmulas na comparação. A aba de resumo guarda os resultados calculados no momento em que foi criada.

## Tabela de Dados

Selecione o bloco com os valores de teste, as fórmulas e a área de resultados. Abra **Dados → Hipóteses → Tabela de Dados…**. Para simular uma entrada, coloque os valores na linha superior ou na coluna esquerda e as fórmulas na borda oposta. Para simular duas entradas, use as duas bordas para os valores e coloque a fórmula no canto superior esquerdo.

Informe as células de entrada e clique em **Calcular tabela**. A Tabela de Dados compara os resultados sem substituir as entradas originais. O cálculo é atualizado quando a pasta é recalculada, e o XLSX conserva a fórmula nativa da tabela. Selecione um resultado para reabrir o diálogo e editar ou remover a tabela inteira. Use **Ctrl+Z** para desfazer.

## Auditoria de fórmulas

Selecione uma célula e abra **Fórmulas → Auditoria de fórmulas**. **Rastrear precedentes** aponta para a fórmula a partir das células que ela usa. **Rastrear dependentes** parte da célula ativa e aponta para as fórmulas que a usam. Clique novamente no mesmo comando para avançar um nível.

Use o ícone de planilha na grade ou **Referências rastreadas…** para ir a uma célula ou faixa, inclusive em outra aba. **Remover setas** limpa todos os vínculos ou remove um nível de uma direção. Alterações na pasta limpam o rastreamento da tela.

O rastreamento cobre endereços, intervalos, nomes que apontam para intervalos, referências de tabelas e fórmulas despejadas. Quando a fórmula calcula um endereço com **INDIRETO** ou **DESLOC**, o RUSTCEL avisa que a lista pode ser parcial. Cada nível mostra até 512 vínculos.

## Mostrar fórmulas

Em **Fórmulas → Auditoria de fórmulas**, marque **Mostrar fórmulas** ou pressione **Ctrl + acento grave**. A grade exibe as fórmulas no lugar dos resultados e amplia temporariamente as colunas. Clique novamente para voltar aos resultados. Constantes e células preenchidas por um resultado despejado mantêm seus valores visíveis.

A configuração é individual por aba e é gravada no XLSX. Os cálculos e as larguras salvas das colunas são preservados ao alternar.

## Janela de Inspeção

Abra **Fórmulas → Auditoria de fórmulas → Janela de Inspeção**. Escolha **Adicionar inspeção…** para acompanhar uma célula, um intervalo ou um nome definido. A janela mostra o valor atualizado e a fórmula, inclusive de outras abas da pasta.

Clique duas vezes em uma entrada para ir à célula. Use **Fixar no rodapé** para deixar a inspeção abaixo da grade. **Excluir inspeção** remove as entradas selecionadas. A lista é gravada no XLSX.

## Verificação de Erros

Abra **Fórmulas → Auditoria de fórmulas → Verificar erros…** para encontrar fórmulas que retornam erros na aba. Use **Anterior** e **Próximo** para navegar e **Rastrear erro** para ver de onde vêm as referências. As fórmulas com erro aparecem com um triângulo no canto da célula.

**Ignorar erro** silencia o aviso daquela célula e grava a escolha no XLSX. **Restaurar erros de fórmula ignorados** volta a mostrar os avisos da pasta. Use **Verificar novamente** depois de editar as fórmulas.

## Avaliar fórmula

Selecione uma célula e abra **Fórmulas → Auditoria de fórmulas → Avaliar fórmula…**. Use **Avaliar** para percorrer as expressões na ordem em que o motor as calcula. A janela mostra o trecho avaliado, seu resultado e o próximo trecho. **Entrar na referência** abre a avaliação de uma célula que contém fórmula, inclusive de outra aba. **Sair da referência** retorna à fórmula anterior e **Reiniciar** volta à primeira etapa.

A avaliação lê os valores atuais das referências sem alterar a pasta. Funções voláteis podem produzir outro resultado na avaliação. Para fórmulas matriciais, o resultado final mostra o valor da célula de origem.

## Opções de cálculo

Em **Fórmulas → Cálculo → Opções de cálculo**, escolha **Automático**, **Parcial (exceto tabelas de dados)** ou **Manual**. No modo manual, as edições preservam os resultados já calculados, e a barra de status indica quando há cálculo pendente. Use **Calcular agora** (**F9**) para atualizar a pasta ou **Calcular planilha** (**Shift+F9**) para atualizar a aba ativa usando os valores disponíveis nas outras abas.

As opções são gravadas no XLSX. No modo manual, **Recalcular antes de salvar** pode ser desmarcado para manter os resultados existentes no arquivo.

## Compilar e testar

No Windows, instale o Rust com o toolchain MSVC e as ferramentas de compilação C++ do Visual Studio. A CI usa Rust 1.100.0.

```powershell
cargo build --release --locked --bin RUSTCEL
cargo test --locked
```

O executável fica em **target/release/RUSTCEL.exe**. Os testes automáticos usam dados sintéticos e podem rodar sem o Excel instalado.

O aplicativo usa [egui](https://github.com/emilk/egui) para a interface e uma versão adaptada do [IronCalc](https://github.com/ironcalc/IronCalc) para dados e fórmulas.

Leia o [guia de contribuição](CONTRIBUTING.md) para enviar mudanças. O código próprio usa a [licença MIT](LICENSE). As dependências mantêm [seus avisos e licenças](THIRD-PARTY.md).
