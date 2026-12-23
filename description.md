spruce push --dry-run показывает, кому и что уйдёт

`spruce push --dry-run` показывает, кому и что уйдёт при отправке.

Сейчас у `push` есть только `--force`. Одна отправка собирает ветку, её карточку, записи, отметки и журналы, а итог зависит от сочетания `records`, `journal.mode` и `journal.push`. Заранее его не видно.

Что нужно:
- Ничего не отправляя, показать адресата, ветки и коммиты, служебные записи и журналы, объём.
- По журналам сказать простыми словами, есть ли в них тексты запросов, ответы агента, вывод команд, снимки файлов. Определять по тем же данным, которые уйдут, а не по настройкам.
- Отдельно выделить то, что уходит в открытый репозиторий впервые. Согласовать с Запросом 396 (`publicjournal`).
- `--json` с теми же данными, чтобы CM мог показать их перед первой отправкой.
- То же для `finish` и `merge`: они тоже отправляют.
- Тест: предпросмотр совпадает с тем, что настоящая отправка положила на сервер, во всех режимах журнала.

## Criteria

This Request has no Draft and no Spec: it went straight to this Ticket. Before you change code, write the Done criteria you work to, from the text above, in `## Criteria` of your Report: the review reads them as this Ticket's criteria. When the text is too unclear to write them, say so in `## Gaps` and change nothing.