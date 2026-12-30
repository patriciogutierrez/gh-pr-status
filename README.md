# PR Manager

App nativa de macOS para ver el estado de tus pull requests abiertos en GitHub, escrita con
[GPUI](https://www.gpui.rs/), el framework de UI acelerado por GPU de Zed. Agrupa tus PRs
según lo que esperan, sigue el pipeline de deploy que un bot comenta en cada PR y manda
notificaciones de macOS cuando un deploy avanza o falla y cuando te aprueban un PR.

```
┌──────────────────────────────────────────────────────┐
│ [Mis PRs (5)] [Mergeadas]   actualizado…     [Actua]│
│ 2 atención  1 listos  2 esperando  0 borradores      │
│ NECESITAN TU ATENCIÓN 2                              │
│ ● Registrar la redirección del formulario…        ⋯ │
│   (Arreglar CI: tests) payments #539 · Aprobado … 2 h│
│   ▸ [✗ Deploy falló] [pre-prod ✗] 🚨 Falló el read…  │
│ LISTOS PARA MERGE 1                                  │
│ ▌ …                                                  │
└──────────────────────────────────────────────────────┘
```

## Instalación

### 1. Requisitos

| Qué | Para qué | Cómo |
| --- | --- | --- |
| macOS 11 o superior | GPUI usa Metal | — |
| Xcode completo (no solo Command Line Tools) | GPUI compila sus shaders con `xcrun -sdk macosx metal` | App Store, luego `sudo xcode-select -s /Applications/Xcode.app` |
| Rust estable (probado con 1.92) | Compilar | `curl https://sh.rustup.rs -sSf \| sh` |
| GitHub CLI (`gh`) con sesión iniciada | Todos los datos salen de `gh api graphql` | `brew install gh` y `gh auth login` |
| `terminal-notifier` (opcional, recomendado) | Que el clic en una notificación lleve al agente o al PR que avisa | `brew install terminal-notifier` |

La app **no guarda ni maneja ningún token**: reutiliza la sesión de `gh`. Basta con que
`gh auth status` muestre una cuenta con el scope `repo` (para ver PRs de repos privados).

### 2. Configurar (opcional)

Sin configuración la app ya muestra tus PRs, sus checks, reviews y conflictos, y avisa
cuando te aprueban uno. El resto se configura en la ventana **Ajustes** (menú **PR Manager → Ajustes…** o
cmd-,): el seguimiento del **pipeline de deploy** (ver [El pipeline](#el-pipeline)), el
formulario de review de Slack y la carpeta del agente. Se guardan en este Mac, en
`~/Library/Application Support/PR Manager/settings.sqlite`, salvo el webhook y los tokens de
Slack, que van al **Llavero de macOS** (servicio `com.patriciogutierrez.pr-manager`). La
ventana nunca los muestra: dice si hay uno guardado, y lo que escribas lo reemplaza.

Cada ajuste lleva el nombre de la variable de entorno que lo configuraba antes. Si al abrir la
app una variable está definida y su ajuste no está guardado, la app la guarda; así se pasa
de un `.env` a Ajustes sin copiar nada a mano:

```sh
set -a; source .env; set +a; cargo run --release   # una vez; después basta con Ajustes
```

| Variable | Qué es | Ejemplo |
| --- | --- | --- |
| `GH_PR_STATUS_BOT` | Login de GitHub del bot que comenta las corridas del pipeline. Sin ella, no se muestran pipelines ni avisos de deploy | `my-deploy-bot` |
| `GH_PR_STATUS_GCP_PREPROD` | Proyecto de GCP del ambiente pre-prod, tal como aparece en el link a los logs (`…?project=<id>`) | `acme-staging` |
| `GH_PR_STATUS_GCP_PROD` | Proyecto de GCP de prod | `acme-prod` |
| `GH_PR_STATUS_GCP_DEVELOPMENT` | Proyecto de GCP de development | `acme-dev` |
| `GH_PR_STATUS_SLACK_CHANNEL` | ID del canal de Slack donde inicias tu workflow (por ejemplo, pedir review). Agrega «Solicitar review» al menú de cada PR | `C0123456789` |
| `GH_PR_STATUS_CODE_DIR` | Dónde están clonados los repos que lee el agente de cada grupo. Por defecto, `~/code` | `~/code` |
| `GH_PR_STATUS_COLUMN_WIDTH` | Ancho en píxeles de cada columna del tablero de un grupo, de 200 a 800. Por defecto, 300 | `360` |
| `GH_PR_STATUS_REVIEW_WEBHOOK` | URL del webhook del workflow de review de Slack (`hooks.slack.com/triggers/…`). Habilita el formulario «Solicitar review» | `https://hooks.slack.com/triggers/T…/…/…` |
| `GH_PR_STATUS_SLACK_USER` | Tu ID de usuario de Slack, que va como requester | `U0123456789` |
| `GH_PR_STATUS_REVIEWERS` | Los reviewers del formulario, como `Nombre:IDdeSlack` o `Nombre:IDdeSlack:loginDeGitHub` separados por coma. Con el login, el pedido también lo asigna como reviewer en GitHub | `Ana:U01:ana-gh,Beto:U02` |
| `GH_PR_STATUS_SLACK_TOKEN` | Token de usuario de Slack (`xoxp-…`) con `channels:history` y `groups:history`, para ubicar el pedido de review y contar sus respuestas, y `canvases:write` para el canvas | `xoxp-…` |
| `GH_PR_STATUS_REVIEW_CHANNELS` | Los canales del formulario, igual; el primero queda preseleccionado | `team-prs:C0123456789` |
| `GH_PR_STATUS_SLACK_APP_TOKEN` | Token de nivel de app (`xapp-…`, scope `connections:write`) de una app de Slack con Socket Mode, para escuchar en vivo los canales de review (ver [Revisiones](#revisiones)) | `xapp-…` |
| `GH_PR_STATUS_SLACK_BOT_TOKEN` | Token del bot de esa app (`xoxb-…`) con `channels:history`, `channels:read` y `users:read`, para leer el historial de los canales de review | `xoxb-…` |
| `GH_PR_STATUS_SLACK_TEAM` | ID del workspace de Slack (`T…`, aparece en `app.slack.com/client/<id>/…`). Con él el canal se abre directo en la app de Slack; sin él pasa por el navegador | `T0123456789` |

Los proyectos de GCP solo sirven para saber en qué ambiente falló un deploy cuando el
mensaje de error no lo dice de otra forma; puedes omitirlos.

### 3. Instalar como app de macOS

```sh
git clone https://github.com/patriciogutierrez/gh-pr-status.git
cd gh-pr-status
scripts/bundle.sh --install   # compila en release y deja "PR Manager.app" en ~/Applications
```

Ábrela desde Spotlight, Finder o el Dock. La primera compilación de GPUI demora varios
minutos.

Los ajustes no van dentro de la app: reinstalarla no los toca, y cambiarlos no pide
recompilar.

El script también firma la app ad-hoc, suficiente para una app compilada y usada en el
mismo Mac. Con `--install` la app se mueve a `~/Applications`, así Spotlight encuentra una sola
copia; sin `--install` queda en `target/release/bundle/`. El ícono sale de `assets/AppIcon.icns`,
y el script mete dentro de la app una copia de `terminal-notifier` con ese ícono, para que las
notificaciones lo muestren (macOS dibuja siempre el ícono de la app que notifica);
`scripts/icon.sh` lo regenera a partir del dibujo en `scripts/icon.swift`.

### 4. Permitir las notificaciones

La primera notificación hace que macOS pida permiso. Si no aparecen, actívalas en
Configuración del Sistema → Notificaciones, para `terminal-notifier` (o para Script Editor
si no lo instalaste).

### Desde la terminal

```sh
cargo run
```

Así la app sí hereda las variables del shell. El clic en una notificación de un PR lo abre en el
navegador, y el de un agente no hace nada, para no lanzar la copia instalada.

## Qué muestra

- **Mis PRs** agrupa tus PRs abiertos según de quién depende el siguiente paso:
  - **Necesitan tu atención:** CI rojo, cambios pedidos, conflictos o un deploy que falló.
  - **Listos para merge:** aprobado, CI verde y sin conflictos.
  - **Esperando CI o review:** CI corriendo, falta review, o GitHub todavía no calcula si hay conflictos.
  - **Borradores.**
- **Mergeadas** lista tus PRs mergeados agrupados por día (Hoy, Ayer, «martes 13 oct»…), con
  la hora del merge. El registro parte el lunes de la semana pasada y se guarda en
  `~/Library/Application Support/PR Manager/merged.sqlite`: cada 5 minutos la app solo pide
  a GitHub lo mergeado desde la última sincronización (normalmente, hoy). Si la búsqueda de
  GitHub devuelve menos resultados de los que cuenta, guarda los que llegaron y vuelve a pedir
  los mismos días en la siguiente. Muestra los últimos 60 días; los anteriores quedan en el
  archivo. Borrarlo reinicia el registro.
- **Cuenta**, arriba a la izquierda: elige tu usuario o una organización (por ejemplo,
  `Toku-IA`) para ver solo sus PRs, en las dos pestañas y en los grupos. Un grupo con PRs de
  varias cuentas sigue apareciendo, con solo los de la cuenta elegida; uno cuyos PRs son todos
  de otra cuenta se oculta. «Todas las cuentas», con la que parte la app, quita el filtro.
- **Grupos**, en la barra izquierda, para ordenar los PRs cuando son muchos. Arrastra una fila
  (abierta o mergeada) a un grupo para moverla ahí, a «Sin grupo» para sacarla, o a
  «+ Nuevo grupo» para crear uno con ella adentro. Al elegir un grupo, las dos pestañas
  muestran solo sus PRs. Clic derecho sobre un grupo para renombrarlo o eliminarlo
  (sus PRs vuelven a «Sin grupo»). Un PR está en un solo grupo y se recuerda por su URL, así
  que sigue ahí después de mergearse. Arrastra la línea entre la barra y los PRs para
  cambiar su ancho, que se recuerda al reiniciar. Se guardan en
  `~/Library/Application Support/PR Manager/groups.sqlite`. El nombre se escribe sin un
  campo de texto nativo: los acentos con tecla muerta (´ + a) no se componen.
- **Subgrupos**, un nivel bajo cada grupo: clic derecho sobre el grupo → «Nuevo subgrupo».
  Al elegir el grupo ves sus PRs y los de todos sus subgrupos; al elegir un subgrupo, solo los
  suyos. La flecha ▸/▾ a la izquierda de un grupo pliega sus subgrupos, y queda así al
  reiniciar; un grupo plegado se marca como elegido cuando uno de sus subgrupos lo está.
  Eliminar un grupo elimina también sus subgrupos. En «Mis PRs», un grupo con
  subgrupos se ve como tablero: una columna por subgrupo (y «Sin subgrupo» primero, si el
  grupo tiene PRs propios) con tarjetas compactas ordenadas por estado. Arrastra una tarjeta a
  otra columna para cambiarla de subgrupo. Las columnas se desplazan hacia el lado con el
  trackpad o con shift+rueda, arrastrando el espacio vacío del tablero (el cursor es una mano
  abierta, que se cierra al tomar), y con la barra que
  aparece abajo al pasar el mouse, cuyo pulgar se puede arrastrar.
- **Un agente por grupo**, en un panel bajo los PRs, al lado de la barra lateral, que conserva todo el alto. Con un grupo elegido, el
  botón **Agentes** al pie de la barra lateral (o clic derecho → «Abrir agente») abre una terminal con
  `claude --add-dir ~/code` en la carpeta del grupo, para conversar qué hay que hacer y en qué
  repos; vuelve a la conversación anterior del grupo si la hay (`--resume`). Si el grupo nunca tuvo un
  agente, primero pregunta si es **Local** o **Remoto**. El mismo botón
  lo oculta o lo vuelve a mostrar, y dice cuántos agentes del grupo corren, y las sesiones siguen corriendo hasta cerrar la app. Un grupo
  puede tener **varios agentes a la vez**: con uno corriendo, «+ Agente» en el panel (o clic
  derecho → «Nuevo agente») abre otra pestaña («Agente 2 · …») en la misma carpeta, con una
  conversación nueva. «Pedir al agente» le escribe al agente que tienes a la vista, o si no al
  primero que esté corriendo. «+ Agente ▾» pregunta si el agente es **Local** o **Remoto**; el
  remoto corre con `claude --remote-control "<Agente N · grupo>"`, así aparece con ese nombre en
  la app de Claude del celular sin escribir `/rc`, y su pestaña dice «remoto». El clic derecho
  del grupo ofrece lo mismo («Nuevo agente» y «Nuevo agente remoto»).
- **Ver diff**, en el clic derecho de un PR o en las filas de Revisiones, abre el diff en una
  ventana aparte, una pestaña por PR si el pedido trae varios: los archivos a la izquierda con
  sus +/−, y a la derecha el diff unificado con números de línea, cada archivo plegable. Solo
  dibuja lo que se ve, así un PR grande no la traba; `j` y `k` pasan de archivo y escape la
  cierra. En un pedido que espera tu respuesta trae «Aprobar» (`gh pr review --approve`), en un
  PR tuyo «Solicitar review», y siempre «Abrir en GitHub». Lo lee con `gh`, con tu sesión.
- **La app abre donde la dejaste**: recuerda el tamaño de la ventana (abre centrada), el grupo elegido, la pestaña (Mis PRs,
  Mergeadas o una lista de Revisiones), si el panel estaba abierto y los agentes de cada grupo.
  Cada agente corre una conversación con ID propio (`--session-id`), y al abrir la app vuelve a
  ella con `--resume`, uno tras otro, en el mismo orden de pestañas y con la pestaña que cada
  grupo mostraba. Los remotos vuelven con Remote Control. Lo guarda cada 5 segundos si algo
  cambió y al salir, en `groups.sqlite`.
- **Agente de control, para manejar la app desde el celular**: menú PR Manager → «Abrir agente
  de control» abre una sesión de Claude Code con Remote Control («Control · PR Manager») en
  `~/orca/control`. Desde la app de Claude del celular le preguntas cómo van tus PRs o le pides
  abrir un agente en un grupo o pasarle un PR a su agente. La app le deja al día
  `~/Library/Application Support/PR Manager/estado.json` (grupos, agentes, PRs y su siguiente
  acción) y él actúa abriendo links que la app atiende:
  `prmanager://nuevo-agente?grupo=<id>&remoto=1`, `prmanager://pedir?pr=<url>` y
  `prmanager://solicitar-review?pr=<url>` (ver «Solicitar review»). Los agentes que
  abre así no cambian lo que muestra la ventana del Mac.
- **Canvas de Slack**: con un token de usuario en Ajustes que tenga `canvases:write`, la app
  crea un canvas «PR Manager» con cada grupo, sus agentes y sus PRs (link, siguiente acción y
  un emoji de estado) y lo reescribe cuando algo cambia, como mucho cada 15 segundos. Editarlo
  no notifica. Menú PR Manager → «Abrir canvas en Slack» lo abre (pide el ID del workspace en
  Ajustes); desde el celular, búscalo como «PR Manager» o fíjalo en tu DM. Si lo borras, la
  app crea otro. Si Slack lo rechaza, la app lo dice y reintenta en 10 minutos.
- **Worktrees sin Orca**: «Terminal» en el menú de un PR abre una shell en el worktree de su
  rama. Si no hay uno, lo crea en `~/orca/workspaces/<repo>/<rama>` desde el repo de `~/code`, y
  Orca lo muestra cuando lo abras. Cada terminal es
  una pestaña del panel, con × para cerrarla; arrástrala sobre otra para dejarla en su lugar
  (el orden dura hasta que cierres la app). El panel lista las de lo elegido en la barra
  lateral: un grupo, su agente y las de sus PRs; «Sin grupo», las de PRs sin grupo; «Todos»,
  todas. En un grupo sin agente, «+ Agente» lo abre; con uno, suma otro. En la barra lateral, un punto junto al
  contador resume los Claude del grupo: amarillo si alguno trabaja, verde si esperan tu
  respuesta y gris si terminaron. Su altura se ajusta arrastrando el borde de arriba y se
  recuerda. La terminal funciona como las de
  macOS: cmd-C copia lo seleccionado con el mouse (doble clic, una palabra; triple, la línea),
  cmd-V pega (sin texto en el portapapeles, Claude Code pega la imagen), cmd-clic abre un link,
  la rueda recorre el historial, shift-enter u option-enter hace un salto de línea y
  option-flechas mueven por palabra. Si el programa pide el mouse, como los botones
  «Mantener caliente» y «Ocultar» de Claude Code, los clics y la rueda van a él; con shift u
  option se sigue seleccionando, y option-rueda recorre el historial. La primera vez crea la carpeta del grupo en
  `~/orca/groups/<grupo>/`, un repo git con un `CLAUDE.md` que le explica al agente cómo
  trabajar. El agente crea con git un worktree por repo y marca su rama con el grupo
  (`git config branch.<rama>.prmanagergroup <id>`); los PRs que salgan de esas ramas entran
  solos al grupo, sin que Orca tenga que estar abierto. Si sacas uno a mano, no vuelve a entrar.
  Los worktrees que el agente creó antes con [Orca](https://github.com/stablyai/orca)
  (`--comment gh-pr-status:group=<id>`) reciben esa marca la próxima vez que la app recarga con
  Orca abierto, y el `CLAUDE.md` de cada grupo se actualiza solo al abrir su agente. Los
  subgrupos comparten el agente de su grupo: la app mantiene en la carpeta del grupo un
  `subgrupos.md` con el número de cada uno, y el agente marca cada rama con el subgrupo al que
  pertenece, así sus PRs caen ahí. Los repos se buscan en `~/code`, o en la
  carpeta de repos de Ajustes. La primera vez, Claude Code pregunta si confías en la carpeta
  del grupo. Al eliminar un grupo se cierran sus agentes y terminales (si Claude está
  trabajando, la app pregunta antes) y su carpeta queda en disco. Su número no se vuelve a usar.
- Cada fila lleva en color su **siguiente acción**: lo primero que la traba (deploy fallido,
  conflictos, CI roja, cambios pedidos), si no lo que espera (CI, review de alguien, GitHub) y
  si no «Mergear». Es el único rótulo con color de la fila. Cuando es algo que un agente puede
  hacer, el menú del PR ofrece **Pedir al agente**: abre el agente del grupo del PR y le
  escribe la tarea con el PR, la rama, los checks fallidos y sus logs, y cómo ubicar o crear el
  worktree. El PR tiene que estar en un grupo; si el agente recién abrió y pregunta si confías
  en la carpeta, hay que responderle en su panel y pedir de nuevo.
- **Hilos de review sin resolver**: la fila dice «▸ N hilos sin resolver» y al desplegarlos
  muestra quién los abrió, en qué archivo y línea, y el comienzo del comentario (sin la
  metadata de los bots); el clic abre el hilo en GitHub. Con hilos abiertos, la siguiente acción
  pasa a «Responder N hilos de review» y «Pedir al agente» le manda cada hilo con su link.
  Solo cuentan los hilos sobre código vigente (GitHub marca los demás como desactualizados).
- **Stacks**: si la base de un PR es la rama de otro PR tuyo abierto, el stack se dibuja
  junto, en la lista y en el tablero: bajo la rama en que termina (`master`), de la base hacia
  arriba, con un riel a la izquierda que une los puntos y una flecha en cada uno que apunta al
  PR en que se mergea. Va entero en la sección de su base, el único que se puede mergear; los de
  encima dicen «Espera a #7684». Cuando GitHub re-apunta un PR a otra base (al mergearse el de
  abajo), llega una notificación: es el momento de sacarlo de borrador.
- **Gemelas [MASTER]/[DEV]**: un PR con el mismo título bajo el otro prefijo, en el mismo
  repo, aparece en la fila como «Gemela [DEV] #N» con su CI y review. Solo entre PRs abiertos:
  una gemela cerrada sin mergear no se ve.
  Su menú (clic derecho) agrega «Copiar URL gemela» y «Copiar ambas URLs», una por línea.
- Cada fila es el título del PR tras un punto con el color de su CI (verde, rojo, amarillo si
  corre, gris sin checks), que lleva un ✓ verde en la esquina cuando está aprobado y el anillo
  teal cuando el review se pidió en Slack. Debajo va la acción
  seguida de una línea gris corta: repo y número, si es borrador, si el CI está corriendo, si
  está aprobado, los comentarios y hace cuánto se actualizó. Lo demás lo dice la acción: el
  check que falla, los conflictos y a quién se espera (solo personas; los equipos que GitHub
  pide por CODEOWNERS se resumen en «Esperando review del equipo»). La rama se copia desde el
  menú del PR, y los logs de los checks también están ahí.
- Si configuraste el bot, debajo de cada PR tuyo está su **último pipeline**: estado
  (desplegando, desplegado, falló, sin avances), la etapa actual o el primer error, y hace
  cuánto escribió el bot. **Clic en el pipeline** lo despliega: últimas 8 etapas con su
  hora, todos los errores (servicio y causa) y un botón para abrir el comentario.
- **Clic en el título** abre el PR en el navegador.
- **El menú del PR**, con el «⋯» que aparece al pasar el mouse o con clic derecho, reúne sus
  acciones, en este orden: copiar la URL, copiar la rama, abrir una terminal en su worktree, ver el
  pedido en Slack («Slack»), deploy, solicitar review,
  marcar un borrador listo para review (`gh pr ready`), pedir al agente (salvo cuando lo que
  falta es responder hilos de review), y ver los logs de cada check fallido (menos docs-check).
  Para sacarlo de un grupo, arrástralo a «Sin grupo».
- **Solicitar review** abre un formulario en una ventana aparte: reviewer (de la lista de
  `GH_PR_STATUS_REVIEWERS`; al abrir la lista se puede escribir para filtrarla, sin importar
  mayúsculas ni tildes, y enter elige la primera coincidencia), urgencia (highest, high,
  medium, low), canal, comentario, y el
  link del PR ya puesto. «Enviar» (o cmd+enter; enter hace un salto de línea en el comentario) hace un `POST` al webhook del workflow de
  review del equipo, que publica el pedido con su botón «aprobar»; tú vas como requester. La
  fila dice «review pedido hace N» hasta que el PR quede aprobado, su punto de estado lleva un
  anillo teal (que se queda después de la aprobación), y el menú deja de ofrecer
  el pedido; se recuerda en `reviews.sqlite`, junto a los otros archivos locales.
  Un agente lo abre ya lleno con
  `open 'prmanager://solicitar-review?pr=<url>&reviewer=<nombre, ID o login>&canal=<nombre o ID>&urgencia=<low…highest>&comentario=<texto>'`
  (valores con percent-encoding; todos menos `pr` son opcionales). Tú lo revisas y lo envías,
  así queda registrado igual que uno pedido a mano. El `CLAUDE.md` de cada grupo y el del agente
  de control traen esta instrucción. Con
  `GH_PR_STATUS_SLACK_TOKEN` (un token de usuario con `channels:history` y `groups:history`),
  la app busca unos segundos después el mensaje que publicó el workflow, y desde ahí «Ver
  pedido en Slack» abre el hilo exacto, la fila suma «N respuestas en Slack» y cada respuesta
  nueva llega como notificación de macOS. Sin token, «Slack» abre el canal. Necesita `GH_PR_STATUS_REVIEW_WEBHOOK`, `GH_PR_STATUS_SLACK_USER`,
  `GH_PR_STATUS_REVIEWERS` y `GH_PR_STATUS_REVIEW_CHANNELS`; sin ellas, y con
  `GH_PR_STATUS_SLACK_CHANNEL`, el menú vuelve a copiar el link y abrir el canal. El
  comentario es un campo de texto de verdad: cursor, selección con shift+flechas, cmd+flechas
  para ir a los extremos, cmd+delete borra hasta el inicio, copiar y pegar, y los acentos se
  componen.
- **Deploy** comenta `/deploy` en el PR, como tu usuario de `gh`, para iniciar el
  pipeline. Antes pregunta en el diálogo del sistema (enter confirma, escape cancela), y no
  aparece en borradores ni mientras hay un deploy en curso.
- El ícono del Dock lleva un **badge** con cuántos de tus PRs están listos para merge
  (aprobados, CI verde y sin conflictos); sin ninguno, no muestra nada.
- Las listas se recargan solas cada minuto; mientras alguno de tus PRs está desplegando,
  "Mis PRs" se recarga cada 20 s.

| Tecla | Qué hace |
| --- | --- |
| `cmd-r` | actualiza |
| `cmd-1` | pestaña Mis PRs |
| `cmd-2` | pestaña Mergeadas |
| `cmd-q` | sale |

### Revisiones

La sección **Revisiones**, arriba en la barra lateral, cuenta los pedidos de review de Slack y
los muestra en la ventana principal al elegirlos:

- **Esperan mi respuesta**, con el número en azul cuando hay alguno, y **Enviadas sin
  aprobar**: la urgencia, quién, hace cuánto, el comentario y un botón por PR. Clic en la fila
  abre el mensaje en Slack, donde está el botón «Aprobar».
- **Aprobadas**: todas las aprobadas, por día y hora de aprobación, como Mergeadas.
- **Descartadas**: el mensaje de Slack solo trae «Aprobar», así que un pedido que no vas a
  aprobar se saca de «Esperan mi respuesta» con su botón **Descartar**. Queda en esta lista,
  que aparece solo cuando tiene alguno, y **Restaurar** lo devuelve. Es solo de la app: Slack
  no se entera. Si igual alguien lo aprueba, pasa a Aprobadas.

Mientras se ve una lista, las pestañas de PRs se esconden; elegir un grupo, o cmd-1 y cmd-2, vuelve a los PRs. Junto al título de la lista se ve si
la conexión con Slack está en vivo.

La app lee los mensajes que publican los workflows «Solicitar Review» v2 y v3 en los canales de
`GH_PR_STATUS_REVIEW_CHANNELS`, y da por aprobado un pedido cuando el mensaje dice
«X clicked *Aprobar*». Guarda solo los pedidos en que eres el requester o el reviewer
(`GH_PR_STATUS_SLACK_USER`), en `reviews.sqlite`.

Necesita una app de Slack propia con Socket Mode, invitada a cada canal con `/invite`, y sus
dos tokens en Ajustes (`GH_PR_STATUS_SLACK_APP_TOKEN` y `GH_PR_STATUS_SLACK_BOT_TOKEN`). Con
Socket Mode la app abre la conexión hacia Slack, así que no hace falta un servidor ni una URL
pública. Al abrirse, y cada vez que se reconecta, se pone al día con el historial: la primera
vez lee 7 días, y después desde el último mensaje visto o desde el pedido pendiente más antiguo,
porque su «Aprobar» pudo llegar con la app cerrada. La ventana dice si está en vivo, si se
está poniendo al día o qué falló, y nombra los canales donde falta invitar a la app.

### Notificaciones

Solo avisan los cambios que ocurren con la app abierta: la primera carga marca el punto
de partida, así que abrir la app no repite corridas ni aprobaciones viejas. Avisan:

- cuando un PR tuyo pasa a "Aprobado" (si el repo exige varias aprobaciones, cuando se
  cumplen todas);
- con el bot configurado, cada hito de un pipeline, una vez: `✓ Pre-prod listo`,
  `✓ Desplegado en prod` (o en development), `✗ Deploy falló en pre-prod`/`prod`,
  `🐦 Canary activo en prod` y `✗ Pipeline detenido` (por ejemplo, faltan approves).

Con `terminal-notifier` el clic lleva a lo que avisa: «Claude espera tu respuesta» abre el
grupo y la pestaña de ese agente; un aviso de un PR abre su grupo en «Mis PRs»; una respuesta
en Slack abre el mensaje en Slack. Lo hace con links `prmanager://agente?sesion=<id>` y
`prmanager://pr?url=<url>`, que la app atiende. Sin él se usan notificaciones de
`osascript`, que macOS atribuye a Script Editor: el clic abre Script Editor y no hay forma
de cambiarlo.

## El pipeline

La app entiende un formato de comentario concreto: el bot deja **un comentario por corrida
y lo va editando**. El comentario empieza con un encabezado que dice `Iniciando pipeline`,
y cada etapa agrega un encabezado `## <emoji> <etapa>` seguido de
`> 2026-10-05 14:58:26 GMT-03` y un cuerpo corto. La app toma el comentario de corrida
editado más recientemente entre los últimos 10 del PR, e ignora los otros comentarios del bot.

Una corrida normal despliega **pre-prod y después prod**; cada ambiente toma tráfico, corre
los sintéticos y cierra con `🌟 CD: OK!`. La corrida termina con
`🌟 CD: 🚀 El despliegue fue aplicado correctamente`. Cada etapa se asigna a su ambiente:

- por su título (`Info pre-prod: …`, `El ambiente prod ya recibe tráfico`, `Logs de prod`);
- si es una falla, por su cuerpo: `🌎 Ambiente: development` o el proyecto de GCP en el link
  a los logs (las variables `GH_PR_STATUS_GCP_*`);
- si no dice nada, por el ambiente que acaba de empezar a recibir tráfico.

| Estado | Cuándo |
| --- | --- |
| ✗ Deploy falló | hay un error (`🚨`, `❌`, `Error`, `Falló`) que la corrida no superó. Un `🔒 Bloqueo activo` que se libera y sigue no cuenta |
| ✓ Desplegado | aparece el cierre: despliegue o hotfix aplicado, pipeline a development terminado, canary activo, o "solo hay cambios en archivos ignorados" |
| ● Desplegando | ninguna de las anteriores y el bot escribió hace menos de 30 min |
| ◌ Sin avances | ninguna de las anteriores y el bot lleva más de 30 min sin escribir |

Si tu bot usa otro formato, el parser está en `src/pipeline.rs`.

## Cuánto cuesta el polling

Cada recarga de tus PRs es una llamada GraphQL de 2 puntos (pide los últimos comentarios),
de un presupuesto de 5.000 puntos por hora que comparten todas tus herramientas que usan `gh`. La de mergeadas cuesta 1 punto cada 5
minutos (~12 por hora).

| Situación | Puntos por hora | % del límite |
| --- | --- | --- |
| Sin despliegues (todo cada 60 s) | ~130 | ~3 % |
| Con un despliegue en curso ("Mis PRs" cada 20 s) | ~370 | ~7 % |

El estado de review sale de `reviewDecision`, que solo existe cuando el branch protection
exige reviews; si no, la app usa la última review de cada revisor.

## Problemas comunes

| Síntoma | Causa |
| --- | --- |
| "gh: command not found" o error de autenticación | Falta `brew install gh` o `gh auth login`. La app busca `gh` en el `PATH` y en `/opt/homebrew/bin` y `/usr/local/bin` |
| No aparecen pipelines | Falta el «Bot de pipelines» en Ajustes |
| El clic en la notificación abre Script Editor | Falta `brew install terminal-notifier` |
| Error de compilación sobre `metal` | Falta Xcode completo o `xcode-select` apunta a Command Line Tools |

## Desarrollo

```sh
cargo test                          # el test que va a GitHub se salta solo
GH_PR_STATUS_LIVE=1 cargo test      # ese test sí hace la búsqueda real
cargo clippy --all-targets
```

| Archivo | Contenido |
| --- | --- |
| `src/main.rs` | La vista `Root`: encabezado, contadores, secciones, filas y recarga periódica |
| `src/github.rs` | La consulta GraphQL vía `gh`, el parseo de la respuesta y las fechas |
| `src/pipeline.rs` | La configuración del bot y el parseo de sus comentarios: etapas, horas, errores y estado |
| `src/folders.rs` | Los grupos de PRs y a cuál pertenece cada uno, en SQLite |
| `src/control.rs` | El agente de control: su carpeta, su `CLAUDE.md`, `estado.json` y los links `prmanager://` |
| `src/canvas.rs` | El canvas de Slack: el markdown de lo que muestra la app y cómo se crea o reescribe |
| `src/agent.rs` | La carpeta, el `CLAUDE.md` y el comando del agente de cada grupo, y lo que se le pide |
| `src/worktree.rs` | Los worktrees de los repos de `~/code`: listarlos, crearlos, borrarlos y su grupo |
| `src/terminal.rs` | La terminal del panel del agente: la pseudoterminal, el emulador de Alacritty, el dibujo y el teclado |
| `src/db.rs` | Dónde se abren los archivos SQLite locales |
| `src/merged.rs` | Los PRs mergeados: la búsqueda en GitHub, el registro en SQLite y los días en hora local |
| `src/notify.rs` | Detecta hitos de deploy y PRs aprobados, y manda la notificación de macOS |
| `src/tool.rs` | Encuentra `gh` y los notificadores aunque la app no herede el `PATH` del shell |
| `src/review.rs` | El pedido de review por el webhook del workflow de Slack y su configuración |
| `src/review_view.rs` | La ventana del formulario de review |
| `src/text_input.rs` | El campo de texto con cursor, selección e IME, adaptado del ejemplo de GPUI |
| `src/slack_reviews.rs` | Los pedidos de «Solicitar Review» v2 y v3: leerlos del texto, su «Aprobar», guardarlos y ponerse al día con el historial |
| `src/slack_socket.rs` | El hilo que escucha los canales de review por Socket Mode y se reconecta |
| `src/reviews_view.rs` | Las listas de Revisiones: esperan mi respuesta, enviadas y aprobadas |
| `src/slack.rs` | Lectura de Slack con el token de usuario: el mensaje del pedido y sus respuestas |
| `src/diff.rs` | El diff de un PR por archivo, leído con `gh`, y aprobarlo |
| `src/diff_view.rs` | La ventana del diff |
| `src/stack.rs` | Stacks de PRs (base sobre la rama de otro) y gemelas [MASTER]/[DEV] |
| `src/status.rs` | En qué grupo cae un PR, sus badges y el "hace N min" |
| `src/ui.rs` | Botones, pestañas, el pill de la acción y los badges del pipeline |
| `src/theme.rs` | Colores (Grafito: gris neutro con un acento azul) |
| `scripts/bundle.sh` | Compila en release y arma el `.app` |

## Licencia

[MIT](LICENSE)
