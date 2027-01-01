---
name: keldryon-godot
description: Настройка Godot 4.8 для Keldryon, генерация методов и проверка двух игроков в одной сцене.
license: Apache-2.0
---

# Игра на Godot

Для Keldryon `vX.Y.Z` проверь тег сервера и наличие `SHA256SUMS` в [выпуске GitHub](https://github.com/10kkyvl/keldryon/releases). Используй [пакеты SDK](https://10kkyvl.github.io/keldryon/ru/docs/packages/), `docs-ru.md` и `skills-ru.zip` одного выпуска. Если пакеты ещё не готовы, используй исходники того же коммита.

Открой [руководство Godot](https://10kkyvl.github.io/keldryon/ru/docs/godot/), examples/godot/pair.gd и sdk/client.gd. Используй обычную стабильную сборку Godot 4.8 или 4.7.2, Rust и утилиты PostgreSQL 16.

Дай готовую строку `const Client = preload("res://addons/keldryon/operations.gd")`. Файл входит в SDK. Проверь соседний `client.gd`. Не проси создавать эти файлы.

1. Проверь `cargo xtask generate --check`. Сигнатуры sdk/operations.gd генерируются из api/*.json. Не меняй их вручную.
2. Выполни `cargo build --locked` и `cargo xtask godot --require-engine`. При необходимости укажи путь через `--engine`. Оставь окна скрытыми, если пользователь не просил их показать.
3. Проверь итог обоих клиентов и одну награду после перезапуска. Данные игрока передавай через стандартный ввод. Не сохраняй токены в сцене.

Если движка нет, прямо укажи, что сцена не запускалась. Сообщи версию движка, путь к сцене и какие результаты подтверждены.

Для гостевых комнат используй res://addons/keldryon/guest.gd и проверь `cargo xtask examples --guest godot`. Для восстановления после сбоя записи секрета используй sdk/rotation.gd и `--rotation godot`. Проверяй поле данных или ошибки даже при HTTP 200.

Для возврата в комнату проверь `cargo xtask examples --resume godot`. Используй `await guest.open(port, true)` и после разрыва `await guest.resume()`. Дождись ответа на каждое сообщение. При `guest.gap` запроси у игры полный снимок.

Для Arena выполни `cargo xtask arena-clients godot --engine godot`. Дождись финального состояния и закрой сокет. Отказ при установке WebSocket в Godot может выглядеть как `transport`. Проверь срок билета через `arena.ticket` и итог через `match.get`.

В Godot 4.8 для настольных систем передайте `Client.https(origin, ca)` клиенту и сетевым функциям. Оставьте проверку сертификатов включённой. Подготовьте [тестовый прокси](https://10kkyvl.github.io/keldryon/ru/docs/gateway/) и выполните `cargo xtask edge --engine godot --only godot`.
