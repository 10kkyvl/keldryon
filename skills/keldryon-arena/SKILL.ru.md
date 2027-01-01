---
name: keldryon-arena
description: Проверка гонки Keldryon в реальном времени, размещения, передачи матча и однократного начисления.
license: Apache-2.0
---

# Выделенный сервер

Для Keldryon `vX.Y.Z` проверь тег сервера и наличие `SHA256SUMS` в [выпуске GitHub](https://github.com/10kkyvl/keldryon/releases). Используй [пакеты SDK](https://10kkyvl.github.io/keldryon/ru/docs/packages/), `docs-ru.md` и `skills-ru.zip` одного выпуска. Если пакеты ещё не готовы, используй исходники того же коммита.

Начни с [правил гонки](https://10kkyvl.github.io/keldryon/ru/docs/arena/). Проверяй отдельно автономный процесс и назначение матча через базу данных. Используй только изолированные локальные процессы и тестовых игроков.

1. Выполни `cargo build --locked` и `python3 -B tools/arena.py`. Проверь два места WebSocket, одноразовые билеты и шаг симуляции. Для нагрузки используй `python3 -B tools/arena.py --isolation`.
2. Сверь docs/dispatch.md, api/dispatch.json и tools/scenarios/dispatch.py. Доверенный диспетчер передаёт назначение через стандартный ввод. Не принимай исполняемые файлы от игроков и не помещай серверный ключ в клиент.
3. С утилитами PostgreSQL 16 проверь `python3 -B tools/match_cost.py` и `python3 -B tools/cluster.py`. Убедись, что повтор не выдаёт вторую награду, а вывод узла останавливает новые назначения.

Отдельно опиши результат игрового процесса, наблюдения клиентов и записи в базе. Не переноси локальные замеры на рабочий сервер.

Бронь места в v2 действует только в гостевой комнате. Для Sparks и Stride используй `python3 -B tools/match_recovery.py` с локальной PostgreSQL. У Arena отдельный порядок назначения сервера и записи результата.

Проверь `python3 -B tools/arena_clients.py --engine godot` на PostgreSQL 16 со всеми пятью клиентами. При потере ответа на запуск проверь `admin.assignment`. Если назначение ожидает старта, повтори прежний `admin.assign`. Для обрывов до и после фиксации запусти `python3 -B tools/assignment.py`. Для возврата в гонку используй узел API с `KELDRYON_ARENA_RESUME=1` или `fixed`, действующую сессию и `python3 -B tools/arena_rejoin.py`. После смены владельца подключи обоих игроков и сверь `match.get` и одну награду.

Для одновременных гонок соберите сервер в режиме release и выполните `python3 -B tools/arena_load.py` с локальным PostgreSQL 16. Укажите число одновременных подключений, p99, ошибки и награды. Для своей игры изучите [правила на Rust](https://10kkyvl.github.io/keldryon/ru/docs/custom-rules/), соберите отладочный сервер и запустите `python3 -B tools/custom_rules.py` и `python3 -B tools/team_game.py`. После перезапуска сверьте историю всех участников и одну выплату каждому победителю. Собирайте только доверенный код.
