# spruce — Oak-подобный workflow поверх чистого git

## 0. Цели (решение 2026-12-13)

spruce — не копия Oak. Две цели, всё остальное — только если помогает им:

1. **Удобная работа с агентами и их историей действий в git**: ветка = задача агента, каждый шаг агента
   (промпт, инструмент, ответ, снимок дерева) — в git, история читается в CLI и в `serve`, к любому шагу можно
   откатиться, у любой строки кода видно, из какого промпта она появилась.
2. **Производительность в режиме worktree**: несколько агентов параллельно, каждый в своём worktree, быстрый старт
   (кэши сборки без перекомпиляции), быстрые хуки, отсутствие гонок на общих refs.

Не делаем: шифрование путей, retention, Pages, синхронизацию с хостингами.

Черновик спецификации. Основа — документация Oak (oak.space/oak/oak/docs, прочитано 2026-12-13):
README, coming-from-git, branches, merging, cli, internals, limits, pricing, agents, marks, encrypted-paths.

## 1. Что такое Oak (кратко)

«Version control for agents». Своя VCS (Rust, BLAKE3, FastCDC-чанки, SQLite в `.oak/oak.db`), свой хостинг oak.space,
git-протокол не поддерживает. Ключевые идеи:

- **Ветка — единица работы**, а не коммит. Одна ветка = одна задача / одна сессия агента.
- **Коммиты — безымянные чекпоинты** (`-m` запрещён). Смысл несёт **описание ветки** (`oak desc`), оно станет сообщением squash-коммита.
- **`main` существует только на сервере.** Локально его не переключить, пушить в него нельзя. Попасть в main можно только через merge.
- **Единственный вид merge — squash в main.** Один коммит в main = одна задача.
- **Без staging, без stash, без rebase.** `pull` всегда вмерживает main в ветку, история ветки никогда не переписывается.
- **Агенты публикуют, люди мержат.** Ключи агентов могут push, но не merge.
- Всё CLI заточено под агентов: `--json`, фиксированные exit codes, `recommended_next_commands`, неинтерактивность.

## 2. Полный список фич Oak

### Жизненный цикл ветки
| Команда | Что делает |
|---|---|
| `oak start "summary"` | worktree рядом + ветка от головы main (имя из summary) + push |
| `oak commit [paths] [--push] [--no-verify]` | чекпоинт всех изменений, без сообщения, без staging |
| `oak desc [text\|--file] [--append]` | описание ветки (будущий commit message в main) |
| `oak push [-f] [--plan]` / `oak pull [--continue\|--abort]` / `oak fetch` | синхронизация; pull = merge main в ветку |
| `oak ready [--off]` | флаг «готово к merge»; сбрасывается следующим push |
| `oak finish --desc-file F` | preflight + desc + commit + push + ready, удаляет worktree |
| `oak close [--reason]` / `oak branch reopen` | закрыть/переоткрыть без удаления |
| `oak switch [-c]`, `oak worktree add/list/remove/prune` | переключение; ветка живёт ровно в одном worktree |
| `oak branch list [--ready] [--status]`, `show`, `rename`, `triage`, `review`, `diff` | обзор веток (PR-объекта нет, ревью — на странице ветки) |
| `oak branch wait [--on-main-move]` | ждать события (для агентов) |
| имена по умолчанию `<user>-<6hex>`; ветки всегда от main, стеков нет | |

### Merge и конфликты
- `oak merge [--dry-run [--offline]]`, `--continue`, `--abort` — squash в main, закрывает ветку.
- dry-run на сервере «certified», offline — «uncertified» (exit 7).
- `oak conflict status|show|take PATH --ours|--theirs`; маркеры только вокруг различающихся строк.
- Ошибки: `conflict_paths`, `main_moved`/`branch_moved` (ретраибл), already closed.
- `oak revert COMMIT` — обратный коммит (обычно в main), кнопка Revert в вебе.

### Рабочая копия и история
- `oak status [--json --compact] [--short|--porcelain]`, `oak diff` (`--branch`, `--mode contribution|tree|net-merge`, `--stat`, `--word-diff`, `--check` …).
- `oak restore [-s COMMIT]`, `oak reset`.
- `oak log [-S] [-G] [--remote]`, `oak blame` (следит за переименованиями), `oak hash`, `oak open`.
- `oak ls --remote`, `oak cat --remote` — чтение без клона.
- Sparse/partial: `oak clone --path`, `oak sparse ...`, `--shallow`.
- `.oakignore` (или `.gitignore`), локальный хук `pre-commit`.
- Большие файлы — обычные файлы (чанки + дедуп), никакого LFS.
- Worktree через copy-on-write, build-кеши (`target/`, `node_modules/`) reflink'аются.

### Marks (деплой-указатели)
- Именованный указатель на коммит main (`server-prod`), двигается только вперёд, явный rollback.
- `oak mark create|move|rollback|pause|resume|moves|log|watch|follow`.
- `oak mark follow --check S --run S [--match P --jobs N]` — сам гоняет проверку и деплой; при провале деплоя — автоматический rollback + pause.
- Mark log — свободные записи «что сделали с этой марк на этом коммите»; `::step name` для прогресса.
- Env: `OAK_COMMIT`, `OAK_MARK`, `OAK_MARK_PATHS`, `OAK_EVENT`, …

### Доступ и безопасность
- Org → groups (вложенные) → grants; роли owner/admin/member.
- **Path rules**: на папку — owner group, readers, writers; скрытые папки не попадают в клоны/веб/API; `--history from-now`. Замена CODEOWNERS.
- **Encrypted paths**: клиентское шифрование (age + ML-KEM-768/X25519), ключи на устройство, `oak crypt`, `oak device`, recovery key.
- API-ключи: `--read-only`, `--only-repo`, `--group`, `--expires`. Org-агенты: могут push, не могут merge.
- Webhooks: `branch.created`, `push`, `merge`, `branch.closed`, `branch.reopened`, `mark.moved`, `mark.checked`, HMAC-подпись.
- Аудит-лог (`oak org audit`), retention rules (хранить N последних версий файлов в папке).

### Прочее
- Pages: статические сайты из папки репо, много на репо, кастомные домены.
- MCP-сервер (`oak.space/mcp`), `oak skill install` (Claude skill), генерация `AGENTS.md`/`CLAUDE.md`.
- `oak import`/`export`, GitHub sync (открытые ветки видны как PR).
- `oak docs`, `oak feedback`, `oak upgrade`, completions.
- Цены: бета бесплатно; потом без оплаты за участников, $0.10/GiB сверх 100 GiB.

## 3. Принцип spruce

**Всё состояние лежит в самом git-репозитории.** Remote — любой git-сервер: GitHub, GitLab, Gitea, bare-репо по ssh
или просто папка на диске (`file://`). Никаких API хостинга. Метаданные (описания веток, ready, статус, марки, ревью)
хранятся в служебных refs, примерно как в Gerrit NoteDb, git-bug и git-appraise. Отсюда:

- склонировал репо — получил всю историю задач, деплоев и аудита;
- переезд между хостингами — это `git push --mirror`;
- поднять локально — `git init --bare`, и всё работает;
- веб-UI и сервер-«полицейский» опциональны: это просто читатели и валидаторы тех же refs.

## 4. Раскладка данных

```
refs/heads/main                       код main; меняется только через `spruce merge`
refs/heads/<branch>                   код открытой ветки (обычный git)
refs/spruce/branches/<branch>         история метаданных ветки (см. ниже)
refs/spruce/marks/<mark>              история марки (moves, rollback, pause, log)
refs/marks/<mark>                     прямой указатель на коммит, удобно для `git checkout`
refs/spruce/journal/<session>         журнал шагов агента (см. раздел 6; при journal.mode = "normal")
  (в мета-коммите ветки ещё review.toml, pr.toml и pr-file-* — раздел 6a)
.spruce/ (в дереве main)              политика репо: config.toml, owners, people.toml, allowed_signers
<git common dir>/spruce/              личное: config.toml; people.toml и verify.toml — когда в main их нет
<git common dir>/info/attributes      строки merge-драйверов, когда их нет в .gitattributes
```

**Мета-коммит ветки** (`refs/spruce/branches/<branch>`):
- дерево: `branch.toml` (имя, автор, создана, base, status `open|closed|merged`, `merged_as`), `description.md`,
  `ready` (sha головы на момент ready; ветка готова только если её голова == этот sha, поэтому любой push, даже обычным
  `git push`, автоматически снимает ready, ничего проверять не надо);
- родители: предыдущий мета-коммит + текущая голова ветки. Так закрытые и смёрженные ветки остаются достижимыми
  после удаления `refs/heads/<branch>`, а `git log refs/spruce/branches/x` — это готовый аудит-лог;
- сообщение = событие (`start`, `push <sha>`, `desc`, `ready`, `close: reason`, `merge <sha>`), автор = кто сделал;
  можно подписывать (ssh signing).

**Мета-коммит марки** (`refs/spruce/marks/<mark>`): `mark.toml` (`format`, `name`, `target`, `paths`, `paused`,
`paused_reason`, `created`, `author`); родители: предыдущий мета-коммит + target (первый — только target).
События (сообщение коммита): `create <sha>`, `move <old>..<new>`, `rollback <old>..<new>[: reason]`, `pause[: reason]`,
`resume`, `log: <text>`; позже — `check: pass/fail` (`mark follow`).

**Чекпоинты ветки** — коммиты с пустым сообщением (`--allow-empty-message`).
**Squash-коммит в main** — сообщение = описание ветки + трейлеры `Spruce-Branch: <name>`, `Spruce-Head: <sha>`.

`spruce clone`/`init` добавляет refspec только для журналов: записи забирает сам spruce (раздел 12). Локальный `main` не создаётся,
все команды смотрят на `origin/main`.

## 5. Ключевые операции

- **start**: `fetch` → ветка от `origin/main` → `git worktree add` → мета-коммит `start` → атомарный push ветки и меты.
- **commit**: `add -A` + коммит с пустым сообщением (pre-commit хук работает как обычно).
- **push**: `git push --atomic` ветки + мета-коммит `push`; лизинги (`--force-with-lease`) на оба ref.
- **pull**: `git merge origin/main` в ветку, без rebase; `--continue`/`--abort`.
- **merge** (рабочая копия не нужна):
  0. `fetch`, у задачи с PR — sync, затем политика merge (ниже);
  1. `git merge-tree --write-tree origin/main <head>` → дерево или список конфликтов (exit 5);
  2. `git commit-tree <tree> -p origin/main` с описанием и трейлерами;
  3. мета-коммит `merge`, status=merged;
  4. один `git push --atomic` с CAS: main `old→squash`, мета `old→new`, удаление `refs/heads/<branch>`.
     Отказ = `main_moved`/`branch_moved`, повторяем автоматически; каждая попытка заново проверяет политику.
- **политика merge** (`policy.rs`; одна для CLI, `Repo::branch_merge`, `--stack`, viewer и Python): ветка садится,
  когда ровно на том коммите, который садится (в том числе `MergeOpts.head` и локальный main):
  - она отмечена ready на нём (`not_ready`);
  - последний вердикт на нём — не запрос правок (`changes_requested`). Комментарии и повторный `ready` запрос не
    снимают; его снимает более позднее одобрение, а новая голова требует нового `ready`;
  - его одобрили не меньше `merge.required_approvals` разных авторов (`missing_approvals`; по умолчанию 0). Считается
    последний вердикт каждого автора, ревью из PR тоже. Действует наибольшее из `.spruce/config.toml` рабочей копии,
    того же файла на main и личного конфига: ни личный конфиг, ни сама ветка порог не понижают.

  Ревью читаются из того же мета-коммита, который посадка заменяет: вердикт, пришедший позже, двигает мету, пуш не
  проходит, и повтор его видит. Отказ — `merge_policy`, exit 9, со всеми причинами сразу; ни main, ни ветка, ни мета
  не меняются. `--stack` сначала проверяет все открытые ветки стека, потом сажает снизу вверх, проверяя каждую ещё раз.
  Кнопка в viewer подчиняется тому же и обхода не даёт.
- **merge --override "<причина>"** (`MergeOpts.override_reason`, в Python `override_reason=`): посадить вопреки политике.
  Причина — одна непустая строка. Обходятся только эти три условия: конфликты, закрытая ветка, `expect_main` /
  `expect_tree`, блокировки и безопасный режим остаются. Причина и обойдённые условия пишутся в мету посаженной задачи
  (`policy_override`, у стека — в каждую, где понадобились) и видны после удаления ветки.
- **branch merged** (`Repo::branch_merged`) только записывает посадку, сделанную другой программой: main уже сдвинут,
  политику проверять поздно. Такая программа спрашивает `Repo::merge_blockers` до того, как двигает main.
- **op undo** посадки в remote main при `required_approvals` > 0 отклоняется (exit 9): это посадка без одобрения; для
  этого есть `revert`.
- **merge --dry-run**: шаги 0 (без sync) и 1 без пуша, та же политика. «Certified» = посчитано по только что сфетченному `origin/main`.
- **ready / close / reopen / desc**: только мета-коммит + push с CAS. Конфликт по мете → refetch и повтор операции
  (операции идемпотентны: «установить описание», «закрыть»).
- **revert**: squash-коммит в main с обратным патчем, как merge (через временную ветку или напрямую — решить).
- **branch list / wait**: `git ls-remote origin 'refs/spruce/branches/*'` — дёшево, работает на любом хостинге.
- **ls/cat --remote**: partial fetch (`--filter=blob:none`) в кэш → `git ls-tree`/`cat-file`.
- **mark move/rollback/follow**: мета-коммит + `refs/marks/<m>` атомарно; forward-only = `merge-base --is-ancestor`.
  `mark follow` — локальный демон: polling `ls-remote`, `--check`/`--run` скрипты, автоматический rollback + pause.

## 6. Журнал работы агента

Требование: каждый шаг агента (Claude Code и других) записывается в git. Это не то же самое, что чекпоинты ветки:
шагов сотни, а история ветки должна оставаться читаемой. Поэтому журнал живёт в отдельном ref.

**Хранение.** `refs/spruce/journal/<session-id>`, один коммит на событие:
- дерево: `event.json` (тип, время, агент, модель, session id, номер шага, данные события);
- первый родитель — предыдущее событие, второй — **снимок рабочего дерева после шага**;
- снимок делается без касания ветки и индекса пользователя: `GIT_INDEX_FILE=.git/spruce/journal.index git add -A`
  → `write-tree` → `commit-tree`. Неизменённые файлы и папки дедуплицируются самим git, так что шаг почти ничего не стоит;
- мета ветки хранит список сессий; squash-коммит в main получает трейлер `Spruce-Journal: <sha>`,
  так что от любой строки в main можно дойти до промптов и шагов, которые её породили.

**События:** `session.start`, `prompt` (текст пользователя), `tool.call` (имя, вход), `tool.result` (выход, обрезанный),
`file.change` (diffstat шага), `message` (ответ агента), `subagent.start/stop`, `compact`, `session.stop`
(плюс полный транскрипт сессии блобом).

**Сбор — через хуки агента.** `spruce agent install claude` прописывает в `.claude/settings.json` хуки
`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `SubagentStop`, `PreCompact`, `Stop`.
Хуки получают JSON на stdin (`session_id`, `transcript_path`, `tool_name`, `tool_input`, `tool_response`) и вызывают
`spruce journal record`. Для скриптов и прочих агентов — тот же `spruce journal record --type ... --json -`
или обёртка `spruce run -- <agent>`.

**Другие агенты.** `spruce agent install <codex|antigravity|pi|cursor|gemini> [--global]` (и `uninstall`) вливает хуки
`spruce agent hook <agent>` в конфиг агента, не трогая чужие записи: бэкап `*.spruce-backup-<время>` рядом,
повторная установка ничего не меняет, `uninstall` возвращает файл к исходному виду. Skill кладётся в
`.agents/skills/spruce/` (или `~/.agents/skills/`), для Antigravity с `--global` — в `~/.gemini/config/skills/spruce/`. Адаптеры (`src/cmd/agents/*.rs`)
переводят payload в общий шаг, а журналирование (ленивый старт ветки, снимки, чекпоинт и push на конце хода)
общее с Claude Code.

| | Claude Code | Codex CLI | Gemini CLI | Cursor |
|---|---|---|---|---|
| конфиг (проект / `--global`) | `.claude/settings.json` / `~/.claude` | `.codex/hooks.json` / `$CODEX_HOME/hooks.json` | `.gemini/settings.json` / `~/.gemini/settings.json` | `.cursor/hooks.json` / `~/.cursor/hooks.json` |
| сессия | `session_id` | `session_id` | `session_id` | `conversation_id` |
| `session.start` | SessionStart | SessionStart | SessionStart | sessionStart |
| `prompt` + план ветки | UserPromptSubmit | UserPromptSubmit | BeforeAgent | beforeSubmitPrompt |
| `tool` + снимок | PostToolUse | PostToolUse (Bash, apply_patch, MCP) | AfterTool (без id вызова) | postToolUse, postToolUseFailure |
| `message` (ответ) | транскрипт + `last_assistant_message` | история + `last_assistant_message` | только последний ответ хода (`prompt_response`) | afterAgentResponse (каждый ответ) |
| `thinking` | транскрипт | история | нет | afterAgentThought |
| `stop`: чекпоинт + push | Stop | Stop | AfterAgent | stop |
| `compact`, `subagent.stop` | PreCompact, SubagentStop | PreCompact, SubagentStop | PreCompress, — | preCompact, subagentStop |
| `session.end` + транскрипт блобом | SessionEnd | SessionEnd (лимит Codex 3 с) | SessionEnd (CLI не ждёт хук) | sessionEnd |

| | Antigravity CLI | Pi |
|---|---|---|
| конфиг (проект / `--global`) | `.agents/hooks.json` / `~/.gemini/config/hooks.json`, именованный набор `spruce-journal` | расширение `.pi/extensions/spruce.ts` / `~/.pi/agent/extensions/spruce.ts` (`$PI_CODING_AGENT_DIR`) |
| сессия | корневой диалог | id сессии Pi |
| `session.start` | SessionStart (при продолжении не приходит) | `session_start` |
| `prompt` + план ветки | PreInvocation с `invocationNum` 0, текст из истории | `message_end` (user) |
| `tool` + снимок | PostToolUse | `tool_execution_end` |
| `message`, `thinking` | история | `message_end` (assistant), история |
| `stop`: чекпоинт + push | Stop | `agent_settled`; в старых версиях — следующий промпт, выход или 3 с простоя |
| `compact`, `subagent.stop` | —, Stop дочернего диалога | `session_compact`, — |
| `session.end` + транскрипт блобом | нет такого события | `session_shutdown` |

**История агента.** У Claude Code, Codex, Antigravity и Pi журнал дополняется из их собственной истории
(`src/native.rs`, читатели в `src/agents/*.rs`): на каждом хуке, в `spruce agent flush` и в `spruce journal resync`, под
тем же замком сессии. История читается целиком и сопоставляется с журналом: сначала по id источника (`data.source_id`, id
вызова инструмента), затем по тому же тексту в том же ходе в порядке появления. Поэтому повтор хука, повторный импорт и
хук рядом с импортом не дают дублей, а два одинаковых сообщения остаются двумя. Недостающее пишется на своё место в
порядке источника, с `data.source = "transcript"` и без снимка. Позиция чтения двигается только после записи событий.
Незаконченная последняя строка ждёт следующего чтения. Чего агент не сообщает (счётчик токенов, цену модели), то
неизвестно, а не ноль: строки `usage` несут список `missing`.

Ограничения: транскрипты Gemini и Cursor только прикладываются к `session.end`, `spruce journal resync` их не читает и
объясняет почему (`unsupported_transcript`). Что проверено на живых клиентах, а что только по документации — таблица в
README, «What is recorded of each agent». Codex запускает новые хуки лишь после
подтверждения в `/hooks`, Gemini спрашивает доверие к проектным хукам. Хуки Cursor пользовательского уровня
запускаются из `~/.cursor`, поэтому проект берётся из `cwd`/`workspace_roots[0]` (в multi-root — только первый корень).
Cursor по умолчанию исполняет и хуки Claude Code из `.claude/settings*.json`: `spruce agent hook claude` распознаёт
его payload (`cursor_version`) и пишет шаг как `cursor`, а если у Cursor стоят свои хуки spruce — молчит, чтобы
шаг не записался дважды.

Поведение:
- `SessionStart`: если checkout не на рабочей ветке — `spruce start` автоматически, сессия привязывается к ветке;
- `PostToolUse`: событие + снимок дерева (только если дерево изменилось);
- `Stop`: чекпоинт ветки (обычный `spruce commit`), один fetch, merge нового main (если чистый), затем ветка, её запись и
  журнал одним атомарным push; так же `finish`. Если remote отверг общий push, ветка с записью идут отдельно, журнал
  отдельно, и пока журнал не принят, вместе их не шлём (`.git/spruce/journals-apart`). Журнал с `mode = "remote"` —
  всегда свой push в свой репозиторий;
- запись шага должна укладываться в ~50 мс; push только на `Stop` или по таймеру; параллельные хуки (субагенты) — через lock.

**Команды:**
- `spruce journal [--session] [--json]` — лента шагов;
- `spruce journal show N` / `diff N` — шаг и его изменения (diff между соседними снимками);
- `spruce restore --step N [PATH…]` — откатить рабочее дерево (или только PATH, точно: лишние файлы под ними
  удаляются, игнорируемые остаются) к состоянию после шага N (undo для агента);
- `spruce journal blame FILE` — какой промпт или шаг породил строку;
- `spruce finish` может предложить черновик описания ветки из промптов сессии.

**Приватность и размер.** В транскриптах бывают секреты и большие выводы:
- выводы инструментов обрезаются (настраиваемо), секреты маскируются по шаблонам;
- `journal.push = all | metadata | none` в `.spruce/config.toml`;
- `journal.mode = normal | local | remote`: где журнал хранится (ниже, «Где хранится журнал»);
- `spruce journal prune` удаляет журналы старых веток (это отдельные refs, коду main это не вредит).

**Раскладка для обмена журналами (решение 2026-12-14).**
```
refs/spruce/journal/<session>                       полный журнал; пишется только там, где работал агент
refs/spruce/journal-meta/<session>                  облегчённая копия для journal.push = "metadata"
refs/spruce/remotes/<remote>/journal/<session>      что есть на remote (как refs/remotes/), обновляют fetch и push
refs/spruce/remotes/<remote>/journal-meta/<session>
```
- **metadata** — параллельный ref, а не переписывание при push: копия строится *инкрементально при push*
  (а не в хуке, чтобы запись шага оставалась быстрой) одним `git fast-import`. Один коммит на событие, дерево —
  только `event.json`, родитель — только предыдущее событие копии. Выбрасываются: события `thinking`,
  `output`/`tool_response` у инструментов, вложения (транскрипт), снимки (второй родитель и поле `snapshot`);
  вход инструмента обрезается до 1 KiB. Сообщение коммита несёт трейлер `Spruce-Journal-Source: <коммит полного
  журнала>` — с него следующий push продолжает. Даты коммитов = время событий, поэтому копия детерминирована:
  пересборка даёт те же sha. Правила маскировки применяются к копии заново (новые шаблоны покрывают старые события).
  Сессии, которые remote уже имеет целиком (push был в режиме `all`), повторно не копируются.
- **Чтение**: `spruce journal`, `serve`, `why` читают полный журнал, а если его нет (или копия ушла дальше —
  коллега переключился с `all` на `metadata`) — копию. `journal diff`/`restore --step` для копии отвечают «нет снимка».
- **push** отправляет только сессии, чей локальный ref отличается от отслеживающего; никогда не форсирует.
- **fetch**: `journal.fetch = all | none`, по умолчанию `all` — склонировал репо, получил и историю работы агентов
  (с `metadata` это дёшево). `spruce clone`/`init` прописывают refspec
  `+refs/spruce/journal*/*:refs/spruce/remotes/<remote>/journal*/*` в `remote.<name>.fetch`, и каждый fetch spruce
  добавляет его явно. Загруженное попадает в отслеживающие refs, а в локальные — только по изменившимся из них:
  новая сессия создаётся, сдвинутая — перематывается вперёд, свою сессию, которая впереди remote, fetch не
  откатывает никогда; если remote сессию удалил, а локальная копия совпадает с тем, что там было, — она удаляется.
- **Кэш прочитанного** (`journal_cache.rs`): `<общий git dir>/spruce/journal-cache/<сессия>.full` и `.meta` (у базы
  `remote` — своя папка внутри неё; `local` кэш не нужен). Файл — коммит, до которого журнал прочитан, байты `event.json`
  каждого шага с его коммитом и контрольная сумма. Отвечает только на коммит, который в нём есть; выросший журнал
  дочитывается, если git подтвердил, что старый конец — предок нового. Остальное читается пачкой: число процессов git не
  зависит от числа сессий. Папка 0700, файлы 0600, не объекты git. Prune удаляет сначала refs, потом файлы; читатель,
  записав файл, ещё раз смотрит на ref и убирает файл, если журнала нет, — поэтому удалённая сессия в кэше не остаётся.
  В safe mode журнал с запрещённым содержимым в кэш не пишется, `safe check --history` смотрит то, что есть только там.
- **prune** `[--older-than 30d] [--dry-run] [--remote]`: сессия удаляется, если каждая её ветка (кроме main и
  событий вне ветки) merged или closed, а последнее событие и конец последней задачи старше порога; открытая или неизвестная ветка держит
  сессию, как и шаг в очереди и шаги, которых нет в копии на сервере. Сессия с пометкой `keep` (её ставит шаг, записанный с `--keep` / `Step.keep`; пометка «липкая» — все
  следующие шаги сессии несут её) не удаляется никогда: это журналы программ, для которых журнал и есть история
  (например, версии модели в Сороке), а не след законченной задачи. Удаляются оба вида refs и файлы состояния во всех worktree. Без `--remote` отслеживающие refs остаются,
  поэтому сессия не возвращается со следующим fetch, пока не изменится на remote. С `--remote` — сначала fetch,
  затем один атомарный push удалений с `--force-with-lease` на каждый ref (удаляем ровно то, что оценили), и только
  после успеха — локально. Успех значит, что на диске ничего не осталось (`local`, `remote`): удаление повторяется около
  двух секунд, затем ошибка `prune_incomplete` называет остаток (для `remote` после `git gc` сверяются все объекты базы с
  достижимыми). Начатая уборка отмечена файлом `prune-unfinished-<источник>`, следующий prune её доделывает; временные
  папки живых процессов не трогает. Отложенный разбор транскрипта (`agent flush` после конца хода) удалённую
  сессию не создаёт заново (у неё нет ни шагов, ни файла состояния). Транскрипт
  сессии разбирает один процесс за раз (хук, `agent flush`, `journal resync`; замок ядра на `journal-<сессия>.flush.lock`
  кончается вместе с процессом): сначала события, потом отметка о прочитанном, поэтому убитый процесс ничего не теряет. `spruce journal stats` — число сессий, событий и объём объектов журналов, не общих с кодом.
- **Журналы уходят сами** (`journal_gc.rs`; оценка общая с ручным prune, `journal_prune::evaluate` и `choose`).
  - *Настройки*: `journal.prune_after = "30d"`, `prune_max_bytes = 0`, `prune_local = false`, `prune_remote_after = 0`,
    `prune_remote_max_bytes = 0`; ноль выключает порог. Ошибка в любой — `bad_journal_prune`, ничего не удаляется.
  - *Что уходит*: только сессии хотя бы с одной задачей, где все merged или closed. Сначала по возрасту (от последнего
    события или конца последней задачи, что позже), потом самые давние, пока объём (как в `journal stats`, без объектов,
    общих с кодом) не войдёт в предел. Предел мягкий: `keep`, открытая или неизвестная задача, ждущий шаг и нечитаемое
    остаются и сверх него.
  - *Локальная копия* в `normal` и `remote` удаляется, только если сервер своего источника прямо сейчас (`ls-remote`)
    отдаёт ровно тот же полный журнал. Отслеживающих refs и metadata мало; сервер молчит — всё остаётся. `local` — только с
    `prune_local`. *Сервер* — только с `prune_remote_*`: один атомарный push с `--force-with-lease` на каждый ref.
    Неактивные источники не трогаются.
  - *Сводка* (`journal_summary.rs`) пишется до удаления, с fsync; не записалась — журнал остаётся. В ней задачи, токены по
    модели, задаче и времени, автор каждой строки (хеши), без текста. Здесь — `<common>/spruce/journal-summaries/`; для
    удалённого на сервере — `refs/spruce/summaries/journal`, в том же push, его получает и новый клон. `usage`, `why`,
    `log` и `branch list --all` отвечают как раньше. Сводка помнит, до какого шага она посчитана: вернувшаяся полная
    копия и продолжение сессии ничего не удваивают.
  - *Гонки*: перед удалением, при остановленных приёме и публикации шагов, заново сверяются версия сессии, очередь и
    записи задач; что изменилось, остаётся (`changed`). Замок `prune.lock` держит и ядро: убитый prune никого не
    задерживает. Прерванную уборку заканчивает следующая.
  - *Когда*: `status`, `start`, `commit` и `serve`, не чаще раза в час на клон (метка `<common>/spruce/journal-prune`;
    первая команда клона только ставит её). Команда читает конфиг и метку и запускает отсоединённого потомка
    `spruce journal prune --auto`; сканирование, подсчёт и сеть — только в нём. Один за раз на все worktree
    (`journal-prune.lock`). Итог — строка в `<common>/spruce/journal-prune.log`, без содержимого шагов; место показывает
    `spruce doctor`.
  - *Место*: объекты git освобождает `git gc`, и не раньше, чем уйдут отслеживающие refs копии на сервере.
- **Очередь шагов** (`journal_spool.rs`). Шаг сначала принимается, потом публикуется. Принятый шаг — один файл в личной
  папке своего источника (`<common>/spruce/journal-spool/`, `journal-local/spool/`, `journal-remotes/<id>/spool/`):
  стабильный id, время, уже замаскированные данные, вложения и имя снимка, чьи объекты к этому моменту записаны.
  Опубликованный — событие журнала с тем же `id`; файл после этого удаляется. Не хватило места, занят замок, процесс
  убит — файл остаётся, и его публикует следующий шаг сессии, любая следующая успешная команда spruce или
  `Repo::journal_replay`. Рабочая копия второй раз не читается, сеть повтор не трогает.
  - *Порядок и однократность*: у шагов сессии номера по порядку приёма; публикует один процесс на источник (замок ядра);
    если сессия ушла дальше, чем была при приёме, id сначала ищется в ней, поэтому остановка между публикацией и
    удалением файла дубля не даёт. Одинаковые шаги с разными id — разные.
  - *Подтверждение*: `queued` возвращается только после fsync файла и папок. На обычном пути fsync нет: убитый процесс
    ничего не теряет, а от выключения питания git-объекты защищены так же, как раньше.
  - *Потери*: файл `reserve` постоянного размера создаётся заранее и переписывается на месте: 64 записи (источник — сам
    файл, сессия, время, вид, причина общими словами), дальше — счётчик и промежуток времени. Не записалось и туда —
    предупреждение. Агента это не останавливает.
  - *Защита*: маскировка, лимиты и safe mode — до первого байта на диске, и ещё раз при повторе: действуют нынешние
    правила. Отказ safe mode в очередь не попадает; шаг, которому отказано при повторе, удаляется и считается потерей.
    `safe check --history` смотрит очередь, запас и снимки в ней.
  - *Снимки* ждущих шагов держат refs `refs/spruce/journal-pending/*` (в базе проекта или источника; никуда не
    отправляются) — `git gc` их не удалит. Сессию с ждущим шагом prune не трогает,
    очередь он не чистит никогда; шаг, опоздавший к уже удалённой сессии, её не возвращает.
- **Где хранится журнал** (`journal.mode`). Раскладка выше — это `normal` (по умолчанию). Ещё два режима держат журнал
  вне git-объектов проекта и вне его remote:

  <!-- journal-example: local -->
  ```toml
  [journal]
  mode = "local"
  ```

  <!-- journal-example: remote -->
  ```toml
  [journal]
  mode = "remote"
  remote = "git@github.com:you/private-journal.git"
  ```

  | режим | где лежит (`<git common dir>/spruce/`) | обмен |
  |---|---|---|
  | `normal` | git-объекты и refs проекта | remote проекта, по `push`/`fetch` |
  | `local` | `journal-local/`: `sessions/<s>/<шаг>/event.json` и вложения, `files/`, `trees/`, `snapshots/` — обычные файлы | никогда |
  | `remote` | `journal-remotes/<источник>/`: отдельная bare-база с теми же refs и форматом | только с `journal.remote`, по `push`/`fetch` |

  - *Выбор до записи.* Хранилище выбирается раньше, чем создан первый объект; неизвестный режим или негодный адрес —
    отказ (`journal_mode`, `journal_remote`, `journal_remote_is_project`, `journal_remote_substituted`), а не откат к
    `normal` или origin. Код и задачи при этом работают как обычно; хук пишет причину в `hook.log` и один раз говорит
    агенту.
  - *`journal.remote` — только из личного конфига*: тот, кто меняет файлы проекта, не решает, куда уходят журналы
    человека. Адрес: абсолютный путь, SSH или HTTPS без учётных данных. Репозиторий проекта не принимается ни под каким
    именем (канонический путь, SSH/HTTPS одного репозитория GitHub, алиас ssh), как и адрес, который `insteadOf`
    уводит в другое место. Аутентификация — дело git; spruce ничего не хранит, а секреты в сообщениях маскирует.
  - *Снимок самодостаточен*: коммит без родителей, `Spruce-Base: <коммит проекта>` в сообщении — только имя, для diff
    первого шага. История проекта на сервер журнала не попадает. В проект не попадают ни полные журналы, ни копии
    `journal-meta`, ни отслеживающие refs, ни трейлер `Spruce-Journal`; refspec-и журнала, которые прописал spruce,
    убираются из `remote.<name>.fetch`, чужие остаются.
  - *Источники.* Каждое хранилище — источник с постоянным id: `normal`, `local`, `remote-<12 hex от sha256 адреса>`.
    Новые сессии идут в активный; старые читаются и восстанавливаются там, где лежат, без переноса и повторной
    публикации. Сессия привязана к источнику, где началась (вместе с отложенным разбором транскрипта): продолжить её
    в другом нельзя (`session_source`), нужна новая сессия. Имя `<источник>:<сессия>` или `--journal-source` нужны,
    только если сессия с таким id есть в нескольких (`ambiguous_session`).
  - *Обмен.* Запись не требует сети. Неудача обмена — предупреждение; неотправленное видно в `spruce journal sources`
    и уходит со следующим обычным обменом, без дублей и без force. Обменивается только активный источник.
  - *Восстановление* из другого источника пишет прежнее дерево в новую сессию активного. Файлы стейджатся в стороне от
    индекса и объектов проекта; если пользователь потом закоммитит их — это обычные файлы проекта.
  - *Перенос без remote.* `spruce journal export | import` передаёт сессии любого источника одним потоком с версией:
    строка JSON и байты на запись, содержимое по id, шаг последним. `journal have` получателя говорит, что у него есть
    (последний шаг с дайджестом цепочки событий, id содержимого), и поток несёт только недостающее. По умолчанию
    источник сохраняется; ничего не пушится. Получатель пересчитывает каждый id, имён-путей не принимает, размеры
    ограничены; разошедшаяся сессия не меняется и попадает в отчёт. Git-хранилища получают те же коммиты шагов, что у
    отправителя, поэтому последующий push и fetch остаются fast-forward. Нечитаемое у отправителя стоит снимка или
    остатка своей сессии (`unreadable`), но не остальных сессий. Приём в partial clone ничего не спрашивает у сервера:
    снимок на незабранном коммите проекта даёт `missing_base`.
  - *Чего режимы не обещают*: опубликованное раньше остаётся опубликованным; имя и описание задачи (первые слова
    промпта при `auto_start`) и чекпоинты кода публикуются как всегда; доступ к репозиторию журнала — забота его
    владельца, шифрования нет.
- **Маскировка**: ключи AWS, токены GitHub/GitLab/Slack/OpenAI/Stripe/npm/Google, блоки приватных ключей (и
  обрезанные), JWT, `Bearer`/`Authorization: Basic|token`, пароли в URL, присваивания `password=`/`api_key:`/
  `*_TOKEN=`/`*_SECRET=` (кроме очевидного кода: `password: String`, `self.password`, `$DB_PASS`), все значения
  `.env`-файлов, которые агент читал или писал. Свои шаблоны — `journal.redact_patterns = [...]` (группа
  `(?P<secret>…)` маскирует только её). Вложения (полный транскрипт) маскируются теми же правилами. Битый шаблон —
  ошибка записи: лучше не записать шаг, чем записать секрет.

## 6a. Pull requests GitHub (`spruce pr`)

Решение d-0014 (2026-12-19). Единственное место, где spruce говорит с API хостинга, и то необязательно: всё идёт
через `gh` пользователя (его логин; spruce не хранит токенов). Остальные команды работают без него. GitLab через
`glab` — возможно, позже.

- **adopt** `<n> [--remote R] [--name N]`: голова PR (`refs/pull/<n>/head`, один полный refspec с `--no-prune`, так
  что fetch больше ничего не трогает) становится задачей `pr-<n>`, как `branch adopt`: описание = заголовок и
  тело PR, ветка и мета публикуются. В мете `pr = {host, repo, number, url, author, head_repo, head_branch}`, затем
  сразу `sync`.
- **open** `[<task>] [--remote R] [--title] [--body|--body-file] [--draft] [--base]`: PR идёт в репозиторий remote
  `R` (по умолчанию origin). Если `gh repo view --json viewerPermission` говорит, что пушить туда можно
  (ADMIN/MAINTAIN/WRITE), ветка задачи пушится туда (в origin — CAS, как обычно); иначе (или если push отказан) —
  fork: уже настроенный remote `fork` берётся как есть, иначе `gh repo fork --remote=false` (если fork уже есть, gh
  его и вернёт) и push **по URL** fork, без нового remote в конфиге клона; схема URL — как у remote апстрима (ssh
  `git@<тот же host или алиас>:<login>/<name>.git`, если он ssh, иначе https), чтобы подошла настроенная
  авторизация. Нельзя ни пушить, ни форкнуть — ошибка `cannot_fork`: «you cannot push to {repo} and it cannot be
  forked ({причина от gh}); ask the owner to allow forks of {repo} or to give you write access». Пушится **только код**: один refspec `<head>:refs/heads/<task>`, `--no-follow-tags`; журнал и
  прочие refs spruce в fork и в `pr open` не уходят никогда. `gh pr create`: заголовок — первая строка описания,
  тело — остальное; тело кончается одной строкой `made with spruce`. В мету — `pr` с `remote` (имя remote или URL
  fork), куда пушили: следующий `spruce push` задачи пушит её код и туда (та же ветка), и PR обновляется. Записи
  (мета с `pr`) идут туда же, куда всегда идут записи задачи; если этот remote их не принимает (origin, куда
  пушить нельзя) — остаются локально.
- **Записи только локально**: `Options.local_records` (для программ со своими записями, например CM, и для клонов
  чужих репозиториев): на remote уходит только код (`refs/heads/*`); мета задач (с `review.toml`, `pr.toml`), марки,
  локи и журналы пишутся в локальные refs и не пушатся, а fetch их не зеркалирует и не удаляет.
  То же из конфига: `records = "local"` (раздел 12), читает сама библиотека в `Repo::open`.
- **Хосты**: ssh-алиас в URL remote (`git@github-work:o/n.git`, Host из `~/.ssh/config`) разрешается через
  `ssh -G <алиас>` (читает конфиг, никуда не соединяется) в настоящий `hostname`; remote без хоста (путь) —
  через `gh repo view --json nameWithOwner,url`.
- **sync** `[<task>]`: вся дискуссия PR — в `pr.toml` рядом с `review.toml` в мета-коммите задачи, поэтому едет на
  remote с остальными записями: тело, комментарии, ревью с вердиктом, комментарии к строкам (path, line,
  original_line, side, commit, reply_to, review), тип автора (`author_type`: User, Bot, ... — `user.type` GitHub;
  у комментариев, ревью и комментариев к строкам), review decision PR (GraphQL `reviewDecision`), события (метки, назначения, запросы ревью, смены состояния —
  из timeline), CI (check runs и статусы головы, последнее состояние по id), коммиты PR с авторами. Только REST
  через `gh api --paginate`. Второй sync добавляет только новое (ключ — id GitHub; правки текста обновляют запись).
  Текст сначала проходит `redact` (правила журнала и `journal.redact_patterns`).
  **Вложения**: картинки и файлы по ссылкам из текстов (`<host>/user-attachments/...`, `*.githubusercontent.com`)
  качаются через `gh api <url>` и лежат блобами в мета-коммите: `pr-file-<sha256>.<ext>` (плоско, рядом с
  `pr.toml`: дерево меты остаётся плоским, его переносит каждый следующий мета-коммит). В `pr.toml` — URL без
  query (подписанные URL несут там токен), `fetched`, `path`, `sha256`, `size`. Предел: 10 MiB на файл, 50 MiB на
  задачу; больше или не скачалось (вложения приватных репозиториев требуют сессии браузера) — остаётся URL,
  `fetched = false` и `reason`; sync из-за этого не падает. `too_big`/`over_task_cap` не перекачиваются, прочие
  отказы — пробуются в следующий sync.
  **Вердикты**: новое ревью GitHub `CHANGES_REQUESTED` становится записью `request_changes` в `review.toml`
  (автор `github:@login`, head = коммит ревью), `APPROVED` — `approve`. Дальше правила spruce: запрос открыт, пока
  голова та же и его не сменило более позднее одобрение (ready его не снимает); порядок вердиктов из PR — по их
  времени, а не по времени sync; `spruce review` и `spruce status` его
  показывают. Запрос на текущую голову снимает ready, как `spruce review --request-changes`.
- **reply** `[<task>] [--to <id>] --body <text>`: комментарий к PR; с `--to` на комментарий к строке — ответ в его
  ветке обсуждения (GitHub отвечает только корню ветки — его spruce и находит); на обычный комментарий — новый
  комментарий с цитатой. Затем sync.
- **merge** задачи с PR: перед посадкой последний sync (не при `--dry-run`, офлайн и `local_only`; недоступный
  GitHub посадку не останавливает), затем трейлеры `PR: <owner>/<repo>#<n>` и по одному `Co-authored-by: Name
  <email>` на каждого автора коммитов PR (из `pr.toml`; нет email — `<id>+<login>@users.noreply.github.com`; сажающий
  не попадает). Библиотека: `MergeOpts.gh` включает sync; `Repo::pr_trailers(task)` отдаёт те же трейлеры программе,
  которая сажает копию ветки сама (CM сажает `cm/land-<name>` без меты).
- **Видимость**: `why FILE:LINE` называет PR задачи и комментарии к этой строке; `why FILE` — PR задач;
  `log` помечает коммиты `#<n>`; `search` ищет и в дискуссиях (`--type pr`; в `all` тоже); `pr show <task|commit>
  [--files DIR]` — дискуссия по времени, вложения списком (`--files` выписывает их в DIR); `pr list` — открытые
  задачи с PR и состояние на момент последнего sync.
- **attach** `<commit> <n|url>`: дискуссия PR для коммита, посаженного до `spruce pr` или мимо него: в мету задачи,
  которая его посадила (`merged_as`), а если такой нет — в новую пустую задачу `pr-<n>` со статусом merged.

## 6b. Демон fsmonitor

Встроенный демон git (`core.fsmonitor`, macOS/Windows) ускоряет `status` и снимки журнала, но может зависнуть:
на Mac после нескольких дней «watching», а FSEvents до него не доходят, и каждый запрос ждёт его сокет вечно
(`git status` > 15 с против 0,05 с без него); `git fsmonitor--daemon stop` его не останавливает. Поэтому:

- **Когда включать**: `worktree.fsmonitor = "auto"` (по умолчанию) включает его в новом worktree только для
  репозиториев с ≥ 20 000 отслеживаемых файлов (число записей из заголовка индекса); `true`/`false` — как раньше.
- **Срок**: команды git, которые могут ждать демона (`status`, `diff`, `ls-files`, `add`, `commit`, `update-index`,
  `checkout`, `switch`, `merge`, `reset`, `stash`, `worktree`, `restore`, `rm`, ...), идут через одно место
  (`Git::output`) со сроком `[git] timeout_secs` (20 с; 0 — без срока). По истечении срока спрашивается
  `core.fsmonitor`: выключен — команда просто долгая, ждём дальше. Включён — процесс git убивается, демон этого
  worktree останавливается (`git fsmonitor--daemon stop` не дольше 5 с, затем на macOS SIGTERM процессу git,
  который держит `fsmonitor--daemon.ipc` этого worktree, по `lsof`), `index.lock`, оставленный убитым процессом,
  удаляется, и команда повторяется один раз с `-c core.fsmonitor=false`, если это безопасно: чтение — всегда;
  `add`/`commit`/`update-index` — если индекс и reflog HEAD не менялись; остальные — только если не было ни их
  `index.lock`, ни изменений индекса, HEAD, `MERGE_HEAD`, `ORIG_HEAD`, `worktrees/`; иначе ошибка `git_timeout`
  («проверьте `git status`»). Одна строка предупреждения на stderr (библиотека копит их: `fsmonitor::take_warnings`).
- **Сеть** (`fetch`, `push`, `pull`, `clone`, `ls-remote`) всегда идёт с `-c core.fsmonitor=false` и без срока:
  зависший демон её не держит, а большая передача не обрывается.
- **Уборка**: `worktree remove`/`prune` останавливают демон удаляемого worktree. `spruce doctor` показывает демоны
  пользователя (macOS: `ps` + `lsof`) и утёкшие — чей сокет (или рабочая папка) исчез; `--fix` шлёт им SIGTERM.

## 6c. Worktree законченных задач уходят сами (d-0017)

Отдельные `target/` в каждом worktree заполнили диск: `spruce worktree prune` был, но его никто не запускал.

- **Какие уходят**: только worktree, которые сделал spruce (`spruce start --worktree`, `worktree add`, `agent run`
  пишут имя задачи в `<git dir worktree>/spruce/made-for`; у старых worktree признак — путь по шаблону
  `worktree.dir`). Чужие (CM и другие программы) и главный worktree не трогаются никогда. Задача (ветка в worktree,
  иначе имя из `made-for`: `spruce merge` изнутри оставляет worktree отсоединённым на main) влита или закрыта не
  меньше `worktree.prune_after` назад (`"24h"`; `"0"` — выключено); конец задачи — время последнего мета-коммита
  или более позднего сдвига HEAD worktree (его reflog). `git status` чистый (без опциональных блокировок, чтобы не
  задеть `index.lock` агента); в HEAD нет коммитов, которых нет ни на remote, ни в main, ни в записи задачи;
  после конца задачи не менялся ни один файл вне путей классов `cache` и `hidden` (классы путей, 6e: `[paths] rules`,
  `worktree.copy`, встроенные `target/`, `node_modules/`, ...; функция `cache_rules`). Ещё остаются: текущая папка,
  заблокированный worktree (`git worktree lock`). Локальная ветка уходит вместе с worktree, если стоит на последней
  голове задачи (или позади); запись задачи и её журнал остаются.
- **Когда**: `spruce status`, `start`, `commit` и `spruce serve` (раз в 10 минут) смотрят не чаще раза в час:
  метка времени `<общий git dir>/spruce/worktree-prune`. Проверка дешёвая — конфиг, список
  `<git dir>/worktrees` (нет связанных worktree — ничего не делаем) и чтение метки, без процессов git. Если пора,
  команда пишет метку и запускает отсоединённого потомка `spruce worktree prune --auto` (своя группа процессов,
  stdin/stdout/stderr в /dev/null, без переменных `GIT_DIR`/`GIT_INDEX_FILE` хука) и не ждёт его: удаление
  большого `target/` может длиться долго, а команда не должна ни замедляться, ни падать. Потомок без fetch, один
  за раз (`worktree-prune.lock`), в журнал операций пишет только удалённые ветки (сканирование всех веток
  захватило бы то, что сделала команда рядом), каждое удаление — строкой в `<общий git dir>/spruce/worktree-prune.log`.
- **Руками**: `spruce worktree prune` удаляет по тем же правилам сразу, без возраста; `--dry-run` показывает, что
  уйдёт (и когда ушло бы само), и почему остаётся каждый другой worktree (`kept[].kind`: `not_spruce`, `current`,
  `locked`, `open`, `no_task`, `fresh`, `dirty`, `unsaved`, `touched`, `missing`).
- **Условное удаление**: `spruce worktree remove NAME --if-touched TIME` (RFC 3339 или unix-секунды) отказывает
  (exit 4, `touched`), если какой-то файл вне путей-кэшей изменился позже TIME; `--if-head SHA` — (exit 4,
  `head_moved`), если HEAD уже не SHA. Условия действуют и с `--force`: программа, которая посмотрела на worktree
  и потом удаляет его, не гоняется с живым агентом. Идея — `stale_purge` и `rm --if-touched` из ovnfs (MIT).

## 6d. Команда во временном worktree (`spruce run`, решение d-0016)

Проверить закоммиченное состояние, не трогая грязное дерево, или показать, что новый тест падает на базе и
проходит на голове, — нужен чистый checkout, который исчезает сам.
`spruce run [--rev R] [--take R:PATH]... [--keep] [--json] -- CMD ARGS`:

1. `git worktree add --detach` в коммит R (по умолчанию `HEAD` текущей задачи — только закоммиченное) рядом с
   остальными worktree (`worktree.dir`), имя `run-<sha>-<случайное>`. Сразу `git worktree lock --reason
   "spruce run (pid N)"`: обычный `git worktree remove` его не трогает.
2. Каждый `--take R2:PATH` — `git restore --source=R2 --staged --worktree` для PATH от корня (файл или папка;
   R2 — коммит, ветка, задача, `main`); чего нет в R2 под PATH, удаляется. Ревизии разрешаются до создания
   worktree: ошибка в них (`unknown_commit`, `bad_take`, exit 2) ничего не оставляет.
3. Подготовка, как у `spruce start --worktree` (`worktree::prepare`: кэши клонируются copy-on-write, правила языков,
   классы путей); неудачный шаг — строка на stderr, не ошибка.
4. CMD запускается без shell в папке worktree, соответствующей текущей (иначе в корне), stdin/stdout/stderr — те же.
5. Сигналы: SIGTERM и SIGHUP spruce пересылает CMD; SIGINT и SIGQUIT — только если их прислал процесс (с терминала
   они приходят CMD сами: он в той же группе процессов). spruce ждёт конца CMD, затем удаляет worktree
   (`worktree remove -f -f`, иначе `rm -rf` + `worktree prune`). С `--keep` worktree остаётся (lock снимается) и
   печатается его путь.
6. Exit code — код CMD; 128 + N, если его завершил сигнал N; 127, если CMD не запустился.
7. `--json`: одна строка после вывода CMD — `rev` (коммит), `rev_name`, `takes` (`rev`, `commit`, `path`), `dir`,
   `exit`, `seconds`, `kept`, `command`. Журнал: одно событие `run` с тем же объектом в `data`; сессия —
   `SPRUCE_SESSION`, иначе последняя сессия текущей задачи, иначе `spruce-run`.
8. Если spruce убит SIGKILL, worktree остаётся запертым. `spruce worktree prune` (и фоновый `prune --auto` из
   6c) сначала смотрит запертые worktree `spruce run`: pid из причины lock жив (`kill -0`) — worktree в `kept`
   с `kind = "running"`; мёртв — worktree удаляется сразу, без возраста `worktree.prune_after` (`--auto` пишет
   строку в `worktree-prune.log`). Остальные правила 6c их не трогают (они заперты). Оставленный `--keep` —
   обычный detached worktree без `made-for`: правила 6c считают его чужим (`not_spruce`), он остаётся до
   `spruce worktree remove`.

Идея — `ovnfs run --rev --take` (MIT); код свой.

## 6e. Классы путей (d-0015)

Раньше три списка говорили, что такое путь: `worktree.copy` (что клонировать в новый worktree),
`journal.snapshot_ignore` (что журнал не снимает) и правила `redact`. Новый worktree получал `target/`, но не `.env`,
и агент не мог там запустить приложение. Теперь первые два заменяет один упорядоченный список правил:

```toml
[paths]
rules = ["source config/dev.env", "local config/*.yaml", "cache .cache/", "hidden scratch/"]
```

- **Правило** — `"<класс> <шаблон>"`; шаблон — glob в духе `.gitignore` (`/` в конце — только папки, `/` в начале или
  в середине — от корня) или предикат `secret`: `.env`, `.env.*`, `*.env`, `.envrc`, `*.pem`, `*.key`, `*.p12`,
  `*.pfx`, `*.jks`, `*.keystore`, `id_rsa*`, `id_dsa*`, `id_ecdsa*`, `id_ed25519*`, `.npmrc`, `.pypirc`, `.netrc`,
  `.git-credentials`, `.htpasswd`, `credentials.json` и папки `.aws`, `.ssh`, `.gnupg`, кроме `*.example`, `*.sample`,
  `*.template`, `*.dist`, `*.pub`. Отрицаний (`!`) нет: исключение — правило другого класса раньше.
- **Классы**: `cache` — игнорируемые папки сборки и зависимостей (`target`, `node_modules`, `.gradle`, …): клонируются
  copy-on-write в новый worktree, в снимки не попадают; `local` — игнорируемые файлы этой машины (`secret`, `.env*`,
  кроме примеров): копируются в новый worktree, в снимки журнала не попадают и потому не уходят с журналом на remote;
  `hidden` — не копируются и не снимаются (`.venv`, `__pycache__`, `.DS_Store`, …); `source` — всё остальное, как
  раньше.
- **Порядок**: сначала `paths.rules` проекта, затем старые ключи (`worktree.copy` — `cache /<имя>`;
  `journal.snapshot_ignore`, если конфиг его задаёт, — `hidden <имя>/` или `cache`, если так говорит встроенное
  правило), затем встроенные (`local secret`; `hidden .venv/ .env/ __pycache__/ .pytest_cache/ .mypy_cache/
  .ruff_cache/ .tox/ .DS_Store Thumbs.db`; `cache target/ node_modules/ .gradle/ .next/ dist/ vendor/`). Побеждает
  первое совпавшее. Путь смотрится сверху, как в `.gitignore`: первая папка на пути, чьё первое правило — не `source`,
  отдаёт свой класс всему, что ниже; иначе — первое правило самого пути; иначе `source`.
- **Отслеживаемое**: путь, который есть в git, при копировании всегда `source` (git его и так выписывает) и остаётся в
  снимках (правило, совпавшее с ним или с его папкой, для него не действует). Отслеживаемый путь класса `local` —
  предупреждение `spruce doctor`.
- **Новый worktree** получает из главного то, что `git ls-files --others --ignored --exclude-standard --directory`
  там перечисляет (папка, игнорируемая целиком, — одна запись), плюс имена `worktree.copy`, если класс — `cache`
  (клон папки) или `local` (копия); никогда поверх того, что в нём уже есть, и никогда не создавая папку, которой в нём
  нет (вне его sparse-путей). В `--json` — `prepared.cloned` и `prepared.copied`.
- **Снимки**: в процессе — проверка новых путей при обходе; через git — `ls-files --others` по частному индексу и
  исключающие pathspec для того, что правила убирают (на один процесс git больше). Набор правил входит в имя частного
  индекса.
- **`spruce explain PATH [--json]`** — класс, правило (на самом пути или на его папке) и откуда оно: встроенное,
  строка `.spruce/config.toml`, личный конфиг, старый ключ; отслеживается ли путь, игнорирует ли его git, получит ли
  его новый worktree, попадёт ли он в снимки. Неразбираемое правило — ошибка `bad_path_rule` (worktree и снимки его
  пропускают).
- Идея — из ovnfs (stencil-hq/ovnfs, MIT): `rules/rules.go`, `rules/secret.go`, `ovnfs explain`; код свой.

## 6f. Траектории агентов (`call`, `model`; решение «trajectory events», trajectory#01)

Программа, которая ведёт агента (CM), пишет в сессию Запуска два вида событий без снимка: `call` — один вызов
инструмента, один раз, когда он кончился (или когда кончился его ход без него), и `model` — один запрос к модели, о
котором сообщил агент. В `data.trajectory` лежит только это (формат 1, `journal_trajectory::FORMAT`):

- общее: `format`, `family` (настоящее семейство агента), `model` (`null` — модель неизвестна, своя группа);
- `call`: `id` (id вызова от агента; повторные события одного id — один вызов: раннее `start`, конец, если он был,
  свежие известные поля), `start` (порядок начала в сессии, с 1), `op` (вид вызова ACP: `read`, `edit`, `delete`,
  `move`, `search`, `execute`, `fetch`, `think`, `other`), `file` (`file_identity`: 16 hex SHA-256 пути
  относительно корня слота, `.`/`..` разрешены), `done`, `ok`, `timed_out` (`null` — неизвестно), `limit`
  (`limited`, `unlimited`, `unknown`; отсутствие лимита — `unknown`), `bytes` (байты UTF-8 результата, `null` —
  неизвестно);
- `model`: `fixed_tokens` — системный промпт плюс схемы инструментов, только когда агент дал их отдельно; из
  общего входа или чтений кэша не выводится никогда.

Ни промпт, ни аргументы, ни пути, ни вывод, ни содержимое файлов туда не попадают, поэтому и в статистике их нет;
неизвестные поля не копируются. История, номера шагов и restore этих событий не видят. Событие неизвестного
формата или с битыми данными пропускается (`skipped`), остальное считается.

Метрики (`journal_trajectory`; CM считает ими же): **edit → read** — успешные правки известного файла, за которыми
в порядке начала в том же Запуске сразу идёт чтение того же файла (числитель) из всех таких правок (знаменатель);
любой вызов между ними рвёт пару; **таймауты** — отдельно истёкшие, с явным лимитом, явно без лимита и с неизвестным
лимитом; **байты результата** — медиана и p90 по отдельным вызовам (пустой результат — 0, неизвестный размер не
идёт), индекс `round((n-1)*q)` отсортированных значений, по объединённым вызовам всех Запусков группы; **fixed
tokens** — медиана по запросам, где они известны. У каждой метрики — размер выборки; нет данных — `null`, ноль —
настоящий ноль. Группы — по семейству и модели.

`spruce journal stats [--days D] [--now TIME] --json` оставляет все прежние поля и добавляет `trajectory_format`
и `trajectory`: `sessions`, `runs` (статистика каждой сессии с событиями траектории, с выборками для точных
квантилей) и `periods` — `[now-2D, now-D)` и `[now-D, now)` по времени первого события сессии, с числом сессий
(покрытие: `runs` из `sessions`) и группами обоих периодов с разницей (`delta`, процентные пункты для доли; `null`,
когда группы нет в одном из периодов). Совместимость: старые журналы без этих событий читаются как непокрытые,
ничего не угадывается; `spruce journal record` 0.8.0 уже пишет такие события, поэтому Машинам новый `spruce` не
нужен; публичные типы прежние, только новые модули `journal_trajectory`, `journal_trajectory_stats` и функция
`journal_prune::stats_cmd_at`.

## 7. Уровни принуждения

Голый git-сервер чужие правила не исполняет, поэтому два режима:

**Уровень 0 — любой remote (GitHub, GitLab, папка).** Правила соблюдает клиент. Обойти можно (`git push origin x:main`),
но `spruce verify` найдёт нарушения: коммиты в main без трейлеров или меты, марки, сдвинутые назад, неподписанные merge
от агентов. `verify` можно запускать в CI или хуком у себя.

**Уровень 1 — свой сервер.** Пока не планируется (решение 2026-12-16): вместо него — уровень 0, настроенный как
следует (README, «Protecting main»: защита `main` на хостинге, `spruce verify` в CI через `action.yml` или
`docs/ci.md`). `spruce hook install` ставит `pre-receive` в bare-репо (ssh/git-shell), либо `spruce serve`
(smart-HTTP через `git http-backend` + тот же валидатор + веб-UI). Сервер отказывает:
- в push в main, если это не корректный squash от открытой ветки с совпадающей метой;
- в merge от агента (личность — ssh-ключ/токен из `.spruce/people.toml`);
- в merge без approve владельцев путей (`.spruce/owners`);
- в сдвиге марки назад, кроме явного rollback.

## 8. Что переносится из Oak, а что нет

| Oak | spruce |
|---|---|
| ветка = задача, описание, ready, close/reopen, finish | ✅ мета-refs |
| безымянные чекпоинты, без staging/stash/rebase | ✅ |
| main только на «сервере», squash-only | ✅ ур.1 жёстко, ур.0 по соглашению + `verify` |
| merge dry-run, конфликты, ours/theirs | ✅ `merge-tree`, `checkout --ours/--theirs` |
| marks, mark log, follow, rollback | ✅ мета-refs + локальный раннер |
| агенты push, люди merge | ✅ ур.1; ур.0 — подписи + `verify` |
| path owners / write-права | ✅ `.spruce/owners`, approve в мете, ур.1 |
| **скрытые от чтения папки** | ❌ в git невозможно |
| encrypted paths | ❌ не нужно (см. цели) |
| большие файлы без LFS | ⚠️ позже: CDC-чанки как git-блобы (pointer-файл + `refs/spruce/chunks`), дедуп между версиями |
| retention | ❌ история неизменяема |
| webhooks | ур.1 (`serve`); иначе polling `ls-remote` |
| Pages | ⚠️ позже: `serve` раздаёт статику с марки |
| `--json`, exit codes, `recommended_next_commands`, skill, AGENTS.md | ✅ с первого дня |
| — (в Oak нет) | ➕ журнал каждого шага агента со снимками дерева и откатом к шагу |
| import/export, интероп с git | ✅ бесплатно — это и есть git |

## 9. Exit codes (как в Oak)

0 ok · 1 ошибка · 2 usage · 3 lock, повторить · 4 есть незакоммиченные изменения · 5 конфликт · 6 сеть/auth ·
7 merge-прогноз не подтверждён · 8 проверка целостности не дала результата.

## 10. Архитектура

`spruce serve` — встроенный веб-просмотрщик (HTML/CSS, без JS и зависимостей): обзор, история main, ветки с diff и метой, журнал агента по шагам со снимками, файлы. Данные читаются из git на каждый запрос.
Права решаются один раз на запрос (`auth.rs`), до открытия репозитория, по сокету и `Host`: прямой loopback с локальным
`Host` — без входа; через HTTPS-прокси той же машины (`--public-url`) — вход одноразовым кодом из stderr (10 минут, одна
сессия на 8 часов, всё в памяти процесса); прямой HTTP из сети не входит никогда. `--public-read` даёт гостям только чтение.

Один бинарь `spruce`, работает поверх системного `git` (нужен ≥ 2.38 ради `merge-tree --write-tree`). Своей базы нет:
локально только кэш, источник правды — refs на remote. `serve` и `hook` — подкоманды того же бинаря.

## 11. План

Порядок работ после MVP — по целям из раздела 0 (всё сделано 2026-12-13):
- журнал: ветка создаётся лениво (по первому изменению файлов, а не по вопросу), снимки только после пишущих
  инструментов, последний ответ хода, импорт промптов из транскрипта;
- worktree: `spruce worktree add/list/remove/prune`, CoW-клон кэшей сборки, fsmonitor, `spruce agent run`;
- история: `spruce why FILE:LINE` (строка → шаг → промпт), `revert` задачи;
- `serve`: активные worktree и агенты.

Исходный план:

1. **MVP:** раскладка refs, `init/clone`, `start`, `commit`, `desc`, `push`, `pull`, `status --json`, `diff`, `ready`,
   `finish`, `merge` (+dry-run), `close/reopen`, `branch list/show`, `conflict`, `switch`, `worktree`, exit codes, skill.
   Журнал агента: `journal record`, хуки Claude Code, снимки, `journal`, `restore --step`.
2. `verify`, `revert`, `branch wait/review`, `ls/cat --remote`, `sparse`, `log` с трейлерами. Sparse сделано
   (2026-12-16): `clone --path` (partial clone `--filter=blob:none` + cone), `sparse list/set/add/disable`,
   наследование путей новыми worktree (`--path`, `--full`); коммиты, pull, снимки журнала, `restore --step`, `undo`
   работают с полным деревом. `--shallow` не делаем: `why`, `verify`, merge-base стеков и `revert` читают историю,
   а partial clone и так не тянет содержимое файлов.
3. Marks + `mark follow`. Сделано (2026-12-16): `spruce mark create/move/rollback/pause/resume/log/show/list/delete`,
   мета-коммиты `refs/spruce/marks/<m>` + `refs/marks/<m>` одним CAS-push, проверка марок в `verify`, op log/undo;
   `mark follow` / `mark watch`, марки во viewer (`/marks`, `/mark/<m>`) и в Python-биндингах. Не сделано:
   `follow --match/--jobs`, вебхуки.
4. `hook install` / `serve` (уровень 1), people/owners/approve, подписи.
5. Чанки для больших файлов, веб-UI в `serve`.

## 12. Решения

- Язык — **Rust**, git вызывается как subprocess (нужен git ≥ 2.38).
- Журнал по умолчанию пушится **целиком** (`journal.push = "all"`) и **загружается** при fetch/clone
  (`journal.fetch = "all"`); облегчённый режим — `journal.push = "metadata"` (раздел 6).
- Что именно писать в журнал (ответы агента, рассуждения, вывод инструментов, полный транскрипт) — **опции в
  `.spruce/config.toml`**; личные переопределения — в `.git/spruce/config.toml` (не коммитится).
- Репозиторий может не держать файлов spruce в дереве (2026-12-21, для CM): когда в main нет `.spruce/people.toml`
  или `.spruce/verify.toml`, `verify` читает `<git common dir>/spruce/people.toml` и `.../verify.toml`; файл в main
  всегда главнее, локальный тогда не читается. Команды, которая пишет `verify.toml`, нет: правят руками. Строки
  merge-драйверов можно держать в `<git common dir>/info/attributes` вместо `.gitattributes` (git читает их при
  любом merge в этом репо; клон их не получает). Журналы локальны при `journal.push = "none"` в личном конфиге.
- **`records = "remote" | "local"`** (2026-12-22; `.spruce/config.toml` или личный конфиг, личный главнее). `local` —
  то же, что `Options.local_records`: на remote идёт только код, fetch не трогает `refs/spruce/{branches,marks,locks}`
  и `refs/marks`, refspec журналов (записей — в любом режиме) убираются из `remote.<name>.fetch` уже в `Repo::open`, то
  есть первой же командой после переключения, без fetch. `Options.local_records: true` действует при любом
  конфиге. Отличие одно: `journal.mode = "remote"` независим, свой журнальный репозиторий обменивается и при
  `records = "local"` (при `Options.local_records` — нет, как раньше).
  - `<common>/spruce/records-local` — пометка «записи этого клона могут отличаться от remote»; ставится при открытии с
    `local` и когда fetch нашёл remote опустевшим. Пока она есть, клон локален во всех worktree, что бы ни говорил
    конфиг: переключение назад и старая ветка без настройки ничего не публикуют и не удаляют. Снимают её только
    `spruce records publish --yes` (CAS-push; разошедшиеся — `--diverged ours|theirs`) и `spruce records discard --yes`.
  - При `remote` (2026-12-22) fetch не пишет в рабочие refs: версии remote ложатся в
    `refs/spruce/remotes/<remote>/records/{branches,marks,locks,targets}/`, и сравниваются три версии каждой записи
    (марка вместе с её `refs/marks/*` — одна запись): последняя подтверждённая remote, здешняя и полученная. Менялось
    только там — берётся; только здесь — ждёт отправки; одинаково — подтверждено; по-разному — конфликт: здешняя
    остаётся, чужая закреплена в `refs/spruce/remotes/<remote>/conflicts/`, ни одна не уходит, решает человек
    (`spruce records publish --diverged ours|theirs | discard`). Неудачный fetch ничего не подтверждает.
  - Подтверждённое состояние (коммит, «нет на remote» или неизвестно), ожидающие, удаления и конфликты лежат в
    `<common>/spruce/records/<хеш имени remote>.json` под замком `<common>/spruce/records.lock`; другой адрес remote
    делает базу неизвестной. В старом клоне база неизвестна: запись, которой нет на remote, остаётся здесь и сама не
    уходит.
  - Ожидающие уходят после любого успешного push spruce (или `Repo::push(&[])`), каждая с lease на подтверждённую
    версию. Не уходят сами: `Adopt::push = false`, записанное с `Options.local_records`, неизвестное старого клона.
  - Опустевшим remote считается, если пропали две и больше подтверждённых записи и на remote не осталось ни одной (вообще или этого вида), или пропали 10 и больше и
    это больше половины. Тогда они остаются, клон становится локальным, человек получает предупреждение. Меньшее —
    обычное удаление.
- Журнал хранится по сессиям: `refs/spruce/journal/<session-id>`, ветка записывается в каждое событие
  (одна сессия может пройти через несколько веток).
- Чекпоинты: сообщение задаётся `checkpoint.message`, по умолчанию пустое.

## 13. Открытые вопросы

1. Revert: напрямую в main или через ветку?
2. Ревью-комментарии хранить в мете (в Oak их нет)?
