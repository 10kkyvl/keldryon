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
