// Curated per-release notes for the What's New dialog, shown once after the
// app first launches on a new version.
//
// Release checklist: add an entry at the TOP for every release, before
// bumping package.json. Keep items user-facing — what someone would notice
// or should try, not internals. `en` is required; other locales are optional
// and fall back to English.
import { compareVersions } from './version.js';

/** The release notes, newest first: [{ version, items: { en: [string], es?, 'zh-CN'?, ja? } }]. */
export const WHATS_NEW = [
  {
    version: '0.10.2',
    items: {
      en: [
        'Changed: new installs now default to Local / Self-Hosted instead of prompting for a cloud API key at startup, and the Welcome dialog puts local and self-hosted servers first — with OpenRouter recommended when choosing a cloud API provider.',
      ],
      es: [
        'Cambio: las instalaciones nuevas ahora usan Local / Self-Hosted por defecto en lugar de pedir una clave API en la nube al arrancar, y el diálogo de bienvenida sitúa primero los servidores locales y autoalojados — recomendando OpenRouter al elegir un proveedor de API en la nube.',
      ],
      'zh-CN': [
        '变更：全新安装现在默认使用 Local / Self-Hosted，启动时不再提示填写云端 API 密钥；欢迎向导也将本地与自托管服务器放在首位，并在选择云端 API 提供商时推荐 OpenRouter。',
      ],
      ja: [
        '変更：新規インストール時の既定プロバイダーを Local / Self-Hosted に変更し、起動時にクラウドAPIキーの入力を求めなくなりました。ようこそダイアログでもローカルおよびセルフホストサーバーを先頭に配置し、クラウドAPIプロバイダーを選ぶ場合は OpenRouter をおすすめとして案内します。',
      ],
    },
  },
  {
    version: '0.10.1',
    items: {
      en: [
        'New: Local / Self-Hosted provider (Settings → API and first-run setup). Connect directly to Ollama, LM Studio, llama.cpp, vLLM, or any OpenAI-compatible server with one-click address presets, live model discovery, and an optional API key for authenticated servers.',
        'Fixed: conversations with generated images continue cleanly on later turns across Claude, OpenAI, NanoGPT, and Gemini; Memory updates immediately when earlier messages are edited or deleted and indexes UTF-16 documents; stopping a command-line agent terminates all of its child processes.',
        'Fixed: failed regenerations keep a message’s attachments and cost info; deleting or rewinding messages preserves conversation summaries; pending writes are saved before installing an update; clipboard copies persist reliably on Linux.',
      ],
      es: [
        'Nuevo: proveedor Local / Self-Hosted (Ajustes → API y configuración inicial). Conéctate directamente a Ollama, LM Studio, llama.cpp, vLLM o cualquier servidor compatible con OpenAI con direcciones predefinidas en un clic, detección de modelos en vivo y clave API opcional para servidores con autenticación.',
        'Corregido: las conversaciones con imágenes generadas continúan sin errores en turnos posteriores con Claude, OpenAI, NanoGPT y Gemini; Memoria se actualiza al instante al editar o eliminar mensajes anteriores e indexa documentos UTF-16; detener un agente de línea de comandos finaliza todos sus procesos hijos.',
        'Corregido: una regeneración fallida conserva los adjuntos y el coste del mensaje; eliminar o rebobinar mensajes mantiene válidos los resúmenes de conversación; los cambios pendientes se guardan antes de instalar una actualización; el texto copiado al portapapeles se mantiene de forma fiable en Linux.',
      ],
      'zh-CN': [
        '新增：Local / Self-Hosted 提供商（设置 → API 与首次启动引导）。可直接连接 Ollama、LM Studio、llama.cpp、vLLM 或任何兼容 OpenAI 的服务器，内置一键地址预设、实时模型发现，并支持为需要认证的服务器填写可选 API 密钥。',
        '修复：包含生成图像的对话在后续轮次中可正常继续用于 Claude、OpenAI、NanoGPT 和 Gemini；编辑或删除早期消息后记忆索引会立即更新，并支持 UTF-16 文档；停止命令行代理时会一并终止其所有子进程。',
        '修复：重新生成失败时保留消息的附件和费用信息；删除或回退消息时保持对话摘要有效；安装更新前会先保存待写入的数据；Linux 上复制到剪贴板的内容能够可靠保留。',
      ],
      ja: [
        '新機能：Local / Self-Hosted プロバイダー（設定 → API および初回セットアップ）。ワンクリックのアドレスプリセット、モデルの自動検出、認証付きサーバー向けの任意APIキーに対応し、Ollama、LM Studio、llama.cpp、vLLM、その他のOpenAI互換サーバーへ直接接続できます。',
        '修正：生成画像を含む会話でも Claude、OpenAI、NanoGPT、Gemini で以降のターンを問題なく続けられるようになりました。以前のメッセージを編集・削除するとメモリが即座に更新され、UTF-16 文書のインデックスにも対応しました。コマンドラインエージェントの停止時に子プロセスもすべて終了します。',
        '修正：再生成に失敗してもメッセージの添付ファイルとコスト情報が保持されます。メッセージの削除や巻き戻し後も会話の要約が正しく維持され、アップデート適用前には未保存の書き込みが完了します。Linux でクリップボードにコピーした内容が確実に保持されるようになりました。',
      ],
    },
  },
  {
    version: '0.10.0',
    items: {
      en: [
        'Changed: OpenChat is rebuilt on a lighter foundation, and is far smaller on macOS and Windows. Your data folder, conversations and API keys carry over as they are.',
        'Changed: OpenChat is now a chat app with one assistant. Characters, personas and world lore are no longer part of it; their files stay untouched in your data folder.',
        'New: Memory (Settings → Memory, off by default). The app recalls passages from earlier conversations and from a library of your text documents, and each reply lists what it was given. Recalled passages are sent to the provider with your message.',
        'New: command-line agents (Settings → Developer). Claude Code or Codex CLI, installed and signed in on your computer, can answer in place of an API provider.',
        'New look: one set of line icons, your messages in a bubble on the right, replies as plain text across the reading column, a message’s actions under it on hover, and a new app icon.',
        'New: every button says what it does when the pointer rests on it. Attached PDFs are sent as files to OpenRouter, OpenAI, Claude and Gemini. Requests follow the system proxy settings.',
        'Fixed: numbered lists keep their numbers across blank lines and code blocks; Continue works with models that take no prefill; a conversation that cannot be read no longer keeps the app from starting; a blocked or empty reply says so instead of leaving a blank message.',
      ],
      es: [
        'Cambio: OpenChat se ha reconstruido sobre una base más ligera, y ocupa mucho menos en macOS y Windows. Tu carpeta de datos, tus conversaciones y tus claves API siguen como estaban.',
        'Cambio: OpenChat es ahora una app de chat con un solo asistente. Los personajes, las personas y el lore de mundos ya no forman parte de ella; sus archivos quedan intactos en tu carpeta de datos.',
        'Nuevo: Memoria (Ajustes → Memoria, desactivada por defecto). La app recupera pasajes de conversaciones anteriores y de una biblioteca de tus documentos de texto, y cada respuesta indica lo que recibió. Los pasajes recuperados se envían al proveedor junto con tu mensaje.',
        'Nuevo: agentes de línea de comandos (Ajustes → Desarrollador). Claude Code o Codex CLI, instalados y con la sesión iniciada en tu equipo, pueden responder en lugar de un proveedor de API.',
        'Nuevo aspecto: un único juego de iconos de línea, tus mensajes en una burbuja a la derecha, las respuestas como texto sin recuadro en la columna de lectura, las acciones de un mensaje debajo de él al pasar el puntero, y un nuevo icono de la app.',
        'Nuevo: cada botón dice lo que hace cuando el puntero se detiene sobre él. Los PDF adjuntos se envían como archivos a OpenRouter, OpenAI, Claude y Gemini. Las peticiones siguen la configuración de proxy del sistema.',
        'Corregido: las listas numeradas conservan su numeración tras líneas en blanco y bloques de código; Continuar funciona con los modelos que no admiten prefill; una conversación que no se puede leer ya no impide que la app arranque; una respuesta bloqueada o vacía lo indica en lugar de dejar un mensaje en blanco.',
      ],
      'zh-CN': [
        '变更：OpenChat 在更轻量的基础上重新构建，在 macOS 和 Windows 上体积小了很多。数据文件夹、对话和 API 密钥原样保留。',
        '变更：OpenChat 现在是只有一个助手的聊天应用。角色、用户角色和世界书不再是它的一部分；它们的文件仍原封不动地留在数据文件夹中。',
        '新增：记忆（设置 → 记忆，默认关闭）。应用会从以前的对话和你的文本文档库中找出相关段落，每条回复都会列出它收到的内容。找到的段落会随消息一起发送给提供商。',
        '新增：命令行代理（设置 → 开发者）。已在你的电脑上安装并登录的 Claude Code 或 Codex CLI 可以代替 API 提供商来回答。',
        '新外观：一套统一的线条图标，你的消息显示在右侧的气泡中，回复以纯文本形式排在阅读栏内，指针悬停时消息的操作显示在其下方，还有新的应用图标。',
        '新增：指针停在任何按钮上时都会显示它的用途。附加的 PDF 会作为文件发送给 OpenRouter、OpenAI、Claude 和 Gemini。请求遵循系统代理设置。',
        '修复：编号列表在空行和代码块之后保持编号；「继续」可用于不接受预填的模型；无法读取的对话不再妨碍应用启动；被拦截或为空的回复会明确说明，而不是留下一条空白消息。',
      ],
      ja: [
        '変更：OpenChat をより軽い土台の上に作り直しました。macOS と Windows ではサイズが大幅に小さくなっています。データフォルダ、会話、API キーはそのまま引き継がれます。',
        '変更：OpenChat はアシスタント 1 つのチャットアプリになりました。キャラクター、ペルソナ、ワールドロアは含まれなくなりましたが、それらのファイルはデータフォルダにそのまま残ります。',
        '新機能：メモリ（設定 → メモリ、既定ではオフ）。以前の会話とテキスト文書のライブラリから関連する箇所を探し出し、各返信には渡された内容が一覧表示されます。見つかった箇所はメッセージと一緒にプロバイダーへ送信されます。',
        '新機能：コマンドラインエージェント（設定 → 開発者）。お使いのコンピューターにインストールしてサインイン済みの Claude Code または Codex CLI が、API プロバイダーの代わりに回答できます。',
        '新しい外観：統一された線のアイコン、右側の吹き出しに表示される自分のメッセージ、読みやすい幅に並ぶ枠なしの返信、ポインターを重ねるとメッセージの下に現れる操作ボタン、そして新しいアプリアイコン。',
        '新機能：ポインターを止めると、どのボタンも何をするものかを表示します。添付した PDF は OpenRouter、OpenAI、Claude、Gemini へファイルとして送信されます。リクエストはシステムのプロキシ設定に従います。',
        '修正：番号付きリストは空行やコードブロックをまたいでも番号を保ちます。「続ける」はプレフィルを受け付けないモデルでも動作します。読み込めない会話があってもアプリが起動するようになりました。ブロックされた返信や空の返信は、空白のメッセージを残さずその旨を表示します。',
      ],
    },
  },
  {
    version: '0.9.12',
    items: {
      en: [
        'New: NovelAI is an image provider. Pick it under Settings → Images, paste a Persistent API Token, and the image button draws with NAI Diffusion V3–V5; your Anlas balance shows next to the key.',
        'New: NovelAI image options — canvas size, steps, prompt guidance, sampler, and undesired content — live on the same page, with the free-tier defaults preselected.',
        'New: set a character’s world lore books and persona right in the character editor (“Defaults for this character”) instead of hunting for the character on each book or persona page.',
        'Changed: Settings are regrouped — Images has its own page, and Appearance gathers theme, scale, fonts, and chat text colors; General keeps only behavior options.',
        'Polish: switching image providers clears a model id from the previous provider, and mistyped image models are flagged before the first send.',
      ],
      es: [
        'Nuevo: NovelAI como proveedor de imágenes. Elígelo en Ajustes → Imágenes, pega un Persistent API Token y el botón de imagen dibuja con NAI Diffusion V3–V5; tu saldo de Anlas aparece junto a la clave.',
        'Nuevo: opciones de imagen de NovelAI — tamaño, pasos, guía del prompt, sampler y contenido no deseado — en la misma página, con los valores gratuitos preseleccionados.',
        'Nuevo: asigna los libros de lore y la persona de un personaje directamente en el editor de personajes («Valores por defecto de este personaje») sin buscar al personaje en cada libro o persona.',
        'Cambio: los Ajustes se reagrupan — Imágenes tiene su propia página, Apariencia reúne tema, escala, fuentes y colores del texto del chat, y General conserva solo las opciones de comportamiento.',
        'Pulido: cambiar de proveedor de imágenes borra el modelo del proveedor anterior, y los modelos de imagen mal escritos se avisan antes del primer envío.',
      ],
      'zh-CN': [
        '新增：NovelAI 成为图像提供商。在设置 → 图像中选择它，粘贴 Persistent API Token，图像按钮即可用 NAI Diffusion V3–V5 绘图；Anlas 余额显示在密钥旁。',
        '新增：NovelAI 图像选项 — 尺寸、步数、提示词引导、采样器和不良内容 — 位于同一页面，并预选免费档位的默认值。',
        '新增：直接在角色编辑器中（「此角色的默认设置」）为角色设置世界书和用户角色，无需再到每本世界书或用户角色页面里寻找该角色。',
        '变更：设置重新分组 — 图像拥有独立页面，外观集中了主题、缩放、字体和聊天文字颜色，常规只保留行为选项。',
        '打磨：切换图像提供商会清除上一个提供商的模型 ID，拼错的图像模型会在首次发送前得到提示。',
      ],
      ja: [
        '新機能：NovelAI が画像プロバイダーになりました。設定 → 画像で選び、Persistent API Token を貼り付けると画像ボタンが NAI Diffusion V3–V5 で描画します。Anlas 残高はキーの横に表示されます。',
        '新機能：NovelAI の画像オプション — サイズ、ステップ数、プロンプトガイダンス、サンプラー、除外コンテンツ — を同じページで設定できます。無料枠の既定値が選択済みです。',
        '新機能：キャラクターのワールドロアブックとペルソナを、各ブックやペルソナのページで探し回らずに、キャラクターエディタ内（「このキャラクターの既定設定」）で直接設定できます。',
        '変更：設定を整理しました — 画像は独自のページに、外観にはテーマ・拡大率・フォント・チャット文字色をまとめ、一般には動作に関する項目だけを残しました。',
        '仕上げ：画像プロバイダーを切り替えると前のプロバイダーのモデル ID が消去され、誤ったモデル名は最初の送信前に警告されます。',
      ],
    },
  },
  {
    version: '0.9.11',
    items: {
      en: [
        'New: "Text labels instead of icon buttons" (Settings → General) swaps every icon button — copy, edit, attach, search, history and the rest — for short text labels.',
        'Fixed: long conversations scroll smoothly again — the scrollbar no longer stutters or jumps when you drag it or scroll up on a trackpad.',
        'Fixed: text typed into the message box now survives a trip to Settings, Characters, or any other view.',
        'Fixed: sending twice quickly, or switching conversations right after sending, no longer starts a second reply or drops the reply into the wrong conversation.',
        'Fixed: deleting a message while a reply streams, saving an Author’s Note mid-stream, or a failed regenerate could duplicate or lose messages — all three now leave the conversation intact.',
        'Fixed: cancelling the character editor discards lore-book edits instead of quietly keeping them; the "Global" toggle in World Lore updates immediately; the first click after pasting an API key works.',
        'Fixed: Claude requests with a preset top_p below 1 were rejected by newer models; slow non-streaming responses from reasoning models no longer time out at two minutes.',
        'Sturdier: a corrupted settings file is set aside instead of overwritten (API keys are kept), and character, chat, and world files can no longer be tricked into escaping their folders.',
        'Polish: keyboard access for conversation rows, cards, and menus; Escape closes one dialog at a time; correct singular/plural counts; light-theme contrast fixes; a hint when a chat is empty; ⌘Z undo works from an empty input; shortcut hints show Ctrl on Windows and Linux.',
      ],
      es: [
        'Nuevo: «Etiquetas de texto en lugar de botones con iconos» (Ajustes → General) sustituye todos los botones con iconos — copiar, editar, adjuntar, buscar, historial y demás — por etiquetas de texto cortas.',
        'Corregido: las conversaciones largas vuelven a desplazarse con fluidez — la barra de desplazamiento ya no tartamudea ni salta al arrastrarla o al subir con el trackpad.',
        'Corregido: el texto escrito en el cuadro de mensaje ahora sobrevive a una visita a Ajustes, Personajes o cualquier otra vista.',
        'Corregido: enviar dos veces seguidas, o cambiar de conversación justo después de enviar, ya no inicia una segunda respuesta ni la deja en la conversación equivocada.',
        'Corregido: eliminar un mensaje mientras se transmite una respuesta, guardar una nota de autor en plena transmisión o una regeneración fallida podían duplicar o perder mensajes — ahora la conversación queda intacta.',
        'Corregido: cancelar el editor de personajes descarta los cambios del libro de lore en lugar de conservarlos en silencio; el interruptor «Global» de World Lore se actualiza al instante; el primer clic tras pegar una clave API funciona.',
        'Corregido: los modelos Claude recientes rechazaban las peticiones con top_p menor que 1; las respuestas lentas sin streaming de modelos de razonamiento ya no caducan a los dos minutos.',
        'Más robusto: un archivo de ajustes dañado se aparta en lugar de sobrescribirse (se conservan las claves API), y los archivos de personajes, chats y mundos ya no pueden escapar de sus carpetas.',
        'Pulido: acceso por teclado a filas de conversación, tarjetas y menús; Escape cierra un diálogo a la vez; singular y plural correctos; mejoras de contraste en el tema claro; un aviso cuando un chat está vacío; ⌘Z deshace desde un cuadro vacío; los atajos muestran Ctrl en Windows y Linux.',
      ],
      'zh-CN': [
        '新增：「使用文字标签代替图标按钮」（设置 → 常规）将所有图标按钮 — 复制、编辑、附件、搜索、历史等 — 替换为简短的文字标签。',
        '修复：长对话再次流畅滚动 — 拖动滚动条或用触控板向上滚动时不再卡顿或跳动。',
        '修复：输入框中的文字在前往设置、角色或其他视图后不再丢失。',
        '修复：快速连发两次，或发送后立即切换对话，不再产生第二条回复或把回复放进错误的对话。',
        '修复：在回复流式生成时删除消息、中途保存作者注记、或重新生成失败，都可能导致消息重复或丢失 — 现在对话保持完整。',
        '修复：取消角色编辑器会丢弃世界书改动而不是悄悄保留；世界书的「全局」开关立即生效；粘贴 API 密钥后的第一次点击有效。',
        '修复：较新的 Claude 模型会拒绝 top_p 小于 1 的请求；推理模型较慢的非流式回复不再在两分钟后超时。',
        '更稳固：损坏的设置文件会被移到一旁而不是被覆盖（API 密钥得以保留），角色、聊天和世界文件再也无法被诱导越出其文件夹。',
        '打磨：对话行、卡片和菜单支持键盘操作；Escape 每次只关闭一个对话框；正确的单复数计数；浅色主题对比度修正；聊天为空时显示提示；输入框为空时 ⌘Z 可撤销；快捷键提示在 Windows 和 Linux 上显示 Ctrl。',
      ],
      ja: [
        '新機能：「アイコンボタンの代わりにテキストラベルを表示」（設定 → 一般）で、コピー・編集・添付・検索・履歴などすべてのアイコンボタンを短いテキストラベルに置き換えられます。',
        '修正：長い会話が再びなめらかにスクロールするようになりました — スクロールバーをドラッグしたりトラックパッドで上へスクロールしても、もたついたり飛んだりしません。',
        '修正：メッセージ欄に入力した文字が、設定やキャラクターなど他の画面へ移動しても消えなくなりました。',
        '修正：素早く2回送信したり、送信直後に会話を切り替えても、2つ目の返信が始まったり別の会話に返信が入ったりしなくなりました。',
        '修正：返信のストリーミング中にメッセージを削除する、途中で作者ノートを保存する、再生成に失敗する — いずれもメッセージの重複や消失を起こす可能性がありましたが、会話がそのまま保たれるようになりました。',
        '修正：キャラクターエディタのキャンセルでロアブックの変更が正しく破棄されるようになりました。World Lore の「グローバル」切替が即座に反映され、API キーを貼り付けた直後の最初のクリックも効きます。',
        '修正：top_p が 1 未満のプリセットでは新しい Claude モデルがリクエストを拒否していました。推論モデルの遅い非ストリーミング応答が2分でタイムアウトしなくなりました。',
        'より堅牢に：破損した設定ファイルは上書きせず退避します（API キーは保持）。キャラクター・チャット・ワールドのファイルがフォルダ外へ抜け出せないようにしました。',
        '仕上げ：会話行・カード・メニューのキーボード操作、Escape はダイアログを1つずつ閉じる、単数・複数の正しい表記、ライトテーマのコントラスト改善、チャットが空のときのヒント、空の入力欄からの ⌘Z 取り消し、Windows/Linux では Ctrl のショートカット表示。',
      ],
    },
  },
  {
    version: '0.9.10',
    items: {
      en: [
        'Fixed: collapsing the thinking block while a response streams now works reliably every time — fast token streams could previously swallow the click before it registered.',
      ],
      es: [
        'Corregido: plegar el bloque de pensamiento mientras se transmite una respuesta ahora funciona de forma fiable siempre — antes, los flujos rápidos de tokens podían tragarse el clic antes de registrarse.',
      ],
      'zh-CN': [
        '修复：在回复流式生成期间折叠思考区块现在每次都可靠生效 — 此前较快的 token 流可能在点击生效前将其吞掉。',
      ],
      ja: [
        '修正：返信のストリーミング中に思考ブロックを折りたたむ操作が毎回確実に効くようになりました — 以前は高速なトークンストリームがクリックを取りこぼすことがありました。',
      ],
    },
  },
  {
    version: '0.9.9',
    items: {
      en: [
        'The sidebar collapse button now sits at the sidebar’s right edge and rides along as you resize it; hiding the sidebar slides the button to the window’s top-left corner — beside the traffic lights on macOS, into the free corner on Windows and Linux.',
      ],
      es: [
        'El botón de plegar la barra lateral ahora se sitúa en el borde derecho de la barra y la acompaña al redimensionarla; al ocultar la barra, el botón se desliza a la esquina superior izquierda de la ventana — junto a los botones de semáforo en macOS, y en la esquina libre en Windows y Linux.',
      ],
      'zh-CN': [
        '侧边栏折叠按钮现在位于侧边栏右缘，并随拖拽调宽而移动；隐藏侧边栏时，按钮滑动到窗口左上角 — 在 macOS 上紧邻红绿灯按钮，在 Windows 和 Linux 上占据空闲的角落。',
      ],
      ja: [
        'サイドバーの折りたたみボタンがサイドバーの右端に配置され、幅の変更にも追従するようになりました。サイドバーを隠すとボタンはウィンドウ左上へスライドします — macOS では信号機ボタンの隣に、Windows と Linux では空いた角に収まります。',
      ],
    },
  },
  {
    version: '0.9.8',
    items: {
      en: [
        'The thinking block is now fully usable while the model is still thinking: scroll through it freely (it holds your place, and follows the newest text when you’re at the bottom), collapse or expand it mid-stream and it stays that way — reopening jumps back to the live tail.',
        'New "Show thinking" setting (Settings → Generation) hides reasoning-model thinking entirely if you’d rather not see it — the usual typing dots show while the model thinks, and the reply appears as normal.',
        'The sidebar collapse button now stays put in the top-left when you hide the sidebar — like other chat apps — instead of dropping down into the header.',
        'The bottom-left navigation box now lines up exactly with the message box, so the bottom of the window reads as one clean row.',
      ],
      es: [
        'El bloque de pensamiento ahora es totalmente usable mientras el modelo sigue pensando: desplázate por él libremente (mantiene tu posición y sigue el texto más reciente cuando estás al final), pliégalo o expándelo en plena transmisión y así se queda — al reabrirlo vuelve al final en vivo.',
        'Nuevo ajuste «Mostrar el pensamiento» (Ajustes → Generación) que oculta por completo el pensamiento de los modelos de razonamiento si prefieres no verlo — se muestran los puntos habituales mientras el modelo piensa, y la respuesta aparece con normalidad.',
        'El botón de plegar la barra lateral ahora se queda fijo arriba a la izquierda al ocultar la barra — como en otras apps de chat — en lugar de bajar a la cabecera.',
        'El cuadro de navegación inferior izquierdo ahora se alinea exactamente con el cuadro de mensaje, así que la parte inferior de la ventana se ve como una sola fila limpia.',
      ],
      'zh-CN': [
        '思考区块在模型思考期间现已完全可用：可以自由滚动（保持你的位置，滚到底部时跟随最新文本），流式生成中折叠或展开都会保持原样 — 重新展开时会跳回实时末尾。',
        '新增「显示思考过程」设置（设置 → 生成）：如果不想看到推理模型的思考，可将其完全隐藏 — 模型思考时显示常规的输入圆点，回复照常出现。',
        '隐藏侧边栏时，折叠按钮现在固定停留在左上角 — 与其他聊天应用一致 — 而不再下移到页眉中。',
        '左下角的导航框现在与消息输入框精确对齐，窗口底部看起来是整齐的一行。',
      ],
      ja: [
        '思考ブロックがモデルの思考中でも完全に操作可能に：自由にスクロールでき（位置を保持し、最下部にいるときは最新のテキストに追従）、ストリーミング中に折りたたみ・展開してもその状態が維持されます — 再展開するとライブの末尾に戻ります。',
        '新しい「思考を表示」設定（設定 → 生成）：推論モデルの思考を見たくない場合は完全に非表示にできます — 思考中はいつものドットが表示され、返信は通常どおり届きます。',
        'サイドバーを隠したとき、折りたたみボタンが左上に固定されたままになりました — 他のチャットアプリと同様で、ヘッダーに降りてくることはありません。',
        '左下のナビゲーションボックスがメッセージ入力欄とぴったり揃い、ウィンドウの下部がきれいな一列に見えるようになりました。',
      ],
    },
  },
  {
    version: '0.9.7',
    items: {
      en: [
        'Huge chats are now first-class: only the newest messages are built on screen and earlier ones stream in as you scroll up, so a thousand-message conversation opens instantly — search jumps still land anywhere in the history.',
        'Big SillyTavern libraries import smoothly: the app stays responsive with live progress, corrupt lines in a chat file are skipped (and reported) instead of losing the whole chat, and failures are listed by name.',
        'Heavy work moved off the hot path: chat files are read and written on a background thread, and searching all chats no longer freezes the app — mid-typing searches cancel instantly.',
        'Chat compression got safer: big backlogs are summarized in batches that always fit the model, and small-context models no longer re-compress on every turn.',
        'You can now drag the top edge of the message box to make it taller (double-click resets), and the sidebar collapse button tucks neatly into the header when the sidebar is hidden.',
      ],
      es: [
        'Los chats enormes ahora son de primera clase: solo se construyen en pantalla los mensajes más recientes y los anteriores aparecen al desplazarte hacia arriba, así que una conversación de mil mensajes se abre al instante — los saltos de búsqueda siguen llegando a cualquier punto del historial.',
        'Las bibliotecas grandes de SillyTavern se importan sin problemas: la app sigue respondiendo con progreso en vivo, las líneas corruptas de un chat se omiten (y se informan) en lugar de perder todo el chat, y los fallos se listan por nombre.',
        'El trabajo pesado salió del camino crítico: los archivos de chat se leen y escriben en un hilo en segundo plano, y buscar en todos los chats ya no congela la app — las búsquedas a mitad de escritura se cancelan al instante.',
        'La compresión de chats es más segura: los historiales grandes se resumen en lotes que siempre caben en el modelo, y los modelos de contexto pequeño ya no recomprimen en cada turno.',
        'Ahora puedes arrastrar el borde superior del cuadro de mensaje para hacerlo más alto (doble clic lo restablece), y el botón de plegar la barra lateral se integra en la cabecera cuando la barra está oculta.',
      ],
      'zh-CN': [
        '超长对话现已获得一流支持：屏幕上只构建最新的消息，向上滚动时较早的消息无缝载入，上千条消息的对话瞬间打开 — 搜索跳转仍可到达历史记录中的任何位置。',
        '大型 SillyTavern 库可以顺畅导入：应用保持响应并实时显示进度，聊天文件中的损坏行会被跳过（并报告）而不会丢失整个聊天，失败项会按名称列出。',
        '繁重工作移出了关键路径：聊天文件在后台线程读写，搜索全部聊天不再冻结应用 — 输入中途的搜索会立即取消。',
        '聊天压缩更安全：大量积压的消息会分批摘要，始终不超过模型的上下文，小上下文模型也不再每轮都重新压缩。',
        '现在可以拖动消息输入框的上边缘调高它（双击重置），侧边栏折叠按钮在侧边栏隐藏时会整齐地收进页眉。',
      ],
      ja: [
        '巨大なチャットを本格サポート：画面には最新のメッセージだけを構築し、上にスクロールすると過去分がシームレスに読み込まれます。1000件のメッセージがある会話も一瞬で開き、検索ジャンプは履歴のどこへでも移動できます。',
        '大きな SillyTavern ライブラリもスムーズにインポート：進行状況をライブ表示しながらアプリは応答し続け、チャットファイル内の壊れた行はチャット全体を失う代わりにスキップ（および報告）され、失敗は名前つきで一覧表示されます。',
        '重い処理をホットパスから移動：チャットファイルの読み書きはバックグラウンドスレッドで行われ、全チャット検索でアプリが固まらなくなりました — 入力途中の検索は即座にキャンセルされます。',
        'チャット圧縮がより安全に：大量の未圧縮履歴はモデルに必ず収まるバッチで要約され、小さいコンテキストのモデルで毎ターン再圧縮されることもなくなりました。',
        'メッセージ入力欄の上端をドラッグして高くできるようになりました（ダブルクリックでリセット）。サイドバーを隠すと、折りたたみボタンがヘッダーにきれいに収まります。',
      ],
    },
  },
  {
    version: '0.9.6',
    items: {
      en: [
        'Reasoning models (GLM, DeepSeek R1, o-series) no longer look stuck: their thinking now streams live into a collapsible block above the reply, so you can watch — or stop — a long think instead of staring at dots.',
        'New Reasoning Effort setting (Settings → Generation): keep the model default, cap thinking at low/medium/high, or turn it off where the model allows.',
        'If a model spends its entire response budget thinking and produces no reply, the app now says exactly that — with its thoughts kept visible — instead of showing a mysteriously empty message.',
      ],
      es: [
        'Los modelos de razonamiento (GLM, DeepSeek R1, serie o) ya no parecen colgados: su pensamiento se transmite en vivo en un bloque plegable encima de la respuesta, para que puedas observar — o detener — un pensamiento largo en lugar de mirar puntos suspensivos.',
        'Nuevo ajuste Esfuerzo de razonamiento (Ajustes → Generación): mantén el valor predeterminado del modelo, limita el pensamiento a bajo/medio/alto, o desactívalo donde el modelo lo permita.',
        'Si un modelo gasta todo su presupuesto de respuesta pensando y no produce ninguna respuesta, la app ahora lo dice claramente — manteniendo sus pensamientos visibles — en lugar de mostrar un mensaje misteriosamente vacío.',
      ],
      'zh-CN': [
        '推理模型（GLM、DeepSeek R1、o 系列）不再像卡住了一样：思考过程会实时显示在回复上方的可折叠区块中，你可以观看 — 或中止 — 长时间的思考，而不是干等省略号。',
        '新增推理强度设置（设置 → 生成）：保持模型默认、将思考限制为低/中/高，或在模型支持时关闭。',
        '如果模型把全部回复预算都用于思考而没有生成回复，应用现在会明确说明 — 并保留其思考内容可见 — 而不是显示一条莫名其妙的空消息。',
      ],
      ja: [
        '推論モデル（GLM、DeepSeek R1、o シリーズ）が固まって見える問題を解消：思考が返信の上の折りたたみ可能なブロックにライブ表示されるので、長い思考を眺める — または停止する — ことができます。',
        '新しい「推論の深さ」設定（設定 → 生成）：モデルの既定のまま、低/中/高で思考を制限、または対応モデルではオフにできます。',
        'モデルが応答予算のすべてを思考に費やして返答を生成しなかった場合、謎の空メッセージではなく、その旨をはっきり表示します — 思考内容も見えるまま残ります。',
      ],
    },
  },
  {
    version: '0.9.5',
    items: {
      en: [
        'Long chats are now faster and cheaper: prompts are arranged so providers can cache your character card and lore between turns — automatic for most models, with explicit caching for Claude (including via OpenRouter).',
        'World lore got smarter: entries keep triggering from the compressed-chat summary, stay active a few turns after their keywords scroll away (new per-entry Sticky setting), and a new “Match whole words” option stops look-alike keywords from firing mid-word.',
        'Real costs: token counts and dollar amounts now come straight from the provider when reported — including cached-token discounts — instead of estimates. Hover a message’s timestamp to see them.',
        'Chat compression now also triggers by conversation size (not just message count), runs for conversations that finish in the background, and keeps structured notes on facts, characters, and open plot threads.',
        'Claude and Gemini now receive author’s notes, reminders, and post-history instructions near the end of the prompt — where they belong — instead of buried at the top.',
      ],
      es: [
        'Los chats largos ahora son más rápidos y baratos: los prompts se organizan para que los proveedores puedan cachear tu tarjeta de personaje y el lore entre turnos — automático para la mayoría de modelos, con caché explícita para Claude (incluso vía OpenRouter).',
        'El lore del mundo es más inteligente: las entradas siguen activándose desde el resumen del chat comprimido, permanecen activas unos turnos después de que sus palabras clave desaparezcan (nuevo ajuste Persistencia por entrada), y la nueva opción «Solo palabras completas» evita activaciones dentro de otras palabras.',
        'Costes reales: los recuentos de tokens y los importes en dólares ahora vienen directamente del proveedor cuando los informa — incluidos los descuentos por tokens en caché — en lugar de estimaciones. Pasa el cursor sobre la hora de un mensaje para verlos.',
        'La compresión de chats ahora también se activa por el tamaño de la conversación (no solo por número de mensajes), funciona para conversaciones que terminan en segundo plano y mantiene notas estructuradas de hechos, personajes y tramas abiertas.',
        'Claude y Gemini ahora reciben las notas de autor, los recordatorios y las instrucciones post-historial cerca del final del prompt — donde corresponde — en lugar de enterrados al principio.',
      ],
      'zh-CN': [
        '长对话更快更省钱：提示词经过重新编排，服务商可以在多轮之间缓存你的角色卡和世界设定 — 大多数模型自动生效，Claude 使用显式缓存（包括通过 OpenRouter）。',
        '世界设定更智能：条目可以从压缩摘要中继续触发，关键词滚出范围后仍保持激活几轮（每条目新增“延续”设置），新的“仅匹配完整单词”选项可避免相似关键词在单词中间误触发。',
        '真实费用：token 数量和美元金额现在在服务商报告时直接采用其数据 — 包括缓存 token 折扣 — 而非估算值。将鼠标悬停在消息时间上即可查看。',
        '聊天压缩现在也会按对话大小触发（不只是消息数量），对在后台完成的对话同样生效，并以结构化笔记保留事实、角色和未完结的情节线索。',
        'Claude 和 Gemini 现在会在提示词末尾附近收到作者注释、提醒和后置指令 — 在它们应在的位置 — 而不是被埋在开头。',
      ],
      ja: [
        '長いチャットがより速く、より安くなりました。プロンプトの構成を見直し、キャラクターカードやロアをターン間でプロバイダーがキャッシュできるようになりました — 多くのモデルで自動、Claude では明示的キャッシュ（OpenRouter 経由も含む）。',
        'ワールドロアが賢くなりました。圧縮された要約からもエントリが発動し続け、キーワードが範囲外になっても数ターンは有効なまま（エントリごとの新しい「持続」設定）。新しい「単語単位で一致」オプションで、単語の途中での誤発動を防げます。',
        '実際のコスト表示: トークン数と金額は、プロバイダーが報告する場合はその値をそのまま使用します — キャッシュトークンの割引も含む — 推定値ではありません。メッセージの時刻にカーソルを合わせると確認できます。',
        'チャット圧縮は、メッセージ数だけでなく会話のサイズでも発動するようになり、バックグラウンドで完了した会話にも働き、事実・登場人物・未解決の筋書きを構造化されたメモとして保持します。',
        'Claude と Gemini では、作者ノート・リマインダー・ポストヒストリー指示がプロンプトの末尾近く（本来の位置）に配置されるようになりました。冒頭に埋もれることはもうありません。',
      ],
    },
  },
  {
    version: '0.9.4',
    items: {
      en: [
        'The model pickers in Settings now open a proper in-app list — click to browse every model or type to search, with context sizes and pricing, and smooth scrolling even through hundreds of models.',
        'Deleting a character now archives its chat history on disk (chats/_archived), so a new character with the same name starts fresh instead of inheriting old chats.',
        'Characters without a picture now show a grey silhouette instead of a blank circle.',
        'UI polish: icon buttons, toolbars, and the chat input bar now line up evenly across the app.',
      ],
      es: [
        'Los selectores de modelo en Ajustes ahora abren una lista propia de la app — haz clic para explorar todos los modelos o escribe para buscar, con tamaños de contexto y precios, y desplazamiento fluido incluso con cientos de modelos.',
        'Eliminar un personaje ahora archiva su historial de chat en el disco (chats/_archived), así que un personaje nuevo con el mismo nombre empieza de cero en vez de heredar chats antiguos.',
        'Los personajes sin imagen ahora muestran una silueta gris en lugar de un círculo vacío.',
        'Pulido de la interfaz: los botones de icono, las barras de herramientas y la barra de entrada del chat ahora quedan alineados en toda la app.',
      ],
      'zh-CN': [
        '设置中的模型选择器现在使用应用内置列表 — 点击浏览全部模型或输入搜索，显示上下文大小和价格，即使有数百个模型也能流畅滚动。',
        '删除角色时会将其聊天记录归档到磁盘（chats/_archived），因此同名的新角色将从零开始，而不会继承旧聊天。',
        '没有图片的角色现在显示灰色剪影，而不是空白圆圈。',
        '界面打磨：图标按钮、工具栏和聊天输入栏在整个应用中对齐一致。',
      ],
      ja: [
        '設定のモデル選択がアプリ内リストになりました — クリックで全モデルを一覧でき、入力で検索。コンテキストサイズと価格を表示し、数百モデルでもスムーズにスクロールできます。',
        'キャラクターを削除すると、チャット履歴はディスク上にアーカイブされます（chats/_archived）。同じ名前の新しいキャラクターは、古いチャットを引き継がずまっさらな状態で始まります。',
        '画像のないキャラクターは、空白の円ではなくグレーのシルエットで表示されるようになりました。',
        'UI の仕上げ: アイコンボタン、ツールバー、チャット入力欄がアプリ全体で揃うようになりました。',
      ],
    },
  },
  {
    version: '0.9.3',
    items: {
      en: [
        'One-click updates: when a new version is out, the banner now downloads and installs it right in the app — no more manual downloads (macOS, Windows, and Linux AppImage; starting with the next update).',
      ],
      es: [
        'Actualizaciones con un clic: cuando hay una nueva versión, el banner ahora la descarga e instala directamente en la app — se acabaron las descargas manuales (macOS, Windows y AppImage de Linux; a partir de la próxima actualización).',
      ],
      'zh-CN': [
        '一键更新：有新版本时，横幅现在可以直接在应用内下载并安装 — 无需再手动下载（macOS、Windows 和 Linux AppImage；从下一次更新开始生效）。',
      ],
      ja: [
        'ワンクリック更新: 新しいバージョンが出ると、バナーからアプリ内で直接ダウンロードしてインストールできるようになりました — 手動ダウンロードは不要です（macOS、Windows、Linux AppImage。次回の更新から有効）。',
      ],
    },
  },
  {
    version: '0.9.2',
    items: {
      en: [
        'New provider: NanoGPT — hundreds of models with one pay-as-you-go key, with live pricing and context sizes in the model picker.',
        'Simpler provider lineup: OpenRouter, NanoGPT, OpenAI, Anthropic Claude, and Google Gemini. If your previous provider was removed, pick a new one in Settings → API.',
        'Fixed the update check sometimes reporting a new version when you were already up to date.',
      ],
      es: [
        'Nuevo proveedor: NanoGPT — cientos de modelos con una sola clave de pago por uso, con precios y tamaños de contexto en vivo en el selector de modelos.',
        'Lista de proveedores simplificada: OpenRouter, NanoGPT, OpenAI, Anthropic Claude y Google Gemini. Si tu proveedor anterior fue eliminado, elige uno nuevo en Ajustes → API.',
        'Corregido: la comprobación de actualizaciones a veces indicaba una nueva versión cuando ya estabas al día.',
      ],
      'zh-CN': [
        '新增服务商：NanoGPT — 一个按量付费的密钥即可使用数百个模型，模型选择器中实时显示价格和上下文大小。',
        '服务商列表更精简：OpenRouter、NanoGPT、OpenAI、Anthropic Claude 和 Google Gemini。如果你之前的服务商已被移除，请在 设置 → API 中重新选择。',
        '修复了已是最新版本时更新检查仍可能提示新版本的问题。',
      ],
      ja: [
        '新しいプロバイダー: NanoGPT — 従量課金のキー1つで数百のモデルを利用でき、モデル選択画面に価格とコンテキストサイズをライブ表示します。',
        'プロバイダー構成を整理: OpenRouter、NanoGPT、OpenAI、Anthropic Claude、Google Gemini。以前のプロバイダーが削除された場合は、設定 → API で選び直してください。',
        '最新版なのに更新チェックが新バージョンありと表示することがある問題を修正しました。',
      ],
    },
  },
  {
    version: '0.9.1',
    items: {
      en: [
        'After each update, this What’s New dialog now summarizes the changes.',
        'Editing a character no longer drops hidden card data (SillyTavern extensions, V3 extras) when saving.',
        'OpenAI reasoning models (o-series, GPT-5) now work through the Custom provider when pointed at api.openai.com.',
        'Windows: the installer now has a proper app icon.',
      ],
      es: [
        'Después de cada actualización, este diálogo de novedades resume los cambios.',
        'Editar un personaje ya no elimina datos ocultos de la tarjeta (extensiones de SillyTavern, extras V3) al guardar.',
        'Los modelos de razonamiento de OpenAI (serie o, GPT-5) ahora funcionan con el proveedor personalizado apuntando a api.openai.com.',
        'Windows: el instalador ahora tiene un icono adecuado.',
      ],
      'zh-CN': [
        '每次更新后，这个“新功能”对话框会总结变更内容。',
        '编辑角色时不再丢失卡片中的隐藏数据（SillyTavern 扩展、V3 附加字段）。',
        'OpenAI 推理模型（o 系列、GPT-5）现在可通过指向 api.openai.com 的自定义服务商使用。',
        'Windows：安装程序现在有了正确的应用图标。',
      ],
      ja: [
        'アップデート後に、この「新機能」ダイアログが変更点をまとめて表示します。',
        'キャラクター編集時に、カードの非表示データ（SillyTavern 拡張、V3 の追加フィールド）が保存で失われなくなりました。',
        'OpenAI の推論モデル（o シリーズ、GPT-5）が、api.openai.com を指すカスタムプロバイダー経由でも動作するようになりました。',
        'Windows：インストーラーに正しいアプリアイコンが付きました。',
      ],
    },
  },
  {
    version: '0.9.0',
    items: {
      en: [
        'The entire UI now speaks English, Spanish, Simplified Chinese, and Japanese — switch in the settings.',
        'Generate images with the image button, powered by a dedicated image model.',
        'Long chats stay fast: older messages are summarized automatically in the background.',
      ],
      es: [
        'La interfaz ahora está disponible en inglés, español, chino simplificado y japonés — cámbialo en los ajustes.',
        'Genera imágenes con el botón de imagen, con un modelo de imagen dedicado.',
        'Los chats largos siguen siendo rápidos: los mensajes antiguos se resumen automáticamente en segundo plano.',
      ],
      'zh-CN': [
        '界面现已支持英语、西班牙语、简体中文和日语，可在设置中切换。',
        '使用图像按钮生成图片，由专用图像模型驱动。',
        '长对话保持流畅：较早的消息会在后台自动压缩为摘要。',
      ],
      ja: [
        'UI が英語・スペイン語・簡体字中国語・日本語に対応しました。設定から切り替えられます。',
        '画像ボタンで専用の画像モデルによる画像生成ができます。',
        '長いチャットも快適に：古いメッセージはバックグラウンドで自動的に要約されます。',
      ],
    },
  },
];

/**
 * Notes for every version newer than `lastSeen` up to and including
 * `current`, newest first, with items resolved for `locale` (English
 * fallback). Returns [{ version, items: [string] }].
 */
export function notesSince(lastSeen, current, locale = 'en') {
  return WHATS_NEW.filter(
    (e) => compareVersions(e.version, lastSeen) > 0 && compareVersions(e.version, current) <= 0
  )
    .sort((a, b) => compareVersions(b.version, a.version))
    .map((e) => ({ version: e.version, items: e.items[locale] ?? e.items.en }))
    .filter((e) => e.items?.length);
}
